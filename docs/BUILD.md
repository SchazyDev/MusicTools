# Сборка Music Tools

Документ описывает подготовку окружения, локальный запуск, сборку
исполняемого файла и установщика, а также запуск тестов.

Основное приложение — Tauri 2 (Rust) плюс интерфейс на Svelte. PyQt-версия
заморожена на 1.1.0 и собирается только для критических исправлений
(ветка `legacy/pyqt`).

## Требования

- Windows 10 или Windows 11, x64.
- Node.js 20 или новее и npm.
- Rust через [rustup](https://rustup.rs) (устойчивый канал, edition 2021).
- Microsoft C++ Build Tools: MSVC и Windows SDK.
- WebView2 Runtime — в Windows 11 он есть, в Windows 10 ставится
  автоматически или берётся из установщика (`webviewInstallerMode` в
  `tauri.conf.json`).
- Python 3.13 — только для скриптов подготовки (`prepare_sidecars.py`,
  `make_manifest.py`) и тестов Python-ветки.
- Docker Desktop — только для пересборки минимального `ffmpeg.exe`
  (`scripts/ffmpeg`).

Git LFS не нужен: тяжёлые бинарники в репозитории не хранятся.

## Движок и сайдкары

Скачивание и конвертация выполняются Python-движком: Rust-оболочка запускает
`utils/sidecar.py` встроенным Python и обменивается с ним строками JSON.
Движок переиспользует код `core/` из PyQt-версии, поэтому в релиз кладутся его
файлы, `yt-dlp` с зависимостями и `ffmpeg.exe`.

```powershell
npm run sidecars            # yt-dlp.exe, ffmpeg.exe, файлы движка
npm run engine              # встроенный Python 3.11 с torch и Demucs
npm run sidecars:check      # что готово, чего нет
npm run engine:check
```

`prepare_sidecars.py` скачивает `yt-dlp.exe` с последнего выпуска GitHub,
копирует `ffmpeg.exe` из корня репозитория или из `PATH`, переносит `core/` и
`utils/` (кроме `__pycache__`) в `src-tauri/resources` и кладёт рядом колесо
`yt_dlp-*.whl` с PyPI. Если `ffmpeg.exe` нет, положите его в корень проекта
или установите через `winget install Gyan.FFmpeg`.

Колесо нужно только отладочному запуску на системном Python
(`utils/engine_bootstrap.py` ставит из него пакет): в релизах yt-dlp больше
нет wheel-ассета, только `yt-dlp.exe` и архивы.

`prepare_engine_runtime.py` собирает из `python-build-standalone` архив Python
3.11 с `yt-dlp`, `requests`, `certifi`, `numpy`, `torch`, `torchaudio` и
`demucs`. Архив распаковывается в `src-tauri/resources/python`, пользователю
Python не нужен. При распаковке отбрасываются отладочные символы (`.pdb`),
Tcl/Tk и тесты.

После установки пакетов скрипт обрезает рантайм: удаляет `torch/lib/*.lib`
(импортные библиотеки для линковки C++-расширений, рантайму нужны только
`.dll`), `torch/include`, `torch/share` и пакеты `sympy`, `networkx`,
`mpmath`, `pip`, которые нужны только для сборки. Встроенный Python с torch
после обрезки занимает около 510 МБ вместо 1,4 ГБ. Повторить обрезку без
пересборки: `python scripts/prepare_engine_runtime.py --prune-only`.

## Минимальный ffmpeg

`ffmpeg.exe` в ресурсах — минимальная сборка (~22,5 МБ вместо ~139 МБ):
все нативные аудио-декодеры и контейнеры, кодирование `libmp3lame`,
`libvorbis`, `flac`, `pcm_*`, `aac`; без видео-библиотек (x264/x265/av1/vpx)
и лишних фильтров. HTTPS/HLS работают через schannel.

```powershell
docker build --output type=local,dest=build/ffmpeg scripts/ffmpeg
copy build\ffmpeg\out\ffmpeg.exe ffmpeg.exe
copy build\ffmpeg\out\ffmpeg.exe src-tauri\resources\ffmpeg.exe
```

Нужен Docker Desktop; на 20 ядрах сборка занимает около 4 минут. Проверено:
mp3, wav 16/24/32, flac 16/24, ogg, аудио из mp4/mkv/webm/avi/flv,
`-c copy` и HTTPS/HLS.
Полная сборка не нужна; если понадобится новый кодек — добавить его в
`scripts/ffmpeg/build.sh` и пересобрать.

Всё это попадает в установщик (`bundle.resources`); сборка отказывается
собирать установщик без файлов: `beforeBuildCommand` запускает
`npm run sidecars:check`. Рантайм дороже по весу, поэтому его наличие в
установщике проверяйте через `npm run engine:check` — в отладочной сборке он
не обязателен.

Для отладочного запуска встроенный Python не обязателен: если его нет, движок
берёт `python` из `PATH` (заглушки `Microsoft\WindowsApps` пропускаются),
а `utils/engine_bootstrap.py` ставит пакет `yt_dlp` из колеса в ресурсах,
затем с GitHub, затем из PyPI. Переопределить интерпретатор можно
переменной `MUSIC_TOOLS_PYTHON`.

## Окружение

```powershell
npm ci
npm install -g @tauri-apps/cli   # необязательно: CLI уже в devDependencies
```

CLI из `devDependencies` вызывается через `npx tauri`, поэтому глобальная
установка не обязательна.

## Локальный запуск

```powershell
npm run tauri dev
```

В отладочной сборке каталог ресурсов — `src-tauri/resources`, поэтому
сайдкары находятся без установки. Журнал пишется рядом с exe в
`src-tauri/target/debug`, уровень меняется переменной
`MUSIC_TOOLS_LOG_LEVEL` (`debug`, `info`, `warn`).

## Сборка установщика

```powershell
npm run sidecars
npm run engine
npm run tauri build
```

Результат:

- `src-tauri/target/release/music-tools.exe` — исполняемый файл;
- `src-tauri/target/release/bundle/nsis/Music Tools_<версия>_x64-setup.exe`;
- `src-tauri/target/release/bundle/msi/Music Tools_<версия>_x64_<язык>.msi`.

Установщик ставит приложение в профиль пользователя (`currentUser`) и не
требует прав администратора.

Сборка без установщика (быстрее, для проверки):

```powershell
npm run tauri build -- --no-bundle
```

## Тесты

```powershell
npm run check                      # svelte-check: типы интерфейса
cargo test --manifest-path src-tauri/Cargo.toml
python -m pytest -q                # Python-ветка (совместимость, скрипты)
```

Часть тестов Rust помечена `#[ignore]` и обращается к настоящему окружению
или сети. Они запускаются вручную:

```powershell
cargo test --manifest-path src-tauri/Cargo.toml -- --ignored
```

- `resolves_real_environment` — находит ли `yt-dlp` и `ffmpeg`;
- `updates_real_binary` — скачивает yt-dlp с GitHub и ставит в
  `%LOCALAPPDATA%\MusicTools\bin`;
- `download_real_url` — предпросмотр и скачивание mp3; адрес задаётся
  переменной `MUSIC_TOOLS_TEST_URL`, по умолчанию Vimeo (нужен интернет,
  некоторые сайты требуют входа);
- `convert_real_files` — конвертация в wav; нужен mp3 по пути из
  `MUSIC_TOOLS_TEST_SAMPLE`;
- `tests/download_manual.rs::download_manual_to_destination` — один mp3 и
  один mp4 через движок в `%TEMP%\music_tools_manual_check` (занимает
  несколько минут). Движок ищется в `src-tauri/resources`, поэтому при
  тестах против встроенного Python задайте `MUSIC_TOOLS_PYTHON`.

## Подпись обновлений

Пара ключей Ed25519 создаётся один раз:

```powershell
python scripts/gen_keys.py --out-dir keys
```

- `keys/public.key` — коммитится и вставляется в `PUBLIC_KEY` в
  `core/updater.py` и `src-tauri/src/update/mod.rs` (тест
  `test_python_and_rust_share_the_same_public_key` следит за совпадением);
- `keys/private.key` — **никогда не коммитится**, он в `.gitignore`.
  Храните резервную копию отдельно: без него выпускать обновления нельзя.

Манифест для релиза:

```powershell
python scripts/make_manifest.py --version 2.0.1 `
    --file "src-tauri/target/release/bundle/nsis/Music Tools_2.0.1_x64-setup.exe" `
    --url https://github.com/SchazyDev/MusicTools/releases/download/v2.0.1/Music-Tools_2.0.1_x64-setup.exe `
    --key keys/private.key --channel stable --out latest.json
python scripts/make_manifest.py --verify latest.json --public-key keys/public.key
```

`latest.json` загружается в релиз GitHub как отдельный ассет. Проверка
подписи для канала `stable` работает fail-closed: манифест без подписи или
с неверной подписью отклоняется.

## Python-ветка (заморожена)

Сборка PyQt-версии нужна только для исправлений ветки `legacy/pyqt`:

```powershell
python -m venv .venv
.\.venv\Scripts\Activate.ps1
pip install -r requirements-dev.txt
python main.py
pyinstaller main.spec
```

Inno Setup (`iscc`) нужен только для установщика PyQt-версии.
