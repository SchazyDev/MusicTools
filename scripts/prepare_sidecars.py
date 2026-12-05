"""Подготовка сайдкаров к сборке установщика Music Tools.

Скачивает `yt-dlp.exe`, копирует `ffmpeg.exe` и переносит код движка
(`core/` и `utils/`) в `src-tauri/resources`, чтобы `cargo tauri build`
положил их в установщик. Без этих файлов инструменты скачивания и
конвертации в релизе не работают: приложение ищет программы в каталоге
ресурсов, рядом с exe и в `PATH`, а движок ищется в `resources/utils`.

Использование:

    python scripts/prepare_sidecars.py            # скачать/скопировать всё
    python scripts/prepare_sidecars.py --check    # только проверить наличие
    python scripts/prepare_sidecars.py --force    # перезаписать существующие

Интерпретатор для движка готовит `scripts/prepare_engine_runtime.py`; веса
Demucs для вкладки «Стемы» скачивает сам этот скрипт.

Скрипт ничего не пишет вне `src-tauri/resources` и не требует прав
администратора.
"""

import argparse
import json
import shutil
import sys
import tempfile
import urllib.request
import zipfile
from pathlib import Path

RESOURCES_DIR = Path(__file__).resolve().parent.parent / "src-tauri" / "resources"
YTDLP_URL = "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe"
USER_AGENT = "MusicTools-Sidecars"
REPO_ROOT = Path(__file__).resolve().parent.parent


PYPI_VERSION_URL = "https://pypi.org/pypi/yt-dlp/json"

#: Колесо для офлайн-установки в системный Python (в релизах GitHub его нет).
WHEEL_PATTERN = "yt_dlp-*.whl"

#: Веса Demucs (4 и 6 стемов): те же файлы, что Demucs кладёт в кэш torch.
STEMS_CHECKPOINTS = (
    "955717e8-8726e21a.th",  # htdemucs
    "5c90dfd2-34c22ccb.th",  # htdemucs_6s
)
STEMS_MODEL_URL = "https://dl.fbaipublicfiles.com/demucs/hybrid_transformer/"


def download(url: str, destination: Path) -> None:
    request = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
    with urllib.request.urlopen(request, timeout=60) as response, open(destination, "wb") as out:
        shutil.copyfileobj(response, out)


def prepare_wheel() -> bool:
    """Кладёт колесо `yt_dlp` в ресурсы.

    Нужно для отладочного запуска на системном Python: `utils/engine_bootstrap.py`
    ставит из него пакет, когда pip не может достать yt-dlp сам. Установщик
    это колесо не использует (там встроенный Python), но и лишних мегабайт
    почти не добавляет: около 3 МБ.
    """
    existing = sorted(RESOURCES_DIR.glob(WHEEL_PATTERN))
    if existing:
        print(f"yt_dlp: колесо уже есть ({existing[0].name})")
        return True

    print("yt_dlp: выбор колеса с PyPI...")
    try:
        request = urllib.request.Request(PYPI_VERSION_URL, headers={"User-Agent": USER_AGENT})
        with urllib.request.urlopen(request, timeout=30) as response:
            data = json.load(response)
        wheels = [
            item
            for item in data["urls"]
            if item["filename"].startswith("yt_dlp-") and item["filename"].endswith(".whl")
        ]
        if not wheels:
            raise RuntimeError("в выпуске нет wheel-файла")
        wheel = wheels[0]

        with tempfile.TemporaryDirectory() as temp_dir:
            part = Path(temp_dir) / wheel["filename"]
            download(wheel["url"], part)
            for stale in RESOURCES_DIR.glob(WHEEL_PATTERN):
                stale.unlink()
            shutil.move(str(part), RESOURCES_DIR / wheel["filename"])
    except Exception as exc:  # noqa: BLE001
        # Не ошибка сборки: встроенный Python обходится без колеса.
        print(f"yt_dlp: колесо не скачано: {exc}", file=sys.stderr)
        return True

    print(f"yt_dlp: колесо сохранено ({wheel['filename']})")
    return True


def prepare_ytdlp(force: bool) -> bool:
    target = RESOURCES_DIR / "yt-dlp.exe"
    if target.exists() and not force:
        print(f"yt-dlp: уже есть ({target.stat().st_size} байт)")
        return True

    print("yt-dlp: скачивание...")
    try:
        with tempfile.TemporaryDirectory() as temp_dir:
            part = Path(temp_dir) / "yt-dlp.exe"
            download(YTDLP_URL, part)
            shutil.move(str(part), target)
    except Exception as exc:  # noqa: BLE001
        print(f"yt-dlp: ошибка загрузки: {exc}", file=sys.stderr)
        return False

    print(f"yt-dlp: сохранён ({target.stat().st_size} байт)")
    return True


def prepare_ffmpeg(force: bool) -> bool:
    target = RESOURCES_DIR / "ffmpeg.exe"
    if target.exists() and not force:
        print(f"ffmpeg: уже есть ({target.stat().st_size} байт)")
        return True

    candidates = [
        REPO_ROOT / "build" / "ffmpeg" / "out" / "ffmpeg.exe",
        REPO_ROOT / "ffmpeg.exe",
        Path(shutil.which("ffmpeg") or ""),
    ]
    for source in candidates:
        if source and source.is_file():
            shutil.copy2(source, target)
            print(f"ffmpeg: скопирован из {source} ({target.stat().st_size} байт)")
            return True

    print(
        "ffmpeg: не найден. Соберите минимальный через scripts/ffmpeg, "
        "положите ffmpeg.exe в корень репозитория или установите его в PATH.",
        file=sys.stderr,
    )
    return False


def prepare_engine() -> bool:
    """Копирует Python-движок (`core/` и `utils/`) в каталог ресурсов.

    Оболочка запускает `resources/utils/sidecar.py` интерпретатором из
    ресурсов, поэтому рядом должны лежать импортируемые `core/ffmpeg_utils.py`
    и `utils/constants.py`.
    """
    sources = REPO_ROOT / "core", REPO_ROOT / "utils"
    copied = 0
    for source in sources:
        target = RESOURCES_DIR / source.name
        target.mkdir(parents=True, exist_ok=True)
        for path in source.rglob("*"):
            if not path.is_file() or "__pycache__" in path.parts:
                continue
            # Профиль Essentia — не Python, но движок передаёт его экстрактору.
            if path.suffix not in (".py", ".yaml"):
                continue
            relative = path.relative_to(source)
            destination = target / relative
            destination.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(path, destination)
            copied += 1

    required = [
        RESOURCES_DIR / "utils" / "sidecar.py",
        RESOURCES_DIR / "utils" / "engine_bootstrap.py",
        RESOURCES_DIR / "utils" / "essentia_profile.yaml",
        RESOURCES_DIR / "core" / "ffmpeg_utils.py",
        RESOURCES_DIR / "utils" / "constants.py",
    ]
    missing = [path.name for path in required if not path.is_file()]
    if missing:
        print(f"движок: отсутствуют файлы {', '.join(missing)}", file=sys.stderr)
        return False

    print(f"движок: скопировано {copied} файлов")
    # Копии пересоздаются при каждой сборке: байткод от прошлых версий Python
    # не должен попасть в установщик.
    for cache in (RESOURCES_DIR / "core", RESOURCES_DIR / "utils"):
        for stale in cache.rglob("__pycache__"):
            shutil.rmtree(stale, ignore_errors=True)
    return True


def prepare_stems(force: bool) -> bool:
    """Скачивает веса Demucs в `resources/torch`: установка работает офлайн.

    Веса — те же файлы, которые Demucs положил бы в `%USERPROFILE%\\.cache\\torch`
    при первом запуске. Ссылки закреплены версией модели.
    """
    checkpoints = [
        RESOURCES_DIR / "torch" / "hub" / "checkpoints" / name
        for name in STEMS_CHECKPOINTS
    ]
    missing = [
        path for path in checkpoints
        if force or not path.is_file() or path.stat().st_size == 0
    ]
    if not missing:
        print("стемы: веса уже есть")
        return True

    for checkpoint in missing:
        checkpoint.parent.mkdir(parents=True, exist_ok=True)
        print(f"стемы: скачиваю веса {checkpoint.name}...")
        try:
            download(STEMS_MODEL_URL + checkpoint.name, checkpoint)
        except Exception as exc:  # noqa: BLE001
            print(f"стемы: не удалось скачать веса: {exc}", file=sys.stderr)
            return False
    return True


def check() -> int:
    missing = []
    for name in ("yt-dlp.exe", "ffmpeg.exe"):
        path = RESOURCES_DIR / name
        if path.is_file() and path.stat().st_size > 0:
            print(f"{name}: есть ({path.stat().st_size} байт)")
        else:
            print(f"{name}: отсутствует")
            missing.append(name)
    for name in ("utils/sidecar.py", "utils/engine_bootstrap.py", "core/ffmpeg_utils.py", "utils/constants.py"):
        path = RESOURCES_DIR / name
        if path.is_file():
            print(f"{name}: есть")
        else:
            print(f"{name}: отсутствует")
            missing.append(name)
    weights = [RESOURCES_DIR / "torch" / "hub" / "checkpoints" / name for name in STEMS_CHECKPOINTS]
    present = [path for path in weights if path.is_file() and path.stat().st_size > 0]
    for path in present:
        print(f"стемы: веса {path.name} есть ({path.stat().st_size // (1024 * 1024)} МБ)")
    for path in weights:
        if path not in present:
            print(f"стемы: веса {path.name} отсутствуют (обновите: npm run sidecars)")
            missing.append(path.name)
    wheels = sorted(RESOURCES_DIR.glob(WHEEL_PATTERN))
    if wheels:
        print(f"{wheels[0].name}: есть")
    else:
        print(f"{WHEEL_PATTERN}: отсутствует (обновите: npm run sidecars)")
    return 1 if missing else 0


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description="Подготовить сайдкары для установщика")
    parser.add_argument("--check", action="store_true", help="только проверить наличие")
    parser.add_argument("--force", action="store_true", help="перезаписать существующие файлы")
    args = parser.parse_args(argv)

    if args.check:
        return check()

    RESOURCES_DIR.mkdir(parents=True, exist_ok=True)
    ok = prepare_ytdlp(args.force)
    ok = prepare_ffmpeg(args.force) and ok
    ok = prepare_wheel() and ok
    ok = prepare_engine() and ok
    ok = prepare_stems(args.force) and ok

    if not ok:
        print("Подготовка не завершена: сборка установщика даст нерабочее приложение.", file=sys.stderr)
        return 1

    print("Сайдкары готовы.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
