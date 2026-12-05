"""Сборка встроенного Python для Python-движка Music Tools.

Берёт самую свежую публикацию `python-build-standalone`
(https://github.com/astral-sh/python-build-standalone), распаковывает
`install_only`-архив и ставит в него `yt-dlp` с зависимостями. Результат —
`src-tauri/resources/python/`, который попадает в установщик и в обновление.
Пользователю Python не нужен.

Использование:

    python scripts/prepare_engine_runtime.py              # сборка (нужен сеть)
    python scripts/prepare_engine_runtime.py --check      # только проверить
    python scripts/prepare_engine_runtime.py --force      # пересобрать
    python scripts/prepare_engine_runtime.py --prune-only # облегчить готовый рантайм

Почему провайдер сайта может сломать `yt_dlp`: при удалении репозитория
`yt-dlp/yt-dlp` пакет на PyPI тоже становится недоступен. Поэтому `yt_dlp`
ставится в архив при сборке, а в рантайме `engine_bootstrap.py` лишь
переустанавливает `yt-dlp.exe` из того же локального архива и не зависит
от сети для запуска движка.
"""

import argparse
import json
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
import urllib.request
from pathlib import Path

PYTHON_SERIES = "3.11"
RELEASES_API = "https://api.github.com/repos/astral-sh/python-build-standalone/releases?per_page=5"
RUNTIME_DIR = Path(__file__).resolve().parent.parent / "src-tauri" / "resources" / "python"
RUNTIME_MARKER = RUNTIME_DIR / "runtime.txt"

#: Зависимости yt-dlp и анализа, которые нужны для обычной работы (TLS, сети),
#: и разделение на стемы (torch CPU, torchaudio, demucs). Версии torch и
#: torchaudio закреплены парами: demucs 4.0.1 на torchaudio 2.11 требует
#: torchcodec, поэтому берутся совместимые 2.5.1.
REQUIREMENTS = [
    "numpy",
    "yt-dlp",
    "certifi",
    "mutagen",
    "pycryptodomex",
    "requests",
    "urllib3",
    "websockets",
    "soundfile",
    "torch==2.5.1",
    "torchaudio==2.5.1",
    "demucs==4.0.1",
]
USER_AGENT = "MusicTools-Engine-Runtime"


def log(message: str) -> None:
    print(message, flush=True)


def find_runtime_url() -> str:
    """Ссылка на самый свежий `install_only`-архив нужной ветки Python."""
    request = urllib.request.Request(RELEASES_API, headers={"User-Agent": USER_AGENT})
    with urllib.request.urlopen(request, timeout=60) as response:
        releases = json.load(response)

    pattern = f"cpython-{PYTHON_SERIES}."
    for release in releases:
        assets = sorted(
            asset["name"]
            for asset in release.get("assets") or []
            if asset["name"].startswith(pattern)
            and "-x86_64-pc-windows-msvc-install_only.tar.gz" in asset["name"]
        )
        if not assets:
            continue
        name = assets[0]
        return f"https://github.com/astral-sh/python-build-standalone/releases/download/{release['tag_name']}/{name}"
    raise RuntimeError(f"не найден архив python-build-standalone для Python {PYTHON_SERIES}")


def fetch(url: str, target: Path) -> None:
    request = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
    with urllib.request.urlopen(request, timeout=600) as response, open(target, "wb") as out:
        shutil.copyfileobj(response, out, length=1024 * 1024)


def extract(archive: Path, target: Path) -> None:
    """Распаковывает `install_only`-архив (в нём один каталог `python/`)."""
    with tarfile.open(archive, "r:gz") as tar:
        members = []
        for member in tar.getmembers():
            if not member.name.startswith("python/"):
                continue
            member.name = member.name[len("python/"):]
            members.append(member)
        # Отладочные символы не нужны: это треть веса архива.
        drop_time = time.time() - 3600
        for member in members:
            if member.name.endswith(".pdb"):
                continue
            tar.extract(member, target, filter="data", set_attrs=False)
        for member in members:
            if member.name.endswith(".pdb"):
                continue
            path = target / member.name
            if path.exists():
                os.utime(path, (drop_time, drop_time))


def prune(runtime: Path) -> None:
    """Убирает лишнее: заголовки, тесты, Tcl/Tk и idle — движку они не нужны."""
    for name in ("include", "libs", "tcl", "Lib/test", "Lib/ensurepip", "Lib/lib2to3", "Lib/idlelib"):
        path = runtime / name
        if path.exists():
            shutil.rmtree(path, ignore_errors=True)
    for name in ("DLLs/tcl86t.dll", "DLLs/tk86t.dll", "DLLs/_tkinter.pyd"):
        path = runtime / name
        if path.exists():
            path.unlink()


#: Пакеты, которые приходят как зависимости torch, но движку не нужны.
#: Проверено запуском Demucs: импорт torch/torchaudio/demucs и разделение
#: файла работают без них. `torchgen`, `torch/testing` и `torch/_inductor`
#: удалять нельзя — их импортирует сам torch.
PACKAGE_PRUNE_DIRS = ("sympy", "networkx", "mpmath", "pip")


def prune_packages(runtime: Path) -> None:
    """Убирает из site-packages то, что нужно только для сборки C++-расширений.

    `torch/lib/*.lib` — импортные библиотеки для линковки; рантайму нужны
    только `.dll`. Без этой чистки torch с зависимостями занимает больше
    гигабайта, а после — около 350 МБ.
    """
    site = runtime / "Lib" / "site-packages"
    torch = site / "torch"
    for name in ("include", "share", "test"):
        shutil.rmtree(torch / name, ignore_errors=True)
    for pattern in ("*.lib", "*.pdb"):
        for path in (torch / "lib").glob(pattern):
            path.unlink()
    (torch / "bin" / "protoc.exe").unlink(missing_ok=True)
    for name in PACKAGE_PRUNE_DIRS:
        shutil.rmtree(site / name, ignore_errors=True)


def install_packages() -> None:
    """Ставит `yt-dlp` и зависимости внутри архива, не касаясь системного Python."""
    env = dict(
        os.environ,
        PYTHONUTF8="1",
        PYTHONIOENCODING="utf-8",
        PIP_DISABLE_PIP_VERSION_CHECK="1",
        PIP_TARGET=str(RUNTIME_DIR / "Lib" / "site-packages"),
    )
    command = [str(RUNTIME_DIR / "python.exe"), "-m", "pip", "install",
               "--no-warn-script-location", *REQUIREMENTS]
    result = subprocess.run(command, env=env, capture_output=True, text=True,
                            encoding="utf-8", errors="replace")
    if result.returncode != 0:
        detail = (result.stderr or result.stdout).strip().splitlines()
        raise RuntimeError(detail[-1] if detail else "pip завершился с ошибкой")


def build() -> int:
    url = find_runtime_url()
    log(f"архив: {url.rsplit('/', 1)[-1]}")

    with tempfile.TemporaryDirectory() as temp:
        archive = Path(temp) / "runtime.tar.gz"
        log("скачиваю архив")
        fetch(url, archive)

        staging = Path(temp) / "python"
        staging.mkdir()
        log("распаковываю")
        extract(archive, staging)
        prune(staging)

        RUNTIME_DIR.mkdir(parents=True, exist_ok=True)
        for item in staging.iterdir():
            destination = RUNTIME_DIR / item.name
            if item.is_dir():
                shutil.copytree(item, destination, dirs_exist_ok=True)
            else:
                shutil.copy2(item, destination)

    log("ставлю yt-dlp и зависимости")
    install_packages()
    prune_packages(RUNTIME_DIR)
    RUNTIME_MARKER.write_text(url + "\n", encoding="utf-8")

    # Веса Demucs нужны установщику: скачивать модель при первом запуске нельзя.
    import prepare_sidecars

    if not prepare_sidecars.prepare_stems(force=False):
        print("сборка не завершена: веса Demucs не скачались", file=sys.stderr)
        return 1

    if not (RUNTIME_DIR / "Lib" / "site-packages" / "yt_dlp").is_dir():
        print("сборка не завершена: yt_dlp не установился", file=sys.stderr)
        return 1

    return check()


def check(deep: bool = False) -> int:
    python = RUNTIME_DIR / "python.exe"
    if not python.is_file() or not RUNTIME_MARKER.is_file():
        print(f"встроенный Python: отсутствует ({RUNTIME_DIR})", file=sys.stderr)
        return 1

    version = subprocess.run([str(python), "--version"], capture_output=True, text=True)
    probe = subprocess.run(
        [str(python), "-c", "import yt_dlp; print(yt_dlp.version.__version__)"],
        capture_output=True,
        text=True,
        cwd=RUNTIME_DIR,
        env=dict(os.environ, PYTHONUTF8="1"),
    )
    if probe.returncode != 0:
        print(f"встроенный Python: yt_dlp не импортируется: {probe.stderr.strip()}", file=sys.stderr)
        return 1

    if deep:
        stems = subprocess.run(
            [str(python), "-c", "import torch, torchaudio, demucs"],
            capture_output=True,
            text=True,
            cwd=RUNTIME_DIR,
            env=dict(os.environ, PYTHONUTF8="1"),
        )
        if stems.returncode != 0:
            print(f"встроенный Python: Demucs не импортируется: {stems.stderr.strip()}", file=sys.stderr)
            return 1

    size = sum(path.stat().st_size for path in RUNTIME_DIR.rglob("*") if path.is_file())
    print(f"встроенный Python: {version.stdout.strip()}, yt-dlp {probe.stdout.strip()}, "
          f"{size / 1024 / 1024:.1f} МБ")
    return 0


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description="Собрать встроенный Python для движка Music Tools")
    parser.add_argument("--check", action="store_true", help="только проверить готовность")
    parser.add_argument("--force", action="store_true", help="пересобрать поверх существующей копии")
    parser.add_argument("--prune-only", action="store_true", help="облегчить уже собранный рантайм")
    args = parser.parse_args(argv)

    if args.check:
        return check()
    if args.prune_only:
        if not RUNTIME_DIR.is_dir():
            print(f"встроенный Python: отсутствует ({RUNTIME_DIR})", file=sys.stderr)
            return 1
        prune(RUNTIME_DIR)
        prune_packages(RUNTIME_DIR)
        return check(deep=True)
    if RUNTIME_MARKER.is_file() and not args.force:
        return check()
    return build()


if __name__ == "__main__":
    raise SystemExit(main())
