"""Bootstrap для Python-движка: ставит `yt-dlp` в системный Python.

Rust-оболочка запускает этот файл только когда встроенного рантайма нет
(отладочный запуск на системном Python). Нужен один раз и после каждого
обновления приложения:

1. пакет уже импортируется — выходит сразу (0.3 с);
2. если пакет — удалённая заглушка (GitHub бранит такой клиент) или его нет,
   ставит `yt-dlp` из локальной копии колеса (`resources/yt_dlp-*.whl`),
   затем напрямую с GitHub, затем из PyPI;
3. сохраняет скачанное колесо в кэш `%LOCALAPPDATA%\\MusicTools\\wheels`,
   чтобы следующая проверка обходилась без сети.

В stdout — только строка `OK` при успехе; диагностика идёт в stderr.

Код выхода 0 — можно запускать `sidecar.py`, 1 — установить не удалось.

Важно: в релизах yt-dlp нет wheel-ассета (только `yt-dlp.exe`,
`yt-dlp.tar.gz` и `yt-dlp_win.zip`), поэтому офлайн-копия колеса кладётся в
ресурсы при сборке установщика (`scripts/prepare_sidecars.py`).
"""

import glob
import os
import shutil
import subprocess
import sys
import tempfile
import urllib.request

USER_AGENT = "MusicTools-Engine"
GITHUB_LATEST = "https://github.com/yt-dlp/yt-dlp/releases/latest/download/"
DEFAULT_WHEEL = "yt_dlp-2026.11.23-py3-none-any.whl"
PYPI_INDEX = "https://pypi.org/simple/yt-dlp/"


def log(message):
    sys.stderr.write(f"{message}\n")
    sys.stderr.flush()


def site_package_dir():
    """Каталог пакетов этого Python: без виртуального окружения pip не создаёт."""
    script = "import sysconfig; print(sysconfig.get_paths()['purelib'])"
    result = subprocess.run([sys.executable, "-c", script], capture_output=True, text=True)
    if result.returncode != 0:
        raise RuntimeError(result.stderr.strip() or "не удалось определить путь site-packages")
    return result.stdout.strip()


def installed_package_dir():
    try:
        import yt_dlp  # noqa: F401
    except Exception:
        return None
    return os.path.dirname(yt_dlp.__file__)


def is_usable():
    """Пакет импортируется и не является удалённой заглушкой."""
    package = installed_package_dir()
    if package is None:
        return False
    return not os.path.isdir(os.path.join(package, "extractor", "_removed"))


def engine_root():
    """Корень движка: репозиторий в разработке или каталог ресурсов в релизе."""
    return os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def local_wheels():
    """Колеса, положенные рядом с движком при сборке установщика."""
    return sorted(glob.glob(os.path.join(engine_root(), "yt_dlp-*.whl")))


def wheel_cache_dir():
    base = os.environ.get("LOCALAPPDATA") or tempfile.gettempdir()
    path = os.path.join(base, "MusicTools", "wheels")
    os.makedirs(path, exist_ok=True)
    return path


def fetch(url, target):
    request = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
    with urllib.request.urlopen(request, timeout=120) as response, open(target, "wb") as out:
        shutil.copyfileobj(response, out)


def install_wheel(path):
    """Офлайн-установка: ставит пакет рядом, не трогая окружение пользователя."""
    result = subprocess.run(
        [sys.executable, "-m", "pip", "install", "--no-index", "--no-deps", "--upgrade", path],
        capture_output=True,
        text=True,
    )
    if result.returncode != 0:
        tail = (result.stderr or result.stdout).strip().splitlines()
        raise RuntimeError(tail[-1] if tail else "pip завершился с ошибкой")


def install_from_pypi():
    """Запасной путь: индекс PyPI сам отдаёт колесо нужной версии."""
    result = subprocess.run(
        [sys.executable, "-m", "pip", "install", "--upgrade", "--only-binary", ":all:", "yt-dlp"],
        capture_output=True,
        text=True,
    )
    if result.returncode != 0:
        tail = (result.stderr or result.stdout).strip().splitlines()
        raise RuntimeError(tail[-1] if tail else "pip завершился с ошибкой")


def try_candidates():
    """Перебирает источники колеса по порядку и возвращает первый успешный."""
    errors = []

    candidates = local_wheels()
    cache = os.path.join(wheel_cache_dir(), DEFAULT_WHEEL)
    if os.path.isfile(cache) and cache not in candidates:
        candidates.append(cache)

    for wheel in candidates:
        try:
            install_wheel(wheel)
            log(f"движок: yt-dlp установлен из {wheel}")
            return True
        except Exception as exc:  # noqa: BLE001
            errors.append(f"{os.path.basename(wheel)}: {exc}")

    target = os.path.join(wheel_cache_dir(), DEFAULT_WHEEL)
    try:
        log(f"движок: скачиваю {DEFAULT_WHEEL}")
        fetch(GITHUB_LATEST + DEFAULT_WHEEL, target)
        install_wheel(target)
        log("движок: yt-dlp установлен с GitHub")
        return True
    except Exception as exc:  # noqa: BLE001
        errors.append(f"GitHub: {exc}")

    try:
        install_from_pypi()
        log(f"движок: yt-dlp установлен из PyPI ({PYPI_INDEX})")
        return True
    except Exception as exc:  # noqa: BLE001
        errors.append(f"PyPI: {exc}")

    for error in errors:
        log(f"движок: источник не подошёл: {error}")
    return False


def main():
    if is_usable():
        print("OK")
        return 0

    try:
        site_dir = site_package_dir()
    except Exception as exc:  # noqa: BLE001
        log(f"движок: {exc}")
        return 1

    os.makedirs(site_dir, exist_ok=True)

    if not try_candidates():
        log("движок: не удалось установить yt-dlp ни из одного источника")
        return 1

    # Подхватываем свежеустановленный пакет (модуль мог быть уже импортирован).
    for name in [module for module in sys.modules if module == "yt_dlp" or module.startswith("yt_dlp.")]:
        del sys.modules[name]

    if installed_package_dir() is None:
        log("движок: yt-dlp установлен, но не импортируется")
        return 1

    print("OK")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
