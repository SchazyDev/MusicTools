"""Разделение трека на стемы через Demucs (htdemucs, CPU).

Модель и веса лежат в ресурсах: `torch/hub/checkpoints`. Demucs запускается
отдельным процессом на каждый файл: отмена убивает только текущий трек, а
память освобождается между файлами. Входной файл сначала декодируется в WAV
общим ffmpeg, поэтому кодеку Demucs доверять не приходится.
"""

import os
import re
import shutil
import subprocess
import tempfile
import time

from utils.constants import CancelException

#: Порядок стемов в папке результата.
STEMS = ("vocals", "drums", "bass", "other")

#: Процент, который выводится, когда Demucs закончил и осталось только
#: переложить файлы: 100% ставит задание.
STEMS_DONE_PERCENT = 95

#: Модель Demucs: четыре стема, веса уже лежат в установке.
MODEL = "htdemucs"

#: Путь к весам внутри `TORCH_HOME`.
CHECKPOINT_DIR = os.path.join("hub", "checkpoints")

_PERCENT = re.compile(r"(\d{1,3})%")
_RATIO = re.compile(r"(\d+(?:\.\d+)?)/(\d+(?:\.\d+)?)")
_WINDOWS_BAD = '<>:"/\\|?*'


def engine_root():
    """Корень движка: в установке это каталог `resources`."""
    return os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def _torch_candidates():
    """Где искать веса: сначала ресурсы, затем профиль пользователя."""
    root = engine_root()
    candidates = [os.path.join(root, "torch")]
    local = os.environ.get("LOCALAPPDATA")
    if local:
        candidates.append(os.path.join(local, "MusicTools", "torch"))
    return candidates


def _has_checkpoint(path):
    directory = os.path.join(path, CHECKPOINT_DIR)
    try:
        return any(name.endswith(".th") for name in os.listdir(directory))
    except OSError:
        return False


def has_model():
    """Есть ли веса Demucs в установке или в профиле пользователя."""
    return any(_has_checkpoint(path) for path in _torch_candidates())


def torch_home():
    """Каталог, который Demucs получит в `TORCH_HOME`."""
    candidates = _torch_candidates()
    for path in candidates:
        if _has_checkpoint(path):
            return path
    return candidates[0]


def safe_stem(name):
    """Имя папки результата: без символов, запрещённых в Windows."""
    stem = os.path.splitext(os.path.basename(name))[0]
    # Имя вида «.mp3» — это весь файл без основы: splitext оставляет точку в имени.
    if stem.startswith(".") and stem.count(".") == 1:
        return "track"
    cleaned = "".join("_" if char in _WINDOWS_BAD or ord(char) < 32 else char for char in stem)
    cleaned = cleaned.strip().rstrip(".")
    return cleaned[:80].strip() or "track"


def unique_dir(parent, name):
    """Свободная папка `name`, `name (2)`, ... внутри `parent`."""
    candidate = os.path.join(parent, name)
    index = 2
    while os.path.exists(candidate):
        candidate = os.path.join(parent, f"{name} ({index})")
        index += 1
    return candidate


class _Progress:
    """Проценты и последние строки из вывода Demucs.

    Один поток и один читатель: замок не нужен.
    """

    def __init__(self):
        self.value = 0
        self.tail = []
        self._pending = ""

    def feed(self, chunk):
        text = self._pending + chunk.decode("utf-8", "replace")
        parts = re.split(r"[\r\n]", text)
        self._pending = parts.pop()[-4096:]
        self._handle(parts)

    def flush(self):
        """Разбирает последнюю строку без перевода строки (прогресс через `\\r`)."""
        rest, self._pending = self._pending, ""
        if rest:
            self._handle([rest])

    def read_file(self, path):
        """Дочитывает журнал Demucs после завершения процесса."""
        try:
            with open(path, "rb") as stream:
                self.feed(stream.read())
        except OSError:
            pass
        self.flush()

    def _handle(self, lines):
        for line in lines:
            if line.strip():
                self.tail = (self.tail + [line.strip()])[-20:]
                self._parse(line)

    def _parse(self, line):
        match = _PERCENT.search(line)
        if match:
            value = int(match.group(1))
        else:
            match = _RATIO.search(line)
            if not match:
                return
            current, total = float(match.group(1)), float(match.group(2))
            if total <= 0:
                return
            value = int(current / total * 100)
        self.value = max(self.value, min(value, 99))

    def get(self):
        return self.value

    def detail(self):
        return " | ".join(line for line in self.tail if line)[-400:]


def _creation_flags():
    return getattr(subprocess, "CREATE_NO_WINDOW", 0)


def _kill(process):
    """Снимает процесс Demucs вместе с потомками."""
    if process.poll() is not None:
        return
    if os.name == "nt":
        subprocess.run(
            ["taskkill", "/T", "/F", "/PID", str(process.pid)],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            creationflags=_creation_flags(),
        )
    try:
        process.kill()
    except OSError:
        pass


def _decode(ffmpeg, source, target, cancel_event):
    """Декодирует вход в стерео WAV 44.1 кГц — формат, понятный Demucs."""
    process = subprocess.Popen(
        [
            ffmpeg, "-nostdin", "-v", "error",
            "-i", source,
            "-vn", "-ac", "2", "-ar", "44100", "-c:a", "pcm_s16le",
            "-y", target,
        ],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
        creationflags=_creation_flags(),
    )
    while process.poll() is None:
        if cancel_event.is_set():
            _kill(process)
            process.wait()
            raise CancelException("Отменено пользователем")
        time.sleep(0.1)
    _out, err = process.communicate()
    if process.returncode != 0:
        lines = err.decode("utf-8", "replace").strip().splitlines()
        detail = lines[-1] if lines else "ffmpeg завершился с ошибкой"
        raise RuntimeError(f"ffmpeg не смог прочитать файл: {detail[:300]}")


def copy_selected(produced, target, selected):
    """Переносит выбранные стемы Demucs в папку результата."""
    os.makedirs(target)
    for stem in selected:
        path = os.path.join(produced, f"{stem}.wav")
        if not os.path.isfile(path):
            raise RuntimeError(f"Demucs не создал стем «{stem}»")
        shutil.move(path, os.path.join(target, f"{stem}.wav"))


def separate_file(python, ffmpeg, source, destination, selected, cancel_event, on_progress):
    """Разделяет один файл в `<destination>/<имя трека>/`.

    Demucs всегда считает все четыре стема; `selected` решает, какие из них
    попадут в результат.
    """
    temp = tempfile.mkdtemp(prefix="music_tools_stems_")
    try:
        wav = os.path.join(temp, "input.wav")
        _decode(ffmpeg, source, wav, cancel_event)

        out = os.path.join(temp, "out")
        os.makedirs(out)
        log_path = os.path.join(temp, "demucs.log")
        env = dict(
            os.environ,
            TORCH_HOME=torch_home(),
            PYTHONUTF8="1",
            PYTHONIOENCODING="utf-8",
            PYTHONDONTWRITEBYTECODE="1",
        )
        # Вывод Demucs идёт в файл, а не в pipe: отдельный поток внутри
        # встроенного Python на Windows способен зависнуть без причины.
        with open(log_path, "wb") as log_file:
            process = subprocess.Popen(
                [python, "-m", "demucs", "--device", "cpu", "--name", MODEL, "--out", out, wav],
                stdin=subprocess.DEVNULL,
                stdout=log_file,
                stderr=subprocess.STDOUT,
                env=env,
                creationflags=_creation_flags(),
            )
            progress = _Progress()
            offset = 0
            while process.poll() is None:
                if cancel_event.is_set():
                    _kill(process)
                    process.wait()
                    raise CancelException("Отменено пользователем")
                with open(log_path, "rb") as reader:
                    reader.seek(offset)
                    chunk = reader.read()
                    offset += len(chunk)
                if chunk:
                    progress.feed(chunk)
                on_progress(progress.get())
                time.sleep(0.2)
            process.wait()

        progress.read_file(log_path)
        if process.returncode != 0:
            detail = progress.detail() or f"код {process.returncode}"
            raise RuntimeError(f"Demucs завершился с ошибкой: {detail}")
        on_progress(STEMS_DONE_PERCENT)

        produced = os.path.join(out, MODEL, "input")
        if not os.path.isdir(produced):
            raise RuntimeError("Demucs не создал файлы стемов")

        target = unique_dir(destination, safe_stem(source))
        copy_selected(produced, target, selected)
        return target
    finally:
        shutil.rmtree(temp, ignore_errors=True)
