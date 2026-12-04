"""Сайдкар-скрипт: скачивание и конвертация через Python-версию Music Tools.

Rust-оболочка запускает этот файл встроенным Python и общается с ним через
stdin/stdout строками JSON. Вся работа (yt-dlp, ffmpeg) выполняется кодом из
``core/`` — тем же, что в PyQt-версии 1.1.0.

Протокол
--------
Каждая строка stdin — один запрос JSON::

    {"id": 1, "op": "download", "url": "...", "format": "mp3",
     "quality": "320kbps", "destination": null, "temp_dir": "..."}
    {"id": 2, "op": "preview", "url": "..."}
    {"id": 3, "op": "convert", "files": ["..."], "format": "mp3",
     "quality": "320", "destination": null}
    {"id": 4, "op": "analysis", "files": ["..."], "extractor": "..."}
    {"id": 5, "op": "tags-read", "files": ["..."]}
    {"id": 6, "op": "tags-write", "files": ["..."], "fields": {"title": "..."}}
    {"id": 7, "op": "tags-shared", "files": ["..."], "fields": {"title": "..."}}
    {"id": 8, "op": "stems", "files": ["..."], "destination": "..."}
    {"id": 7, "op": "cancel"}
    {"id": 9, "op": "ping"}

Ответы в stdout — по строке на событие::

    {"id": 1, "event": "progress", "percent": 42}
    {"id": 1, "event": "status", "message": "..."}
    {"id": 1, "event": "ok", "path": "...", "size": 123, "message": "..."}
    {"id": 1, "event": "error", "message": "..."}
    {"id": 1, "event": "canceled"}

Диагностика пишется в stderr: Rust передаёт эти строки в журнал приложения.
"""

import array
import importlib.util
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import traceback

# Скрипт лежит в utils/, а импортируются core/ и utils/ — корень проекта.
PROJECT_ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
if PROJECT_ROOT not in sys.path:
    sys.path.insert(0, PROJECT_ROOT)

# Тот же ffmpeg, что у сайдкаров: `FFMPEG_PATH` из констант смотрит в корень
# репозитория, а в релизе бинарник лежит в каталоге ресурсов рядом с exe.
# Рабочий каталог процесса совпадать с ним не обязан, поэтому пути абсолютные.
_ENGINE_ROOT = PROJECT_ROOT
_APP_DIR = os.path.dirname(sys.executable) if getattr(sys, "frozen", False) else _ENGINE_ROOT
_FFMPEG_CANDIDATES = [
    os.path.join(_APP_DIR, "resources", "ffmpeg.exe"),
    os.path.join(_ENGINE_ROOT, "src-tauri", "resources", "ffmpeg.exe"),
    os.path.join(_ENGINE_ROOT, "ffmpeg.exe"),
]
os.environ["MUSIC_TOOLS_YTDLP"] = "1"

import threading  # noqa: E402

from utils.constants import FFMPEG_PATH, CancelException  # noqa: E402

from core.ffmpeg_utils import convert_audio_file  # noqa: E402

#: ffmpeg для извлечения звука. Константа PyQt-версии указывает на корень
#: репозитория; в гибриде тот же файл лежит в каталоге ресурсов установки.
BUNDLED_FFMPEG = next((path for path in _FFMPEG_CANDIDATES if os.path.isfile(path)), None)
#: Подменять путь ffmpeg в core/ нужно только при работе движком, а не при
#: импорте из тестов: глобальные настройки модуля не должны утекать между ними.
OVERRIDE_FFMPEG = BUNDLED_FFMPEG is not None
if BUNDLED_FFMPEG is None:
    BUNDLED_FFMPEG = FFMPEG_PATH

try:
    import yt_dlp
except Exception as exc:  # pragma: no cover - проверяется в «О программе»
    yt_dlp = None
    YTDLP_IMPORT_ERROR = exc
else:
    YTDLP_IMPORT_ERROR = None

#: Параллельных фрагментов для HLS/DASH: измеримо быстрее последовательной загрузки.
CONCURRENT_FRAGMENTS = 8

#: HLS-потоки (m3u8) на VK отдаются с крошечным битрейтом; берём обычный HTTP.
AUDIO_SELECTOR = "bestaudio[protocol!=m3u8_native]/bestaudio/best"

MP3_BITRATES = [320, 256, 224, 192, 160, 128, 112, 96, 80, 64, 56, 48, 40, 32]
WAV_DEPTHS = [16, 24, 32]
MIN_HEIGHT = 144

#: Дольше двадцати минут не анализируем: этого хватает для устойчивого темпа.
MAX_ANALYSIS_SECONDS = 1200

#: Профиль Essentia может выбрать половинный темп; альтернативу показываем,
#: только если она похожа на настоящий темп.
BPM_ALT_MIN = 70.0
BPM_ALT_MAX = 200.0

#: Определитель тональности libKeyFinder (GPL-3.0), лежит в bin рядом с
#: остальными программами.
KEYFINDER_NAME = "keyfinder.exe"

#: Огибающая атак для уточнения темпа: окно 1024 сэмпла, шаг 256 (~5.8 мс).
ONSET_WINDOW = 1024
ONSET_STEP = 256

#: Во сколько раз доля дробится при поиске точного темпа (восьмые).
BPM_DIVIDE = 8

#: Частота дискретизации, в которую декодируется звук для анализа.
NATIVE_RATE = 44100

#: Диезы, которые на практике записывают бемолями.
ENHARMONIC = {
    "A#": "Bb", "D#": "Eb", "G#": "Ab", "C#": "Db", "F#": "Gb",
}

#: libKeyFinder пишет бемолями; к ним же приводим имя тональности.
NOTE_TO_SHARP = {
    "Cb": "B", "Db": "C#", "D": "D", "Eb": "D#", "Fb": "E", "F": "F",
    "Gb": "F#", "G": "G", "Ab": "G#", "A": "A", "Bb": "A#", "B": "B",
}
SHARP_TO_FLAT = {
    "C#": "Db", "D#": "Eb", "F#": "Gb", "G#": "Ab", "A#": "Bb",
}

_out_lock = threading.Lock()

#: Настоящий stdout процесса: `sys.stdout` подменяется на stderr, чтобы
#: случайная печать библиотек не ломала построчный протокол.
_protocol_out = sys.stdout
_PROTOCOL_FD = _protocol_out.fileno()


def emit(payload):
    """Отправляет одно событие в stdout (построчно, без переразметки).

    Событие — ровно одна строка через `os.write`: буферизованная запись может
    задвоить перевод строки на Windows, и Rust получит пустую строку посреди
    протокола.
    """
    line = json.dumps(payload, ensure_ascii=False) + "\n"
    data = line.encode("utf-8")
    with _out_lock:
        os.write(_PROTOCOL_FD, data)


def log(message):
    """Сообщение в stderr — Rust пишет его в журнал приложения."""
    sys.stderr.write(f"{message}\n")
    sys.stderr.flush()


# ---------------------------------------------------------------------------
# Разбор параметров
# ---------------------------------------------------------------------------

def parse_video_quality(quality):
    """`"1080p"` или `"1080"` -> высота кадра."""
    raw = str(quality).strip().lower()
    digits = raw[:-1] if raw.endswith("p") else raw
    try:
        height = int(digits)
    except ValueError:
        raise ValueError(f"некорректное разрешение: {quality}")
    if not MIN_HEIGHT <= height <= 4320:
        raise ValueError(f"некорректное разрешение: {quality}")
    return height


def parse_audio_bitrate(quality):
    """`"320kbps"` или `"320"` -> битрейт из списка PyQt-версии."""
    raw = str(quality).strip().lower()
    digits = raw[:-4] if raw.endswith("kbps") else raw
    try:
        bitrate = int(digits)
    except ValueError:
        raise ValueError(f"некорректный битрейт: {quality}")
    if bitrate not in MP3_BITRATES:
        raise ValueError(f"некорректный битрейт: {quality}")
    return bitrate


def parse_bit_depth(quality):
    """`"24bit"` или `"24"` -> разрядность wav."""
    raw = str(quality).strip().lower()
    digits = raw[:-3] if raw.endswith("bit") else raw
    try:
        depth = int(digits)
    except ValueError:
        raise ValueError(f"некорректная разрядность: {quality}")
    if depth not in WAV_DEPTHS:
        raise ValueError(f"некорректная разрядность: {quality}")
    return depth


def mp4_selector(height):
    """Селектор `-f` для mp4 без HLS-потоков, с запасными вариантами."""
    plain = f"bestvideo[height<={height}][protocol!=m3u8_native]"
    audio = "bestaudio[protocol!=m3u8_native]"
    return (
        f"{plain}+{audio}"
        f"/{plain}+bestaudio"
        f"/best[height<={height}][protocol!=m3u8_native]"
        f"/bestvideo[height<={height}]+bestaudio/best[height<={height}]"
    )


def normalize_download(request):
    """Возвращает (url, format, опции yt-dlp, ffmpeg format, ffmpeg quality)."""
    url = str(request.get("url", "")).strip()
    if not url.lower().startswith(("http://", "https://")):
        raise ValueError("ссылка должна начинаться с http:// или https://")

    fmt = str(request.get("format", "")).strip().lower()
    quality = request.get("quality", "")

    options = {
        # Без HLS: на VK поток m3u8 отдаётся существенно медленнее обычного.
        "format": AUDIO_SELECTOR,
    }

    if fmt == "mp4":
        height = parse_video_quality(quality)
        options["format"] = mp4_selector(height)
        options["merge_output_format"] = "mp4"
        return url, fmt, options, None, None

    if fmt == "mp3":
        bitrate = parse_audio_bitrate(quality)
        return url, fmt, options, "mp3", str(bitrate)

    if fmt == "wav":
        depth = parse_bit_depth(quality)
        return url, fmt, options, "wav", str(depth)

    raise ValueError(f"неподдерживаемый формат: {fmt}")


# ---------------------------------------------------------------------------
# Скачивание
# ---------------------------------------------------------------------------

def ytdlp_options(options, outtmpl, hook):
    """Единые опции yt-dlp: как в PyQt-версии плюс параллельные фрагменты."""
    merged = {
        "outtmpl": outtmpl,
        "noplaylist": True,
        "quiet": True,
        "no_warnings": True,
        "noprogress": True,
        "ffmpeg_location": os.path.dirname(BUNDLED_FFMPEG) or None,
        "progress_hooks": [hook],
        # Параллельные фрагменты HLS/DASH: на VK скорость растёт в разы.
        "concurrent_fragment_downloads": CONCURRENT_FRAGMENTS,
    }
    merged.update(options)
    return merged


# Клиенты YouTube, которые отдают ссылки без проверки «я не робот».
# Порядок: сначала полный набор форматов, затем запасной.
YOUTUBE_CLIENTS = [["tv_embedded", "android"], ["android"]]


def is_bot_check(exc):
    text = str(exc).lower()
    return "sign in to confirm" in text or "not a bot" in text


def extract_with_retry(url, options, download, cancel_event=None):
    """Извлекает сведения, повторяя запрос другими клиентами YouTube.

    По умолчанию yt-dlp попадает на проверку «Sign in to confirm you're not a
    bot» и просит cookies. Клиенты `tv_embedded`/`android` отдают те же ссылки
    без входа, поэтому при такой ошибке запрос повторяется: сначала полный
    набор клиентов, затем только `android`.
    """
    youtube = "youtube.com" in url or "youtu.be" in url
    attempts = [None] + YOUTUBE_CLIENTS if youtube else [None]

    for index, clients in enumerate(attempts):
        if cancel_event is not None and cancel_event.is_set():
            raise CancelException("Отменено пользователем")

        attempt = dict(options)
        if clients:
            attempt["extractor_args"] = {"youtube": {"player_client": clients}}
            log(f"YouTube: повтор с клиентом {','.join(clients)}")

        try:
            with yt_dlp.YoutubeDL(attempt) as ydl:
                info = ydl.extract_info(url, download=download)
                expected = None
                if download:
                    try:
                        expected = ydl.prepare_filename(info)
                    except Exception:
                        expected = None
                return info, expected
        except yt_dlp.utils.DownloadError as exc:
            if index == len(attempts) - 1 or not is_bot_check(exc):
                if youtube and is_bot_check(exc):
                    raise RuntimeError(
                        "YouTube требует вход в аккаунт: откройте видео в браузере, "
                        "войдите в YouTube и повторите. Если не помогает, обновите "
                        "yt-dlp в разделе «О программе»."
                    )
                raise
    raise RuntimeError("YouTube не отдал сведения о видео")



def pick_result_file(temp_dir, expected):
    """Берёт самый большой файл результата, игнорируя недокачанные."""
    candidates = []
    for name in os.listdir(temp_dir):
        path = os.path.join(temp_dir, name)
        if not os.path.isfile(path):
            continue
        ext = name.rsplit(".", 1)[-1].lower() if "." in name else ""
        if ext in ("part", "ytdl", "temp", "json"):
            continue
        candidates.append((os.path.getsize(path), path))

    if not candidates:
        raise RuntimeError("yt-dlp не оставил файла во временном каталоге")

    if expected and os.path.isfile(expected):
        for _, path in candidates:
            if os.path.abspath(path) == os.path.abspath(expected):
                return path

    candidates.sort(reverse=True)
    return candidates[0][1]


def download(request, job_id, cancel_event):
    if yt_dlp is None:
        raise RuntimeError(f"модуль yt-dlp недоступен: {YTDLP_IMPORT_ERROR}")

    url, fmt, options, ffmpeg_format, ffmpeg_quality = normalize_download(request)

    temp_dir = tempfile.mkdtemp(prefix="video_download_")
    final_path = None

    try:
        emit({"id": job_id, "event": "status", "message": f"Скачивание: {url}"})
        emit({"id": job_id, "event": "progress", "percent": 0})

        tracker = {"percent": 0}

        def hook(status):
            if cancel_event.is_set():
                raise CancelException("Отменено пользователем")

            if status.get("status") == "downloading":
                total = status.get("total_bytes") or status.get("total_bytes_estimate")
                if total:
                    percent = min(int(status.get("downloaded_bytes", 0) / total * 90), 89)
                    if percent > tracker["percent"]:
                        tracker["percent"] = percent
                        emit({"id": job_id, "event": "progress", "percent": percent})

            elif status.get("status") == "finished":
                tracker["percent"] = 90
                emit({"id": job_id, "event": "progress", "percent": 90})

        outtmpl = os.path.join(temp_dir, "%(title)s.%(ext)s")
        info, expected = extract_with_retry(
            url,
            ytdlp_options(options, outtmpl, hook),
            download=True,
            cancel_event=cancel_event,
        )

        if cancel_event.is_set():
            raise CancelException("Отменено пользователем")

        path = pick_result_file(temp_dir, expected)

        if ffmpeg_format is not None:
            emit({"id": job_id, "event": "status", "message": f"Извлечение в {ffmpeg_format}..."})
            log(f"извлечение звука: {path} -> {ffmpeg_format}")

            state = {"last": 90}

            def on_progress(percent):
                overall = min(90 + int(percent * 9 / 100), 99)
                if not cancel_event.is_set() and overall > state["last"]:
                    state["last"] = overall
                    emit({"id": job_id, "event": "progress", "percent": overall})

            outcome = convert_audio_file(
                path,
                temp_dir,
                ffmpeg_format,
                ffmpeg_quality,
                cancel_event,
                on_progress=on_progress,
            )

            if outcome.canceled:
                raise CancelException("Отменено пользователем")
            if outcome.error is not None:
                raise RuntimeError(f"Ошибка извлечения звука: {outcome.error}")

            try:
                os.remove(path)
            except OSError:
                pass
            path = outcome.path

        destination = request.get("destination")
        if destination:
            path = move_to_destination(path, destination)

        final_path = path
        size = os.path.getsize(path)
        emit({"id": job_id, "event": "progress", "percent": 100})
        return {"path": path, "size": size, "message": f"Файл скачан: {path} ({size} байт)"}

    finally:
        # Временный каталог нужен был только для промежуточных файлов.
        _cleanup(temp_dir)


def move_to_destination(source, destination):
    """Переносит файл, не затирая существующий: `name (1).ext`."""
    directory = os.path.dirname(destination) or tempfile.gettempdir()
    if directory and not os.path.isdir(directory):
        os.makedirs(directory, exist_ok=True)

    target = unique_path(destination)
    try:
        os.replace(source, target)
    except OSError:
        import shutil

        shutil.move(source, target)
    return target


def unique_path(target):
    if not os.path.exists(target):
        return target
    stem, ext = os.path.splitext(target)
    for counter in range(1, 1000):
        candidate = f"{stem} ({counter}){ext}"
        if not os.path.exists(candidate):
            return candidate
    return target


def _cleanup(temp_dir, task=None):
    """Удаляет временный каталог, если он не нужен результату.

    На Windows файлы после отмены могут быть заняты ещё мгновение, поэтому
    удаление повторяется: иначе в `%TEMP%` остаются пустые `video_download_*`.
    """
    import shutil

    for _ in range(3):
        if not os.path.isdir(temp_dir):
            return
        shutil.rmtree(temp_dir, ignore_errors=True)
        if not os.path.isdir(temp_dir):
            return
        time.sleep(0.3)

    if os.path.isdir(temp_dir):
        log(f"временный каталог не удалился: {temp_dir}; удалите вручную")


# ---------------------------------------------------------------------------
# Предпросмотр
# ---------------------------------------------------------------------------

def preview(request, job_id):
    if yt_dlp is None:
        raise RuntimeError(f"модуль yt-dlp недоступен: {YTDLP_IMPORT_ERROR}")

    url = str(request.get("url", "")).strip()
    if not url.lower().startswith(("http://", "https://")):
        raise ValueError("ссылка должна начинаться с http:// или https://")

    options = {
        "quiet": True,
        "skip_download": True,
        "no_warnings": True,
        "forcejson": True,
    }

    info, _ = extract_with_retry(url, options, download=False)

    heights = set()
    for item in info.get("formats") or []:
        height = item.get("height")
        if height is not None and height >= MIN_HEIGHT and item.get("vcodec") != "none":
            heights.add(int(height))

    result = {
        "title": info.get("title") or "Без названия",
        "thumbnail": info.get("thumbnail") or "",
        "heights": sorted(heights, reverse=True),
    }
    emit({"id": job_id, "event": "ok", "preview": result})
    return result


# ---------------------------------------------------------------------------
# Конвертация
# ---------------------------------------------------------------------------

def convert(request, job_id, cancel_event):
    files = [str(item) for item in request.get("files") or []]
    if not files:
        raise ValueError("не выбрано ни одного файла")

    fmt = str(request.get("format", "")).strip().lower()
    if fmt not in ("mp3", "wav", "flac", "ogg"):
        raise ValueError(f"неподдерживаемый формат: {fmt}")

    # Значение уже в формате ffmpeg: битрейт ("320"), глубина ("16") или
    # "глубина:сжатие" для flac. Пустое — битрейт mp3 по умолчанию.
    quality = str(request.get("quality", "")).strip() or "320"

    temp_dir = tempfile.mkdtemp(prefix="audio_convert_")
    errors = []
    try:
        total = len(files)
        for index, path in enumerate(files):
            if cancel_event.is_set():
                raise CancelException("Отменено пользователем")
            if not os.path.isfile(path):
                errors.append(f"Файл не найден: {path}")
                continue

            name = os.path.basename(path)
            emit({"id": job_id, "event": "status", "message": f"Обработка файла {index + 1}/{total}: {name}"})

            def on_progress(percent, index=index):
                overall = int((index + percent / 100) / total * 100)
                emit({"id": job_id, "event": "progress", "percent": min(overall, 99)})

            outcome = convert_audio_file(path, temp_dir, fmt, quality, cancel_event, on_progress=on_progress)
            if outcome.canceled:
                raise CancelException("Отменено пользователем")
            if outcome.error is not None:
                errors.append(f"Не удалось конвертировать {name}: {outcome.error}")
                continue

        if errors:
            raise RuntimeError("Некоторые файлы не были сконвертированы:\n" + "\n".join(errors))

        destination = request.get("destination")
        result_files = []
        if destination:
            if not os.path.isdir(destination):
                raise RuntimeError(f"Каталог не существует: {destination}")
            for name in sorted(os.listdir(temp_dir)):
                source = os.path.join(temp_dir, name)
                if os.path.isfile(source):
                    result_files.append(move_to_destination(source, os.path.join(destination, name)))
        else:
            result_files = sorted(
                os.path.join(temp_dir, n) for n in os.listdir(temp_dir)
                if os.path.isfile(os.path.join(temp_dir, n))
            )

        emit({"id": job_id, "event": "progress", "percent": 100})
        result = {
            "path": destination or temp_dir,
            "files": result_files,
            "message": f"Файлы сконвертированы: {destination or temp_dir}",
        }
        emit({"id": job_id, "event": "ok", "path": result["path"],
              "message": result["message"]})
        return result
    finally:
        if request.get("destination"):
            _cleanup(temp_dir)


# ---------------------------------------------------------------------------
# Анализ: BPM и тональность через Essentia
# ---------------------------------------------------------------------------

def _run_tool(args, cancel_event):
    """Запускает дочерний процесс и убивает его при отмене задания."""
    creationflags = getattr(subprocess, "CREATE_NO_WINDOW", 0)
    process = subprocess.Popen(
        args,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        creationflags=creationflags,
    )
    while process.poll() is None:
        if cancel_event.is_set():
            process.kill()
            try:
                process.communicate(timeout=5)
            except Exception:
                pass
            raise CancelException("Отменено пользователем")
        time.sleep(0.1)
    return process.returncode, process.communicate()


def _decode_audio(source, target, cancel_event):
    """Декодирует первые 10 минут в моно WAV: Essentia читает WAV надёжнее."""
    code, (_out, err) = _run_tool([
        BUNDLED_FFMPEG,
        "-nostdin", "-v", "error",
        "-t", str(MAX_ANALYSIS_SECONDS),
        "-i", source,
        "-vn", "-ac", "1", "-ar", "44100", "-c:a", "pcm_s16le",
        "-y", target,
    ], cancel_event)
    if code != 0:
        lines = err.decode("utf-8", "replace").strip().splitlines()
        detail = lines[-1] if lines else "ffmpeg завершился с ошибкой"
        raise RuntimeError(f"ffmpeg не смог прочитать файл: {detail[:300]}")


def _alternative_bpm(bpm):
    """Второй кандидат темпа: половинный ниже 140, двойной для медленных."""
    if not isinstance(bpm, (int, float)) or bpm <= 0:
        return None
    half, double = bpm / 2.0, bpm * 2.0
    if bpm >= 140.0 and BPM_ALT_MIN <= half <= BPM_ALT_MAX:
        return half
    if bpm < BPM_ALT_MAX and BPM_ALT_MIN <= double <= BPM_ALT_MAX:
        return double
    return None


def _round_bpm(value):
    """Округляет BPM до трёх знаков, отбрасывая нули на конце."""
    if not isinstance(value, (int, float)) or value <= 0:
        return None
    return float(f"{value:.3f}".rstrip("0").rstrip("."))


def _keyfinder_key(executor, keyfinder, wav, cancel_event):
    """Тональность по libKeyFinder: тот же алгоритм, что в Mixxx и KeyDetector.

    Экстрактор ждёт поток float32 моно, а WAV — 16-битный, поэтому разбираем
    его срезом байтов без Python-объектов на сэмпл: длинный трек иначе
    занимает в разы больше памяти.
    """
    with open(wav, "rb") as handle:
        data = handle.read()
    marker = data.find(b"data")
    if marker < 0:
        raise RuntimeError("ffmpeg вернул WAV без данных")
    payload = data[marker + 8:]
    if len(payload) % 2:
        payload = payload[:-1]

    pcm = array.array("h")
    pcm.frombytes(payload)
    if sys.byteorder == "big":
        pcm.byteswap()
    samples = array.array("f", pcm)
    del pcm
    scale_name = max(0x7FFF, max(abs(v) for v in samples))
    for index in range(len(samples)):
        samples[index] /= scale_name
    if sys.byteorder == "big":
        samples.byteswap()

    raw = wav + ".f32"
    with open(raw, "wb") as handle:
        samples.tofile(handle)
    del samples

    try:
        code, (out, err) = executor([keyfinder, raw, "44100"], cancel_event)
    finally:
        os.remove(raw)
    if code != 0:
        lines = err.decode("utf-8", "replace").strip().splitlines()
        detail = lines[-1] if lines else "keyfinder завершился с ошибкой"
        raise RuntimeError(f"keyfinder не смог определить тональность: {detail[:300]}")

    parts = out.decode("utf-8", "replace").strip().split()
    if len(parts) != 2 or parts[1] not in ("major", "minor"):
        raise RuntimeError(f"keyfinder вернул неизвестную тональность: {out!r}")
    return _normalize_key(parts[0], parts[1])


def _normalize_key(note, scale):
    """Приводит имя к привычной записи бемолями: C# -> Db, A# -> Bb."""
    sharp = NOTE_TO_SHARP.get(note, note)
    return f"{SHARP_TO_FLAT.get(sharp, sharp)} {scale}"


def _essentia_values(json_path):
    """Достаёт темп и целочисленную гистограмму из JSON music extractor."""
    with open(json_path, "r", encoding="utf-8") as handle:
        data = json.load(handle)

    rhythm = data.get("rhythm") or {}
    bpm = rhythm.get("bpm")
    if not isinstance(bpm, (int, float)) or bpm <= 0:
        return None, None
    histogram = rhythm.get("bpm_histogram_first_peak_bpm") or {}
    return bpm, histogram.get("mean")


def _read_wav_samples(wav):
    """Сэмплы 16-битного моно-WAV, который пишет ffmpeg."""
    with open(wav, "rb") as handle:
        data = handle.read()
    marker = data.find(b"data")
    if marker < 0:
        raise RuntimeError("ffmpeg вернул WAV без данных")
    payload = data[marker + 8:]
    if len(payload) % 2:
        payload = payload[:-1]
    samples = array.array("h")
    samples.frombytes(payload)
    if sys.byteorder == "big":
        samples.byteswap()
    return samples


def _onset_envelope(samples):
    """Огибающая атак: рост спектра между кадрами 1024/256.

    Только ради неё нужен numpy: без него темп остаётся целочисленным
    кандидатом Essentia. Если остальные инструменты останутся без numpy,
    обменять скорость и точность на 12 МБ установщика — решение за автором.
    """
    import numpy

    step, window = ONSET_STEP, ONSET_WINDOW
    if len(samples) < window * 4:
        return None
    data = numpy.frombuffer(samples, dtype="<i2").astype(numpy.float32)
    frames = 1 + (len(data) - window) // step
    index = numpy.arange(window)[None, :] + step * numpy.arange(frames)[:, None]
    spectrum = numpy.abs(numpy.fft.rfft(data[index] * numpy.hanning(window), axis=1))
    envelope = numpy.sum(numpy.maximum(numpy.diff(spectrum, axis=0), 0.0), axis=1)
    envelope -= envelope.mean()
    envelope /= numpy.sqrt((envelope ** 2).sum()) + 1e-9
    return envelope


def _refine_bpm(envelope, pivot):
    """Уточняет темп около целого кандидата, на котором размечает Essentia.

    Essentia строит гистограмму по целым BPM и попадает мимо: клик ровно на
    147.0 она показывает как 144.4, а на 148.0 — как 150.8. Поэтому ищем
    период по энергии огибающей на сетке 1/8 доли: настоящий темп даёт пик,
    а ошибочный на 1 BPM за такт не попадает в доли.
    """
    import numpy

    if not isinstance(pivot, (int, float)) or pivot <= 0:
        return None
    rate = NATIVE_RATE / ONSET_STEP
    span = pivot * 0.02
    bpms = numpy.arange(pivot - span, pivot + span, 0.005)
    scores = []
    for bpm in bpms:
        period = 60.0 / bpm
        positions = numpy.arange(period / BPM_DIVIDE, len(envelope) / rate, period / BPM_DIVIDE)
        index = numpy.round(positions * rate).astype(int)
        index = index[index < len(envelope)]
        scores.append(envelope[index].sum() / max(1, len(index)))
    return float(bpms[int(numpy.argmax(scores))])


def analyze(request, job_id, cancel_event):
    files = [str(item) for item in request.get("files") or []]
    extractor = str(request.get("extractor") or "").strip()
    keyfinder = str(request.get("keyfinder") or "").strip()
    if not files:
        raise ValueError("Выберите файлы для анализа.")
    if not extractor or not os.path.isfile(extractor):
        raise RuntimeError("Essentia не найдена. Переустановите Music Tools.")
    if not keyfinder or not os.path.isfile(keyfinder):
        raise RuntimeError("Определитель тональности не найден. Переустановите Music Tools.")
    for path in files:
        if not os.path.isfile(path):
            raise RuntimeError(f"Файл не найден: {path}")

    # Профиль сужает анализ до темпа и тональности: полный профиль считает
    # ещё сотни признаков и на длинном треке идёт в разы дольше.
    profile = os.path.join(os.path.dirname(os.path.abspath(__file__)), "essentia_profile.yaml")
    if not os.path.isfile(profile):
        raise RuntimeError("Профиль Essentia не найден. Переустановите Music Tools.")

    total = len(files)
    analyzed = 0
    failures = []
    temp_dir = tempfile.mkdtemp(prefix="music_tools_analysis_")
    try:
        for index, source in enumerate(files):
            if cancel_event.is_set():
                raise CancelException("Отменено пользователем")

            name = os.path.basename(source)
            emit({"id": job_id, "event": "status",
                  "message": f"Анализ файла {index + 1}/{total}: {name}"})
            emit({"id": job_id, "event": "progress",
                  "percent": int(index / total * 100)})

            result = {
                "file": source,
                "name": name,
                "bpm": None,
                "bpmAlt": None,
                "key": None,
                "error": None,
            }
            try:
                wav = os.path.join(temp_dir, f"{index}.wav")
                report = os.path.join(temp_dir, f"{index}.json")
                _decode_audio(source, wav, cancel_event)
                emit({"id": job_id, "event": "progress",
                      "percent": int((index + 0.4) / total * 100)})

                code, (_out, err) = _run_tool([extractor, wav, report, profile], cancel_event)
                if code != 0:
                    lines = err.decode("utf-8", "replace").strip().splitlines()
                    detail = lines[-1] if lines else "Essentia завершилась с ошибкой"
                    raise RuntimeError(detail[:300])

                coarse, pivot = _essentia_values(report)
                envelope = _onset_envelope(_read_wav_samples(wav))
                refined = _refine_bpm(envelope, pivot) if envelope is not None else None
                result["bpm"] = _round_bpm(refined or coarse)
                result["bpmAlt"] = _alternative_bpm(result["bpm"])
                result["key"] = _keyfinder_key(_run_tool, keyfinder, wav, cancel_event)
                analyzed += 1
            except CancelException:
                raise
            except Exception as exc:
                result["error"] = str(exc)
                failures.append(f"{name}: {exc}")

            if result["bpmAlt"] is None and result["bpm"] is not None:
                result["bpmAlt"] = _alternative_bpm(result["bpm"])

            emit({"id": job_id, "event": "data", "data": result})
            emit({"id": job_id, "event": "progress",
                  "percent": int((index + 1) / total * 100)})
            log(f"анализ {index + 1}/{total}: {source} "
                f"bpm={result['bpm']} key={result['key']} error={result['error']}")
    finally:
        shutil.rmtree(temp_dir, ignore_errors=True)

    if analyzed == 0:
        raise RuntimeError("\n".join(failures) or "Не удалось проанализировать файлы.")
    message = f"Проанализировано файлов: {analyzed}"
    if failures:
        message += f", с ошибками: {len(failures)}"
    return {"message": message}


# ---------------------------------------------------------------------------
# Теги
# ---------------------------------------------------------------------------

def _require_mutagen():
    """Теги читает mutagen из встроенного Python; без него — понятная ошибка.

    Искать пакет через pip нельзя: у пользователя нет прав ставить пакеты
    во встроенный Python установленной программы.
    """
    if importlib.util.find_spec("mutagen") is None:
        raise RuntimeError(
            "Модуль тегов (mutagen) не найден во встроенном Python. "
            "Переустановите Music Tools."
        )
    import utils.tags as tags

    return tags


def _shared_tags(request):
    """Значения, одинаковые у всех файлов очереди: их и подставляет форма."""
    tags = _require_mutagen()

    files = [str(item) for item in request.get("files") or []]
    if not files:
        return {}
    shared = None
    for source in files:
        try:
            current = tags.read_tags(source)
        except Exception:
            continue
        # Пустое поле — тоже не общее значение: форма его и так оставит пустым.
        current = {field: value for field, value in current.items() if value not in (None, "")}
        if shared is None:
            shared = current
        else:
            # Поле, которое уже расходится, дальше не сравниваем.
            for field in list(shared):
                if shared[field] != current.get(field):
                    del shared[field]
    return shared or {}


def tags_read(request, job_id):
    """Читает теги очереди файлов и отдаёт их строкой на файл."""
    tags = _require_mutagen()

    files = [str(item) for item in request.get("files") or []]
    if not files:
        raise ValueError("Выберите файлы для чтения тегов.")

    total = len(files)
    results = []
    for index, source in enumerate(files):
        name = os.path.basename(source)
        entry = {"file": source, "name": name, "error": None}
        try:
            entry.update(tags.read_tags(source))
        except Exception as exc:
            entry["error"] = str(exc)
        results.append(entry)
        emit({"id": job_id, "event": "progress", "percent": int((index + 1) / total * 100)})

    emit({"id": job_id, "event": "data", "data": results})
    return {"message": f"Прочитаны теги файлов: {total}"}


def tags_write(request, job_id):
    """Записывает теги в очередь файлов; ошибки собираются по файлам."""
    tags = _require_mutagen()

    files = [str(item) for item in request.get("files") or []]
    if not files:
        raise ValueError("Выберите файлы для записи тегов.")
    fields = tags.normalize(request.get("fields") or {})
    if not fields:
        raise ValueError(
            "Нет полей для записи: заполните хотя бы одно. "
            "Пустое поле оставляет тег как есть, пробел удаляет его."
        )

    total = len(files)
    failures = []
    for index, source in enumerate(files):
        name = os.path.basename(source)
        emit({"id": job_id, "event": "status",
              "message": f"Запись тегов {index + 1}/{total}: {name}"})
        try:
            tags.write_tags(source, fields)
        except Exception as exc:
            failures.append(f"{name}: {exc}")
        emit({"id": job_id, "event": "progress",
              "percent": int((index + 1) / total * 100)})

    if failures:
        raise RuntimeError("Теги записаны не во все файлы:\n" + "\n".join(failures))
    return {"message": f"Теги записаны: {total}"}


# ---------------------------------------------------------------------------
# Главный цикл
# ---------------------------------------------------------------------------

def stems(request, job_id, cancel_event):
    """Разделяет очередь на стемы во временную папку задания."""
    import utils.stems as stems_module

    files = [str(item) for item in request.get("files") or []]
    if not files:
        raise ValueError("Выберите файлы для разделения.")
    six_stems = bool(request.get("six_stems"))
    model = stems_module.MODEL_6 if six_stems else stems_module.MODEL_4
    allowed = stems_module.STEMS_6 if six_stems else stems_module.STEMS_4
    selected = [str(item) for item in request.get("stems") or []]
    if not selected:
        raise ValueError("Выберите хотя бы один стем.")
    unknown = [stem for stem in selected if stem not in allowed]
    if unknown:
        raise ValueError(f"Неизвестный стем: {', '.join(unknown)}")
    if not stems_module.has_model(model):
        raise RuntimeError(
            "Модель Demucs не найдена в установке. Переустановите Music Tools."
        )

    # Результат живёт в %TEMP%: место сохранения выбирается после задания,
    # и Rust переносит папку только оттуда.
    destination = tempfile.mkdtemp(prefix="music_tools_stems_")
    total = len(files)
    errors = []
    for index, source in enumerate(files):
        if cancel_event.is_set():
            raise CancelException("Отменено пользователем")
        name = os.path.basename(source)
        emit({"id": job_id, "event": "status",
              "message": f"Разделение {index + 1}/{total}: {name}"})

        def on_progress(value, index=index):
            overall = int((index + value / 100) / total * 100)
            emit({"id": job_id, "event": "progress", "percent": min(overall, 99)})

        try:
            stems_module.separate_file(
                sys.executable, BUNDLED_FFMPEG, source, destination, model, selected,
                cancel_event, on_progress,
            )
        except CancelException:
            raise
        except Exception as exc:
            errors.append(f"Не удалось разделить {name}: {exc}")

    if errors:
        shutil.rmtree(destination, ignore_errors=True)
        raise RuntimeError("Некоторые файлы не были разделены:\n" + "\n".join(errors))

    emit({"id": job_id, "event": "progress", "percent": 100})
    return {"path": destination, "message": "Разделение завершено."}


def run_request(request):
    op = request.get("op")
    job_id = request.get("id", 0)

    if op == "ping":
        emit({
            "id": job_id,
            "event": "ok",
            "result": {
                "yt_dlp": getattr(yt_dlp, "version", None).__version__ if yt_dlp else None,
                "python": sys.version.split()[0],
            },
        })
        return

    cancel_event = threading.Event()
    _CANCEL_EVENTS[job_id] = cancel_event

    try:
        if op == "download":
            result = download(request, job_id, cancel_event)
            emit({"id": job_id, "event": "ok", "path": result["path"], "size": result["size"],
                  "message": result["message"]})
        elif op == "preview":
            preview(request, job_id)
        elif op == "convert":
            result = convert(request, job_id, cancel_event)
            emit({"id": job_id, "event": "ok", "path": result["path"],
                  "message": result["message"]})
        elif op == "analysis":
            result = analyze(request, job_id, cancel_event)
            emit({"id": job_id, "event": "ok", "message": result["message"]})
        elif op == "tags-read":
            result = tags_read(request, job_id)
            emit({"id": job_id, "event": "ok", "message": result["message"]})
        elif op == "tags-write":
            result = tags_write(request, job_id)
            emit({"id": job_id, "event": "ok", "message": result["message"]})
        elif op == "tags-shared":
            payload = {"fields": _shared_tags(request), "files": request.get("files") or []}
            emit({"id": job_id, "event": "data", "data": payload})
            emit({"id": job_id, "event": "ok", "message": "Готово"})
        elif op == "stems":
            result = stems(request, job_id, cancel_event)
            emit({"id": job_id, "event": "ok", "path": result["path"],
                  "message": result["message"]})
        else:
            raise ValueError(f"неизвестная операция: {op}")

    except CancelException:
        emit({"id": job_id, "event": "canceled"})
    except Exception as exc:
        log(traceback.format_exc().rstrip())
        emit({"id": job_id, "event": "error", "message": str(exc)})
    finally:
        _CANCEL_EVENTS.pop(job_id, None)


_CANCEL_EVENTS = {}


def _preload_modules():
    """Загружает тяжёлые модули до старта рабочих потоков.

    Импорт, начатый в рабочем потоке, на Windows может повесить процесс:
    импорт ждёт главный поток, а тот ждёт `join` рабочего. Поэтому и numpy,
    и mutagen грузятся здесь; без них анализ считает темп по Essentia, а
    теги возвращают отдельную ошибку.
    """
    loaded = {}
    for name in ("numpy", "mutagen"):
        try:
            __import__(name)
        except ImportError:
            loaded[name] = False
        else:
            loaded[name] = True
    return loaded


def main():
    # Все, что печатают библиотеки (yt-dlp пишет свою строку прогресса в
    # stdout), уходит в stderr: протокол — построчный JSON.
    sys.stdout = sys.stderr

    # Рабочий каталог — корень движка: относительные пути yt-dlp, шаблоны
    # `.part` и временные файлы ведут себя одинаково при любом запуске.
    os.chdir(_ENGINE_ROOT)

    if OVERRIDE_FFMPEG:
        import core.ffmpeg_utils as ffmpeg_utils

        # Тот же ffmpeg, что видят yt-dlp и конвертация в установленной версии.
        ffmpeg_utils.FFMPEG_PATH = BUNDLED_FFMPEG

    loaded = _preload_modules()
    log(f"сайдкар готов: Python {sys.version.split()[0]}, yt-dlp "
        f"{getattr(yt_dlp, 'version', None).__version__ if yt_dlp else 'нет'}, "
        f"ffmpeg {BUNDLED_FFMPEG}, numpy {'есть' if loaded['numpy'] else 'нет'}, "
        f"mutagen {'есть' if loaded['mutagen'] else 'нет'}")

    reader = threading.Thread(target=_read_requests, daemon=True)
    reader.start()
    reader.join()

    # Все задания завершились (Rust закрыл stdin) — выходим штатно.
    log("сайдкар завершает работу: stdin закрыт")


def _read_requests():
    for raw in sys.stdin:
        line = raw.strip()
        if not line:
            continue

        try:
            request = json.loads(line)
        except Exception as exc:
            log(f"не удалось разобрать запрос: {exc}")
            continue

        # id нужен, даже если запрос упадёт: без него Rust не узнает об ошибке
        # и задание висит до перезапуска приложения.
        job_id = request.get("id", 0)
        if not isinstance(job_id, int):
            log(f"запрос без числового id: {line[:200]}")
            continue

        if request.get("op") == "cancel":
            # job_id не задан — отменяем всё, что сейчас работает.
            for event in list(_CANCEL_EVENTS.values()):
                event.set()
            continue

        # Каждый запрос — в отдельном потоке: Rust может отменить задание,
        # пока выполняется длительное скачивание.
        thread = threading.Thread(target=_run_guarded, args=(request, job_id), daemon=True)
        thread.start()


def _run_guarded(request, job_id):
    """Не даёт рабочему потоку умереть молча: любое исключение — ответ Rust."""
    try:
        run_request(request)
    except Exception as exc:
        log(f"запрос {request.get('op')} упал вне обработчика: {exc}")
        emit({"id": job_id, "event": "error", "message": f"{type(exc).__name__}: {exc}"})


if __name__ == "__main__":
    main()
