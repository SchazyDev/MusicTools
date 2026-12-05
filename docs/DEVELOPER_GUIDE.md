# Music Tools — руководство для разработчика

Документ описывает всё приложение целиком: от точки входа до сборки
установщика. Его можно читать, зная только Rust, TypeScript/Svelte или Python:
каждый слой объясняется с нуля, а связи между слоями показаны на реальных
именах файлов, команд и полей JSON.

Оглавление:

1. [Что это за продукт](#1-что-это-за-продукт)
2. [Карта репозитория](#2-карта-репозитория)
3. [Архитектура в одном экране](#3-архитектура-в-одном-экране)
4. [Слой фронтенда (Svelte 5)](#4-слой-фронтенда-svelte-5)
5. [IPC-контракт](#5-ipc-контракт)
6. [Ядро Rust](#6-ядро-rust)
7. [Python-движок](#7-python-движок)
8. [Инструменты по одному](#8-инструменты-по-одному)
9. [Автообновление и подпись](#9-автообновление-и-подпись)
10. [Сборка и релиз](#10-сборка-и-релиз)
11. [Тесты и проверка](#11-тесты-и-проверка)
12. [Известные ограничения и риски](#12-известные-ограничения-и-риски)
13. [Как менять проект](#13-как-менять-проект)

---

## 1. Что это за продукт

**Music Tools** — настольная программа для Windows 10/11 x64. Она умеет:

- скачивать видео/аудио по ссылке (YouTube, VK и другие сайты, которые
  поддерживает `yt-dlp`);
- конвертировать локальные медиафайлы в mp3/wav/flac/ogg (ffmpeg);
- анализировать темп (BPM) и тональность файлов;
- читать и записывать теги аудиофайлов (mutagen);
- разделять трек на стемы (4 или 6) моделью Demucs;
- обновлять себя через GitHub-релизы.

Ключевое архитектурное решение: **всё, что обрабатывает звук, выполняется
Python-движком**, а не в Rust. Rust — это оболочка: окно, задания, файловая
система, сеть, обновления, трей. Так переиспользуется код старой PyQt-версии
(`core/`, `utils/`) без дублирования на Rust, а пользователю не нужен
установленный Python — интерпретатор встроен в установщик.

Целевая платформа одна — Windows. Поэтому в коде много windows-специфичных
мест (реестр для автозапуска, `CREATE_NO_WINDOW`, `taskkill`, замена exe
bat-скриптом). Тексты интерфейса и ошибок — на русском, без эмодзи.

---

## 2. Карта репозитория

```
FaunaTools/
├── src/                      ФРОНТЕНД (Svelte 5 + TypeScript)
│   ├── main.ts               точка входа, монтирует App.svelte
│   ├── App.svelte            оболочка: вкладки, статусбар, событие обновления
│   ├── components/
│   │   └── UpdateChecker.svelte   кнопка проверки/установки обновления
│   ├── lib/
│   │   ├── ipc.ts            ЕДИНСТВЕННОЕ место, где фронтенд знает имена команд
│   │   └── panes.ts          сопоставление вида инструмента и Svelte-компонента
│   ├── tools/                по одному компоненту на вкладку
│   │   ├── DownloadPane.svelte
│   │   ├── ConvertPane.svelte
│   │   ├── AnalysisPane.svelte
│   │   ├── TagsPane.svelte
│   │   ├── StemsPane.svelte
│   │   └── AboutPane.svelte
│   └── styles/global.css     палитра и общие классы (.card, .field, .error …)
│
├── src-tauri/                ЯДРО RUST (Tauri 2)
│   ├── Cargo.toml            зависимости, профиль release
│   ├── build.rs              tauri-build
│   ├── tauri.conf.json       окно, трей, бандл, ресурсы
│   ├── installer.nsh         обновление: удаляет файлы, обрезанные из движка
│   ├── capabilities/
│   │   └── default.json      разрешения Tauri (окно, диалоги, события)
│   ├── icons/                иконки приложения и трея
│   ├── essentia/             встроенный exe Essentia (xz) + README
│   ├── keyfinder/            встроенный keyfinder.exe + README
│   ├── resources/            ГЕНЕРИРУЕТСЯ скриптами, в git не хранится
│   │   ├── python/           встроенный Python с yt-dlp, numpy, mutagen
│   │   ├── core/  utils/     копия Python-кода движка
│   │   ├── torch/            веса Demucs (torch/hub/checkpoints/*.th)
│   │   ├── ffmpeg.exe, yt-dlp.exe, yt_dlp-*.whl
│   └── src/
│       ├── main.rs           точка входа desktop-приложения
│       ├── lib.rs            сборка Builder, регистрация команд, setup
│       ├── commands.rs       все IPC-команды
│       ├── state.rs          разделяемое состояние AppState
│       ├── jobs.rs           реестр заданий, события, отмена
│       ├── settings.rs       %APPDATA%\MusicTools\settings.json
│       ├── logging.rs        журнал в файл с ротацией
│       ├── tray.rs           трей, автозапуск, закрытие в трей
│       ├── tools_registry.rs реестр вкладок (серверная часть UI)
│       ├── update/           проверка и установка обновлений
│       │   └── mod.rs
│       └── tools/            инструменты и Python-движок
│           ├── engine.rs             запуск и протокол Python-движка
│           ├── sidecar/mod.rs        поиск yt-dlp/ffmpeg, запуск процессов, ffmpeg-аргументы
│           ├── download/mod.rs       задание скачивания
│           ├── convert/mod.rs        задание конвертации
│           ├── analysis/mod.rs       задание анализа + распаковка Essentia/keyfinder
│           ├── tags/mod.rs           задание чтения/записи тегов
│           ├── stems/mod.rs          задание разделения на стемы
│           ├── ytdlp_update/mod.rs   самообновление yt-dlp
│           └── save.rs               перенос готовых файлов из %TEMP%
│
├── core/                     PYTHON-БИБЛИОТЕКА обработки
│   ├── ffmpeg_utils.py       аргументы и запуск ffmpeg, прогресс
│   ├── downloader.py         (наследие PyQt) скачивание через yt-dlp
│   ├── converter.py          (наследие PyQt) ConvertThread
│   ├── file_ops.py           копирование файлов (другого назначения)
│   ├── preview.py, settings.py, updater.py (наследие PyQt)
│   └── tools/base.py         ToolWorker/ToolError — прообраз JobRegistry
│
├── utils/                    PYTHON-ДВИЖОК
│   ├── sidecar.py            ЕДИНЫЙ скрипт-движок: цикл запросов и все операции
│   ├── stems.py              Demucs: модели, именование, разделение
│   ├── tags.py               mutagen: чтение/запись тегов
│   ├── constants.py          общие константы движка
│   ├── engine_bootstrap.py   докладка yt-dlp для отладочного системного Python
│   ├── logger.py             логгер для Python-ветки
│   └── essentia_profile.yaml профиль Essentia (только темп и тональность)
│
├── scripts/                  ПОДГОТОВКА К СБОРКЕ (Python)
│   ├── prepare_sidecars.py       yt-dlp.exe, ffmpeg.exe, core/, utils/, wheel
│   ├── prepare_engine_runtime.py встроенный Python, обрезка torch
│   ├── fetch_essentia.py         скачивание сборки Essentia в src-tauri/essentia
│   ├── make_manifest.py          генерация и подпись latest.json
│   ├── gen_keys.py               генерация ключей Ed25519
│   └── ffmpeg/                   Docker-сборка минимального ffmpeg.exe
│
├── tests/                    pytest: движок, теги, стемы, обновления
├── docs/                     BUILD.md, RELEASE.md, QA.md, TAURI_ARCHITECTURE.md, этот файл
├── ui/                       НАСЛЕДИЕ PyQt, в сборке Tauri не участвует
├── release/                  локальные артефакты релиза (не в git)
├── package.json              скрипты npm, версия фронтенда
├── vite.config.ts            сборка фронтенда
└── tsconfig.json
```

**Важно про `core/` и `utils/`.** `core/` — это библиотека обработки из
PyQt-версии 1.1.0. Актуальный движок использует из неё только
`ffmpeg_utils.py` (через `utils/sidecar.py`). Остальные модули `core/`
(`downloader.py`, `converter.py`, `preview.py`, `updater.py`, `settings.py`)
и вся папка `ui/` — замороженное наследие; в Tauri-сборке они либо не
подключаются, либо существуют как источник поведения, по которому писалась
Rust-реализация. Это осознанно: они не должны «оживать» случайно.

---

## 3. Архитектура в одном экране

Три слоя и две точки связи:

```
┌─────────────────────────── WebView2 ────────────────────────────┐
│  Svelte 5 (src/)     вкладки = panes.ts + реестр инструментов     │
└──────────────┬───────────────────────────────────────────────────┘
               │ invoke(...)            ▲  listen("job://event")
               │ (команды)              │  (события заданий)
┌──────────────▼────────────────────────┴──────────────────────────┐
│  Rust (src-tauri/src/)                                            │
│   commands.rs → jobs.rs (JobRegistry, задачи, отмена)             │
│   tools/<имя>/mod.rs → engine.rs → stdin/stdout JSON              │
│   update/, settings.rs, tray.rs, logging.rs                      │
└──────────────┬───────────────────────────────────────────────────┘
               │ строки JSON в stdin / stdout
┌──────────────▼───────────────────────────────────────────────────┐
│  Python-движок: utils/sidecar.py (встроенный Python)              │
│   download/preview → yt-dlp  |  convert → ffmpeg                  │
│   analysis → ffmpeg + Essentia + keyfinder                        │
│   tags → mutagen  |  stems → ffmpeg + Demucs (отдельный процесс)  │
└──────────────────────────────────────────────────────────────────┘
```

Три инварианта, на которых держится всё:

1. **Долгая операция = задание с `job_id`.** Команда не ждёт работу: она
   регистрирует задание в `JobRegistry` и сразу возвращает номер. Прогресс,
   статус и результат приходят во фронтенд **одним** Tauri-событием
   `job://event`.
2. **Фронтенд не знает имён команд напрямую** — только через `src/lib/ipc.ts`.
   Это единственный файл, где встречаются строки вроде `"download_start"`.
3. **Звук считает Python.** Rust никогда не декодирует и не кодирует аудио
   сам; он передаёт пути и параметры движку и переводит его события в события
   задания.

---

## 4. Слой фронтенда (Svelte 5)

### 4.1 Точка входа и оболочка

`src/main.ts` монтирует `App.svelte` в элемент `#app`.

`src/App.svelte`:

- при `onMount` параллельно вызывает `commands.getTools()` и `commands.appInfo()`;
- вкладки строятся из массива `ToolDescriptor`, порядок — по полю `order`;
- тело активной вкладки выбирается через `panes[tool.kind]`
  (`src/lib/panes.ts`), каждая панель получает пропсы `{ descriptor, info }`;
- слушает событие `update://available` и передаёт версию в `UpdateChecker`;
- нижняя строка состояния показывает ОС и результат проверки обновлений.

Добавить вкладку с точки зрения фронтенда = добавить один компонент в
`src/tools/` и одну строку в `panes.ts`. Плюс запись в Rust — см. 6.7.

### 4.2 Контракт IPC в TypeScript

`src/lib/ipc.ts` — это «зеркало» Rust-типов:

- экспортирует типы, повторяющие Rust-структуры (`ToolDescriptor`, `AppInfo`,
  `Settings`, `DownloadParams`, `AnalysisResult`, `TagFields`, `StemsParams`,
  `UpdateInfo`, `SidecarStatus`, `YtDlpStatus`);
- экспортирует объект `commands` — обёртки над `invoke("имя_команды", {…})`;
- экспортирует `JobEvent` — размеченное объединение по полю `state`:
  `"progress" | "status" | "ok" | "data" | "canceled" | "failed"`;
- экспортирует `onJobEvent(handler)` — подписку на `job://event`;
- экспортирует `isTerminal(event)` и `describeError(error)`.

Изменение любой команды или типа обязано попасть и в Rust, и сюда — иначе
`svelte-check` или сборка не заметят расхождение (типы проверяются на этапе
`npm run build`, см. 10).

### 4.3 Реактивность

Используются руны Svelte 5: `$state` (изменяемое состояние), `$props`
(входные пропсы), `$derived` (вычисляемые значения), `$effect` (реакция на
изменение). Библиотеки сторов нет: каждая вкладка владеет своим состоянием.

### 4.4 Типовой поток вкладки с очередью

Конвертация, анализ, теги и стемы сделаны по одному образцу:

1. список файлов (`files`) наполняется кнопкой «Добавить файлы» и
   drag&drop (`getCurrentWebview().onDragDropEvent`);
2. пользователь нажимает кнопку → вызывается `commands.<tool>Start(params)`,
   возвращается `job_id`;
3. **события могут прийти раньше `job_id`** (мгновенный сбой завершает задание
   до ответа IPC). Поэтому каждая вкладка копит ранние события в массив
   `pending` и после получения `job_id` «догоняет» их (`applyEvent`);
4. по событию `progress` растёт полоса, по `status` меняется подпись;
5. по `ok` панель предлагает сохранить результат (диалог в `Svelte`
   через `@tauri-apps/plugin-dialog`);
6. по `canceled`/`failed` состояние сбрасывается, `failed` показывает текст
   ошибки.

Кнопка «Отмена» вызывает `commands.cancelJob(job_id)`.

Три способа сохранить результат:

- **Скачивание** — `save_file(path, destination)` → `commands.saveDownload`;
- **Конвертация, стемы** — `save_dir(dir, destination)` → `commands.saveConvert`
  и `commands.saveStems`;
- если пользователь закрыл диалог, путь/папка остаётся во временном каталоге,
  панель показывает кнопку «Сохранить…», чтобы открыть диалог снова.

### 4.5 Вкладка «Скачивание» (`DownloadPane.svelte`)

- предпросмотр запускается через 500 мс после последнего ввода (debounce),
  защищён счётчиком `previewToken` от гонки устаревших ответов;
- список качества зависит от формата: разрешения (из предпросмотра или
  запасные 1080/720/480/360), битрейты mp3 (320…32), разрядности wav (16/24/32);
- имя файла для диалога берётся из названия ролика, запрещённые символы
  заменяются.

### 4.6 Вкладка «Конвертация» (`ConvertPane.svelte`)

Матрицы качества: mp3 320…32; ogg 450…48; wav 32/24/16; flac — пары
`разрядность:сжатие` (24/16 × уровень 0…12). Списки те же, что проверяет
Rust (`tools/convert/mod.rs`), поэтому рассогласование значений приведёт к
ошибке на стороне Rust.

### 4.7 Вкладка «Анализ» (`AnalysisPane.svelte`)

Результаты приходят по одному файлу событием `data` и сразу рисуются
таблицей. Поля строки: `file`, `name`, `bpm`, `bpmAlt`, `key`, `error`
(см. 8.3).

### 4.8 Вкладка «Теги» (`TagsPane.svelte`)

- при добавлении файлов сразу запускается операция чтения (`tags-read`);
- форма содержит 7 полей (название, исполнитель, альбом, альбом-исполнитель,
  номер трека, год, жанр);
- заполнение формы: одно значение применяется, общие для всех файлов значения
  подставляются, расходящиеся остаются пустыми (логику считает движок,
  см. 8.4);
- запись (`tags-write`) применяет одни поля ко всем файлам очереди.

### 4.9 Вкладка «Стемы» (`StemsPane.svelte`)

- радиокнопка модели: 4 стема (`htdemucs`) или 6 (`htdemucs_6s`); при смене
  модели выделение сбрасывается на весь набор;
- чекбоксы выбирают, какие стемы сохранить;
- «Сохранить стемы» переносит плоскую папку стемов в выбранный каталог.

### 4.10 Вкладка «О программе» (`AboutPane.svelte`)

Показывает версию, пути журнала и настроек, состояние сайдкаров
(`sidecars_status`), версии `yt-dlp` (`ytdlp_status`) и кнопку обновления
`yt-dlp`. Ссылки открываются через `commands.openUrl` (разрешены только
`http`/`https`).

### 4.11 `UpdateChecker.svelte`

Кнопка ручной проверки и установки. Слушает `job://event` для задания
`update`; после успеха Rust завершает приложение, а bat-скрипт подменяет exe
и запускает новую версию.

---

## 5. IPC-контракт

### 5.1 Команды `invoke`

Все имена ниже — ровно то, что передаётся в `invoke` и регистрируется в
`lib.rs::run()` через `generate_handler!`. Каждая команда возвращает
`Result<T, String>`; строка ошибки — готовый русский текст для UI.

| Команда | Аргументы | Возврат | Назначение |
|---|---|---|---|
| `app_info` | — | `AppInfo` | версия, пути, ОС |
| `get_tools` | — | `ToolDescriptor[]` | включённые вкладки по порядку |
| `get_settings` | — | `Settings` | текущие настройки |
| `update_settings` | `patch` | `Settings` | частичное обновление |
| `start_demo_job` | `steps?` | `u64` | учебное задание из архитектуры |
| `cancel_job` | `jobId` | `bool` | отменить задание |
| `list_jobs` | — | `JobSnapshot[]` | снимок всех заданий |
| `download_preview` | `url` | `PreviewInfo` | заголовок/миниатюра/разрешения |
| `download_start` | `params` | `u64` | запустить скачивание |
| `convert_start` | `params` | `u64` | запустить конвертацию |
| `analysis_start` | `params` | `u64` | запустить анализ |
| `tags_read` | `params` | `u64` | чтение тегов |
| `tags_write` | `params` | `u64` | запись тегов |
| `stems_start` | `params` | `u64` | разделение на стемы |
| `save_download` | `path`, `destination` | `String` | перенести файл |
| `save_convert` | `dir`, `destination` | `String` | перенести папку |
| `save_stems` | `dir`, `destination` | `String` | перенести папку стемов |
| `check_updates` | — | `UpdateInfo?` | проверить обновления |
| `start_update` | `info` | `u64` | скачать и установить |
| `sidecars_status` | — | `SidecarStatus[]` | где найдены yt-dlp/ffmpeg |
| `ytdlp_status` | — | `YtDlpStatus` | версии yt-dlp |
| `ytdlp_update` | — | `u64` | обновить yt-dlp |
| `hide_to_tray` | — | `()` | скрыть окно |
| `show_main_window` | — | `()` | показать окно |
| `open_log_file` | — | `()` | открыть журнал в Проводнике |
| `open_url` | `url` | `()` | открыть ссылку в браузере |

### 5.2 Событие `job://event`

Единственное событие для всех заданий. Полезная нагрузка —
`JobEventEnvelope`: `{ job_id, kind, state, … }`; поле `state`
разворачивается вариантами:

| `state` | Дополнительные поля | Смысл |
|---|---|---|
| `progress` | `percent: 0..100`, `file?` | ход выполнения |
| `status` | `message` | текст текущего шага |
| `data` | `data: unknown` | промежуточный результат (анализ, теги) |
| `ok` | `message`, `path?` | успешное завершение |
| `canceled` | — | задание отменено |
| `failed` | `message` | ошибка |

Фронтенд обязан фильтровать события по `job_id` и `kind`: через один канал
идут все задания.

Другие события: `update://available` (найдено обновление при старте).

### 5.3 Формы параметров

Имена полей в JSON — snake_case (Rust-структуры без `rename_all`, кроме
вариантов enum). Примеры:

```json
// download_start
{ "url": "https://…", "format": "mp4|mp3|wav", "quality": "720p|320kbps|24bit" }

// convert_start
{ "files": ["C:\\…\\a.flac"], "format": "mp3|wav|flac|ogg", "quality": "320|24|24:8" }

// analysis_start
{ "files": ["C:\\…\\a.mp3"] }

// tags_read / tags_write
{ "files": ["…"], "fields": { "title": "", "artist": " ", "track": "", … } }

// stems_start
{ "files": ["…"], "stems": ["vocals", "drums"], "six_stems": false }
```

`quality` у скачивания нормализуется Rust-ом в `"1080p"`/`"320kbps"`/`"16bit"`,
у конвертации передаётся сырым (`"320"`, `"24:8"`) — так его ждёт движок.

---

## 6. Ядро Rust

### 6.1 Точка входа и сборка (`main.rs`, `lib.rs`)

`main.rs` — минимальный: в релизе помечает процесс как оконный (без консоли),
вызывает `music_tools_lib::run()`.

`lib.rs::run()` выполняет по порядку:

1. инициализирует логгер (`logging::init()`), логирует путь к журналу;
2. строит `tauri::Builder`: плагин диалогов, `setup`, `invoke_handler`,
   `build`/`run` с обработчиком `RunEvent::ExitRequested`;
3. в `setup`:
   - `resolve_resources_dir` — определяет каталог ресурсов;
   - создаёт `JobRegistry`, кладёт всё в `AppState` и регистрирует как
     managed state;
   - ставит трей (`tray::install`) и обработчик закрытия окна;
   - пишет в журнал, какие сайдкары и скрипт движка найдены;
   - фоново запускает Python-движок (`engine::start`), ошибка не блокирует UI;
   - фоново (если включена проверка при старте) дёргает
     `update::fetch_latest_manifest` и, если версия новее, эмитит
     `update://available`;
4. при выходе останавливает движок (`engine::shutdown()` в блокирующем контексте).

`resolve_resources_dir`: в отладочной сборке — `src-tauri/resources`; в
релизе — первый из `<каталог установки>`/`<каталог exe>\resources`, который
существует. `resource_dir()` из Tauri намеренно не используется: при запуске
exe не из установки он возвращает каталог самого exe, а сайдкары всегда лежат
в подкаталоге `resources`.

### 6.2 Состояние (`state.rs`)

`AppState` хранится в Tauri как managed state и содержит:

- `tools: ToolRegistry` — реестр вкладок;
- `jobs: Arc<JobRegistry>` — реестр заданий;
- `settings: Mutex<Settings>` — настройки в памяти;
- `resources_dir: PathBuf`, `log_path: PathBuf`, `version: String`;
- `shutdown: Arc<AtomicBool>`.

### 6.3 Настройки (`settings.rs`)

Файл: `%APPDATA%\MusicTools\settings.json` (совместим с PyQt-версией).

Поля: `channel` (`stable`/`beta`), `check_on_startup`, `close_to_tray`.

Загрузка никогда не падает: нет файла — создаются умолчания, порченый JSON —
умолчания, неизвестный канал — `stable`, не-булевы флаги — `true`.
Сохранение атомарное: временный файл рядом + `rename`.

### 6.4 Логирование (`logging.rs`)

- В релизе журнал — `%APPDATA%\MusicTools\music_tools.log`; в отладке — рядом
  с exe (удобно читать из `target/debug`).
- Ротация при превышении 2 МБ, до трёх архивов.
- Уровень из `MUSIC_TOOLS_LOG_LEVEL` (по умолчанию `debug` в отладке,
  `info` в релизе).
- Логгер — глобальный `FileLogger` в `OnceLock`, пишет с местным временем.

### 6.5 Трей (`tray.rs`)

- Иконка `main-tray` из `tauri.conf.json`; меню: «Открыть», «Запускать при
  старте» (галка), «Выход».
- Левый клик переключает видимость окна; закрытие окна прячет его в трей,
  если `close_to_tray`.
- Автозапуск — значение `Music Tools` в `HKCU\Software\Microsoft\Windows\
  CurrentVersion\Run`; имя значения обязано совпадать с установщиком, иначе
  появятся два конкурирующих автозапуска.
- Все операции трея — только под `#[cfg(windows)]`, есть не-Windows заглушки.

### 6.6 Задания (`jobs.rs`) — сердце оболочки

Прямой перенос `core/tools/base.py::ToolWorker`.

Модель:

- `JobRegistry` держит счётчик `next_id`, карту заданий (`HashMap<u64,
  JobEntry>`) и один `broadcast`-канал событий;
- `spawn(kind, body)` присваивает номер, регистрирует задание со статусом
  `Running`, запускает `body` в tokio-runtime и **сразу** возвращает `id`;
- по завершении статус обновляется до `Finished`/`Canceled`/`Failed` и
  отправляется терминальное событие;
- фоновая задача реестра пересылает все события в Tauri-событие
  `job://event` (при потере событий пишет предупреждение `Lagged`);
- `cancel(id)` взводит токен задания и просит движок остановиться
  (`engine::request_cancel()`), потому что Python должен получить сигнал и
  убрать временные файлы.

`JobContext` — то, что получает тело задания:

| Метод | Что делает |
|---|---|
| `progress(percent)` | событие `progress` (обрезает > 100) |
| `progress_file(percent, file)` | `progress` с именем файла |
| `status(message)` | событие `status` |
| `data(value)` | событие `data` (промежуточный результат) |
| `check_cancel()` | `Err(Cancelled)`, если задание отменено |
| `sleep(ms)` | задержка, прерываемая отменой |
| `guarded(work)` | превращает результат работы в `JobOutcome` |

Тело задания обязано периодически звать `check_cancel()` — это контракт
отмены. `JobContext::for_test` даёт контекст без реестра для тестов; в
`engine.rs` есть `#[ignore]`-тесты, запускающие живой Python.

### 6.7 Реестр инструментов (`tools_registry.rs`)

`ToolDescriptor` = `{ id, title, order, enabled, icon, kind, description }`.
`ToolKind` — перечисление (`download`, `convert`, `analysis`, `tags`,
`stems`, `about`), сериализуется в kebab-case.

`builtin_tools()` — **единственное место**, где перечислены вкладки: id,
заголовок, порядок, вид, описание. `get_tools` отдаёт только `enabled` и уже
отсортированные по `(order, title)`.

Порядок и id штатных вкладок:

| order | id | kind | title |
|---|---|---|---|
| 10 | download | download | Скачивание |
| 20 | convert | convert | Конвертация |
| 30 | analysis | analysis | Анализ |
| 40 | tags | tags | Теги |
| 50 | stems | stems | Стемы |
| 90 | about | about | О программе |

### 6.8 Команды (`commands.rs`)

Все команды — тонкие: проверяют ввод и регистрируют задание. Исключения
(работают синхронно): `app_info`, `get_tools`, `get_settings`,
`update_settings`, `list_jobs`, `download_preview` (ждёт до 60 секунд),
`save_download`/`save_convert`/`save_stems`, `check_updates`,
`sidecars_status`, `ytdlp_status`, окно и трей.

Заметные детали:

- `update_settings` слияет `patch` поверх текущих значений, неизвестные ключи
  отбрасываются, некорректный канал откатывается к `stable`;
- `download_preview` вызывается только после паузы ввода (до 60 сек);
- `open_url` разрешает только `http`/`https` и на Windows запускает
  `cmd /c start "" <url>` (пустой первый аргумент защищает `&` в URL);
- `start_update` после успеха завершает приложение через 1.5 с, чтобы bat-скрипт
  успел заменить exe.

### 6.9 Перенос готовых файлов (`tools/save.rs`)

Правило безопасности: **переносить можно только из `%TEMP%`**. Путь из
интерфейса иначе мог бы указывать куда угодно. Проверка — `in_temp_dir`
(канонизирует оба пути и сравнивает префикс).

- `job_dir(prefix)` создаёт пустой временный каталог задания;
- `save_file(source, destination)` переносит один файл; существующий файл
  назначения заменяется (диалог уже спросил про замену); если источник и
  назначение совпадают, файл не удаляется;
- `save_dir(source, destination)` переносит все файлы каталога без
  перезаписи (при совпадении имени добавляется `(N)`), затем удаляет пустой
  исходный каталог;
- `cleanup_dir` — удаляет пустой каталог задания.

### 6.10 Запуск сторонних программ (`tools/sidecar/mod.rs`)

Крупнейший Rust-модуль (~1400 строк). Его части:

**Поиск программ** (`SidecarName`: `YtDlp`, `Ffmpeg`). Порядок:
`%LOCALAPPDATA%\MusicTools\bin` → каталог ресурсов → каталог exe → `PATH` →
(только debug) `python -m yt_dlp` / `ffmpeg.exe` из корня репозитория.
Реализация — `resolve_with<E: SidecarEnv>`; `SidecarEnv` — трейт, подменяемый
в тестах (там проверяется порядок на «поддельной» ФС). `source_rank` выбирает
более свежий источник для вывода в UI. Отсутствие программы даёт понятную
ошибку с подсказкой.

**Поиск Python** (`python_executable`): `MUSIC_TOOLS_PYTHON` (переменная
переопределения) → встроенный `resources/python/python.exe` → `python`/`python3`
из `PATH` (каталог-заглушка `Microsoft\WindowsApps` пропускается) → `py`.
В `resolve_python` каталогом ресурсов считается тот, где лежат **и**
`utils/sidecar.py`, **и** `python/python.exe` — иначе Rust и Python окажутся
разных версий.

**Запуск процессов**. `CommandSpec` собирает `tokio::process::Command`:
stdin не наследуется, stdout/stderr — pipe, `kill_on_drop`, `PYTHONUTF8=1`,
на Windows `CREATE_NO_WINDOW`. `Running` читает строки фоновыми задачами
через `pump`; `StderrTail` хранит последние 50 строк для текста ошибки;
`kill_tree` на Windows снимает всё дерево `taskkill /T /F /PID`, затем
добивает `kill`.

**Декодирование вывода**. `decode_output` понимает UTF-8, а при ошибке —
Windows-1251 (замороженный `yt-dlp.exe` печатает русские названия в
системной кодировке, даже при `PYTHONUTF8=1`). `take_lines` ограничивает
незавершённую строку 64 КБ (ffmpeg пишет прогресс через `\r`).

**Аргументы ffmpeg** — перенос `core/ffmpeg_utils.py::build_conversion_args`
в Rust. `build_conversion_args(ffmpeg, input, output, format, quality)` даёт
точные argv для mp3/wav/flac/ogg (тесты сверяют их с Python-матрицей);
`with_progress_flags` вставляет `-nostdin -hide_banner -progress pipe:1
-nostats` сразу после имени программы; `parse_progress_line` и
`parse_duration` разбирают прогресс и длительность.

> **Дублирование:** ffmpeg-аргументы существуют и в Rust, и в Python. Rust
> копия используется для UI-расчётов и тестов, фактическую конвертацию делает
> `core/ffmpeg_utils.py` через движок. При рефакторинге это главный кандидат
> на объединение (см. 13).

### 6.11 Python-движок (`tools/engine.rs`)

Модуль запускает `utils/sidecar.py` встроенным Python и держит с ним
построчный JSON-протокол.

- **Путь к скрипту** (`script_path`): каталог ресурсов (`utils/sidecar.py`),
  затем `resources/utils/sidecar.py`; в релизе из репозитория не берётся.
- **Один процесс на сеанс** (`ENGINE` в `OnceLock`). `start()` проверяет и
  запускает под одной блокировкой (иначе два задания создали бы два процесса),
  подключает `PYTHONUTF8`/`PYTHONIOENCODING`/`PYTHONDONTWRITEBYTECODE`,
  убирает `PYTHONHOME`/`PYTHONPATH` при встроенном Python; для системного
  Python запускает `engine_bootstrap.py`.
- **Ввод** отделён в статический `STDIN` (отмена не должна ждать блокировку
  общего состояния).
- **Чтение stdout** — `read_events`: каждая строка парсится в `Event`
  (`id, event, percent?, message?, path?, size?, preview?, result?, data?`);
  неразобранные строки идут в журнал.
- **Выполнение задания** (`run_task`): отправляет запрос, читает события,
  фильтрует по `job_id`, переводит их в `status`/`progress`/`data` контекста
  задания; `ok`/`error`/`canceled` завершают цикл (`Outcome`). Прогресс
  сглаживается `apply_progress` (не чаще раз в 5 событий и только вверх).
- **Предпросмотр** (`preview`) — `request_with_timeout` с отдельным `id = 0`
  и пределом 60 с.
- **Отмена** (`request_cancel`) — отправляет `{"id":0,"op":"cancel"}` без
  захвата общей блокировки.
- **Остановка** (`shutdown`) — закрывает stdin и добивает процесс.
- **Диагностика** (`version_info`) — `ping`-запрос, вернёт строку
  «Python X, yt-dlp Y».

### 6.12 Наследие PyQt (`ui/`, `core/*`)

`ui/` (вкладки PyQt, `main_window.py`, `tray_application.py`, `file_drop_list.py`)
и большинство `core/`-модулей в Tauri-сборке **не используются**. Они остаются
в репозитории как источник поведения: Rust-версия писалась «по мотивам» этих
файлов, а `core/ffmpeg_utils.py` продолжает жить как единственный реально
используемый. `core/file_ops.py` (`CopyWorker`) — отдельная утилита
копирования, в Tauri-потоке не подключена; не путать её с `tools/save.rs`.

---

## 7. Python-движок

### 7.1 Роль и запуск

`utils/sidecar.py` — единственный скрипт, который исполняет встроенный Python.
Rust запускает его один раз и шлёт задания строками JSON. Внутри поднимается
один процесс; все задания выполняются в отдельных потоках.

### 7.2 Протокол

Запрос — одна строка stdin:

```json
{"id": 3, "op": "convert", "files": ["…"], "format": "mp3", "quality": "320",
 "destination": "C:\\Temp\\music_tools_convert"}
{"id": 2, "op": "preview", "url": "https://…"}
{"id": 7, "op": "cancel"}
{"id": 9, "op": "ping"}
```

Ответ — по строке на событие:

```json
{"id": 3, "event": "progress", "percent": 42}
{"id": 3, "event": "status", "message": "…"}
{"id": 3, "event": "data", "data": {…}}
{"id": 3, "event": "ok", "path": "…", "size": 123, "message": "…"}
{"id": 3, "event": "error", "message": "…"}
{"id": 3, "event": "canceled"}
```

Операции (`run_request`): `download`, `preview`, `convert`, `analysis`,
`tags-read`, `tags-write`, `tags-shared`, `stems`, `ping`. Неизвестная
операция — `error`.

### 7.3 Подмена stdout

Библиотеки (особенно yt-dlp) любят печатать в stdout. Поэтому в `main()`
`sys.stdout` заменяется на `sys.stderr`, а протокол пишется прямо в исходный
файловый дескриптор через `os.write` под замком (`emit`). Один `os.write` на
событие обязателен: буферизованная запись на Windows может задвоить перевод
строки, и Rust получит пустую строку посреди протокола.

### 7.4 Потоки и отмена

- `_read_requests` читает stdin в отдельном (но присоединённом) потоке; каждый
  запрос, кроме `cancel` и `ping`, запускается в своём daemon-потоке — так
  отмена может прийти, пока идёт длинное скачивание.
- `_CANCEL_EVENTS` — карта `job_id → threading.Event`. `cancel` взводит **все**
  события (заданий одновременно не больше одного).
- Отмена — кооперативная: цикл проверяет `cancel_event.is_set()` между
  шагами; при отмене поднимается `CancelException`, движок отвечает
  `canceled` и убирает временные каталоги.
- `_preload_modules` грузит `numpy` и `mutagen` до старта рабочих потоков:
  импорт, начатый в рабочем потоке, на Windows может повесить процесс.
- `_run_guarded` не даёт потоку умереть молча: любое исключение превращается
  в событие `error`, Rust не остаётся ждать вечно.

### 7.5 Временные файлы

- Скачивание и конвертация: результат приходит в `destination` (Rust заранее
  создал пустой каталог задания). Промежуточные файлы — в `tempfile.mkdtemp`
  с префиксами `video_download_`, `audio_convert_`, `music_tools_analysis_`,
  `music_tools_stems_`.
- `_cleanup` повторяет удаление до трёх раз: на Windows файл после отмены
  ещё мгновение занят.
- Стемы: результат сразу пишется в `music_tools_stems_<…>` внутри `%TEMP%`,
  откуда его переносит Rust — только оттуда.

### 7.6 Константы (`utils/constants.py`)

`APP_NAME = "Music Tools"` (отображаемое имя и имя автозапуска), `VERSION`
(наследие), `GITHUB_REPO`, `BASE_DIR`, `FFMPEG_PATH` (вычисляется, при
отсутствии — строка `ffmpeg`), `ALLOWED_EXTENSIONS` (13 расширений),
`CancelException`.

`utils/logger.py` — отдельный логгер Python-ветки (файл `fauna_tools.log`);
в Tauri-потоке фактическая диагностика идёт в stderr и попадает в журнал
приложения.

---

## 8. Инструменты по одному

### 8.1 Скачивание

**Rust** (`tools/download/mod.rs`), совместно с `tools/save.rs`:

- валидирует URL (схема http/https, без пробелов, длина ≥ 12 — в
  `validate_url`); нормализует качество под формат (`normalize_quality`);
- создаёт каталог задания `job_dir("download")` и цель
  `result.<format>`, это `destination` для движка;
- при неуспехе чистит каталог задания, при успехе шлёт `progress(100)` и
  возвращает путь и размер;
- есть чистые функции: `sanitize_file_stem`, `resolve_save_target`,
  `default_file_name`, `heights_for_ui` (тесты сверяют списки с Python).

**Python** (`utils/sidecar.py`):

- `normalize_download` разбирает формат и качество: mp4 → высота и селектор
  без HLS; mp3 → битрейт из списка; wav → разрядность;
- `AUDIO_SELECTOR` намеренно исключает `m3u8_native` (на VK поток m3u8
  отдаётся медленнее обычного HTTP);
- `extract_with_retry` обходит проверку YouTube «я не робот» другими клиентами
  (`tv_embedded`, `android`), при упорной ошибке даёт понятное сообщение;
- `ytdlp_options`: `noplaylist`, `ffmpeg_location`, `progress_hooks`,
  `concurrent_fragment_downloads = 8`;
- прогресс-хук: скачивание 0…89, «finished» — 90, извлечение ffmpeg 90…99,
  финал — 100;
- `pick_result_file` берёт самый большой файл, игнорируя `.part/.ytdl/…`;
- `move_to_destination` не затирает существующий (`name (1).ext`).

### 8.2 Конвертация

**Rust** (`tools/convert/mod.rs`): проверка расширений (13 вариантов) и
качества (`normalize_quality`), каталог `job_dir("convert")` как
`destination`, чистые `output_name` и `validated_files`.

**Python**: `convert` проходит по очереди, общий прогресс по числу файлов,
каждый файл через `core/ffmpeg_utils.py::convert_audio_file`; ошибки
собираются по файлам и в конце поднимаются одной ошибкой; при наличии
`destination` файлы переносятся, временный каталог чистится.

**Аргументы ffmpeg** (перенос из `core/ffmpeg_utils.py`): mp3 `libmp3lame
-b:a <q>k`; wav `pcm_s16le/s24le/s32le`; flac `-sample_fmt s16/s32
(-bits_per_raw_sample 24) -compression_level <lvl>`; ogg `libvorbis -b:a
<q>k`; всегда `-vn -y`.

### 8.3 Анализ (BPM и тональность)

**Rust** (`tools/analysis/mod.rs`):

- `EXTRACTOR_XZ` — встроенная xz-сборка Essentia (`include_bytes!`),
  `EXTRACTOR_SIZE` и `EXTRACTOR_BUILD` — проверки целостности;
- `KEYFINDER` — встроенный `keyfinder.exe` (`include_bytes!`, GPL-3.0);
- `extractor_path` распаковывает Essentia в `%LOCALAPPDATA%\MusicTools\bin`
  (только при другом размере или версии), `bin_file` — остальные встроенные
  exe;
- формирует запрос с абсолютными путями `extractor` и `keyfinder`.

**Python**:

1. `_decode_audio` — ffmpeg декодирует первые 10 минут (`MAX_ANALYSIS_SECONDS`)
   в моно WAV 44.1 кГц, потому что Essentia читает WAV надёжнее;
2. `_run_tool([extractor, wav, report, profile])` — music extractor с
   `essentia_profile.yaml` (профиль считает только темп и тональность, а не
   сотни признаков — иначе надолго);
3. `_essentia_values` берёт `bpm` и среднее первого пика гистограммы;
4. `_onset_envelope` строит огибающую атак (окно 1024, шаг 256, рост спектра);
5. `_refine_bpm` уточняет темп на сетке 1/8 доли в пределах ±2% от
   кандидата Essentia — Essentia строит гистограмму по целым BPM и «попадает
   мимо»;
6. `_round_bpm` округляет до трёх знаков и **отбрасывает нули на конце**;
7. `_alternative_bpm` даёт второй кандидат (половинный при ≥140, двойной для
   медленных, только в диапазоне 70–200);
8. `_keyfinder_key` разбирает WAV байт-срезом, а не по сэмплу
   (память), пишет float32-моно, запускает `keyfinder`, нормализует имя
   тональности (`SHARP_TO_FLAT`: `C#`→`Db`).

Результат на файл (событие `data`):

```json
{"file": "C:\\…", "name": "song.mp3", "bpm": 147.0, "bpmAlt": 73.5,
 "key": "Gb major", "error": null}
```

Если хоть один файл удался — задание успешно; иначе ошибка содержит причины
по файлам.

`numpy` нужен только для уточнения темпа. Без него BPM остаётся целым
кандидатом Essentia (оговорено в коде `_onset_envelope`).

### 8.4 Теги

**Rust** (`tools/tags/mod.rs`): 6 расширений (mp3/wav/flac/aac/ogg/m4a),
`TagFields` (все поля строки — форма не может прислать отдельный маркер
удаления), `TagRow` для ответа. Чтение (`read_job`) шлёт операцию
`tags-shared`, запись (`write_job`) — `tags-write`.

**Python** (`utils/sidecar.py` + `utils/tags.py`):

- `_shared_tags` читает файлы и оставляет только значения, **общие для всех**;
  пустое поле общим значением не считается;
- `tags_read` возвращает строку на файл (событие `data`);
- `tags_write` применяет одни поля к очереди, ошибки собираются по файлам;
- `tags.normalize` определяет семантику формы: поле отсутствует/пустая строка
  — «не трогать»; строка из пробелов — «удалить тег»; номер трека —
  1…9999.

`utils/tags.py`: формат определяется по файлу (mp3 — ID3, flac/ogg — Vorbis,
m4a — MP4). WAV-теги не пишутся (понятная ошибка), raw ADTS `.aac` — только
чтение. Пустое поле читается как `""`, номер — как `None`.

### 8.5 Стемы

**Rust** (`tools/stems/mod.rs`):

- `STEMS_4` = vocals/drums/bass/other, `STEMS_6` += guitar/piano;
- `validated_files` (6 аудио-расширений), `validated_stems` (проверка против
  выбранной модели, дедупликация, сортировка в порядке модели);
- параметр `six_stems` уходит в движок; результат — каталог в `%TEMP%`
  (в `execute` возвращается путь задания), Rust затем переносит его
  `save_dir`.

**Python** (`utils/stems.py`):

- `MODEL_4 = htdemucs`, `MODEL_6 = htdemucs_6s`; веса — `CHECKPOINTS`
  (`955717e8-8726e21a.th`, `5c90dfd2-34c22ccb.th`) внутри `TORCH_HOME`;
- `torch_home`/`has_model` ищут веса сначала в ресурсах, затем в
  `%LOCALAPPDATA%\MusicTools\torch`; отсутствие — понятная ошибка;
- `_decode` (ffmpeg в стерео WAV 44.1 кГц) → Demucs отдельным процессом
  (`python -m demucs --device cpu --name <model> --out <out> <wav>`);
- **вывод Demucs идёт в файл, а не в pipe** (отдельный читающий поток во
  встроенном Python на Windows способен зависнуть) — `_Progress` разбирает и
  проценты, и последние строки; завершение — 95%, финал ставит задание;
- `copy_selected`: файлы `<безопасное имя исходника>_<Stem>.wav`
  (`STEM_LABELS`: other → `Instruments`); `unique_path` не перезаписывает;
- `_kill` — `taskkill /T /F` для дерева Demucs.

Файлы в папке результата плоские: `Judas_Vocals.wav`, `Judas_Instruments.wav`.

---

## 9. Автообновление и подпись

### 9.1 Манифест `latest.json`

Ассет релиза на GitHub. Структура:

```json
{
  "version": "2.6.1",
  "channel": "stable",
  "notes": "…",
  "platforms": {
    "windows-x86_64": {
      "url": "https://…/Music.Tools_2.6.1_x64-setup.exe",
      "sha256": "…",
      "size": 123,
      "payload": "installer"
    }
  },
  "signature": { "algorithm": "ed25519", "key_id": "…", "value": "base64" }
}
```

- `payload: "installer"` означает, что обновляться надо установщиком (он
  меняет и `resources`: движок, torch, веса). Без этого поля обновляется
  только exe.
- `version` — без ведущей `v`; канал манифеста обязан совпадать с каналом
  клиента.

### 9.2 Проверка (порядок доверия)

`update/mod.rs::fetch_latest_manifest`:

1. GitHub API `releases/latest` → найти ассет `latest.json`;
2. скачать манифест;
3. **сначала подпись**, только потом `url`/`sha256`/`size`:
   канонические байты = манифест без `signature`, сериализация с
   отсортированными ключами и без пробелов (`canonical_manifest_bytes`),
   проверка `ed25519_dalek::VerifyingKey::verify_strict` закреплённым
   `PUBLIC_KEY`;
4. канал `stable` при отсутствии подписи отклоняет обновление
   (fail-closed; `ALLOW_UNSIGNED = false`);
5. проверка канала, версии, `url` (только https), `sha256` (64 hex),
   `size`;
6. сравнение версии — свой парсер `parse_version`/`is_newer`
   (числа через точку + предрелиз `a`/`b`/`rc`, `None > Some`, финал > бета).

### 9.3 Загрузка и установка

`download_update` стримит файл, считает SHA-256 на лету, при несовпадении
удаляет файл.

`perform_update` (только в собранной версии):

- создаёт `music_tools_update_<pid>_<n>`. Внутри — новый файл (`setup.exe` для
  установщика либо exe-копия), затем bat-скрипт `apply_update.bat` и запуск
  `cmd /C <bat>` без окна;
- **два скрипта**:
  - `build_update_script` (payload = exe): ждёт, пока exe освободится (до 30
    попыток по 1 с), переносит старый в `.old`, ставит новый, удаляет `.old`,
    запускает приложение, самоудаляется;
  - `build_installer_script` (payload = installer): так же проверяет
    блокировку, **возвращает exe на место**, запускает `setup.exe /S`
    (тихая установка), затем стартует приложение; при провале восстанавливает
    `.old`;
- Rust затем завершает приложение (`start_update` ждёт 1.5 с), чтобы скрипт
  смог подменить запущенный exe.

Почему installer-payload: с версии 2.5.2 ресурсы (движок, веса) обновляет
только установщик; замена одного exe их не трогает.

### 9.4 Ключи и скрипты

- `scripts/gen_keys.py` создаёт `keys/private.key` (raw 32-байтовый seed
  base64) и `keys/public.key` и печатает строку `PUBLIC_KEY`. Приватный ключ
  **никогда** не коммитится (в `.gitignore`), хранится в секретах CI.
- `scripts/make_manifest.py` собирает манифест, считает sha256 и размер,
  подписывает Ed25519; `--verify` проверяет готовый; `--payload exe|installer`;
  `--no-sign` только для локальной отладки (stable такой не примет).
- `PUBLIC_KEY` в Rust обязан совпадать с ключом, которым подписан релиз (в
  старом `core/updater.py` тот же ключ).

### 9.5 Самообновление yt-dlp (`tools/ytdlp_update/mod.rs`)

Отдельный механизм: yt-dlp быстро устаревает из-за смены разметки сайтов.

- `active_binary` берёт найденную копию (обычно
  `%LOCALAPPDATA%\MusicTools\bin\yt-dlp.exe`);
- `status` сравнивает установленную версию (`yt-dlp --version`) с последним
  релизом на GitHub;
- `update` скачивает `yt-dlp.exe` и `SHA2-256SUMS`, сверяет SHA-256, кладёт
  во временный файл и атомарно подменяет с бэкапом `.old`;
- запись в профиль пользователя не требует прав администратора.

---

## 10. Сборка и релиз

### 10.1 Подготовка ресурсов

```powershell
npm run sidecars          # yt-dlp.exe, ffmpeg.exe, core/, utils/, wheel
npm run engine            # встроенный Python с torch, Demucs и обрезкой
npm run sidecars:check    # проверка наличия
npm run engine:check
```

- `scripts/prepare_sidecars.py`: скачивает `yt-dlp.exe`, копирует `ffmpeg.exe`
  (из корня репозитория или `PATH`), переносит `core/` и `utils/` в
  `src-tauri/resources`, кладёт `yt_dlp-*.whl`, **и скачивает оба чекпоинта
  Demucs** в `resources/torch/hub/checkpoints`. `--check` только проверяет,
  `--force` перезаписывает.
- `scripts/prepare_engine_runtime.py`: берёт `python-build-standalone`,
  распаковывает `install_only`-архив, ставит `numpy`, `mutagen`, `yt-dlp`,
  `torch`, `torchaudio`, `demucs`; выбрасывает `.pdb`, Tcl/Tk, тесты.
  Затем удаляет `torch/lib/*.lib`, `torch/include`, `torch/share` и пакеты
  `sympy`, `networkx`, `mpmath`, `pip` — после этого рантайм занимает около
  510 МБ вместо 1,4 ГБ. Повторить обрезку: `--prune-only`.
- `scripts/ffmpeg/`: Docker-сборка минимального `ffmpeg.exe` — только
  нативные аудио-декодеры и контейнеры, LAME и libvorbis, без видео-библиотек.
  Результат — `build/ffmpeg/out/ffmpeg.exe`.
- `scripts/fetch_essentia.py`: скачивает сборку Essentia в `src-tauri/essentia`.

`src-tauri/resources/*` в git не хранится (см. `.gitignore`) — перед сборкой
его обязательно готовить скриптами.

### 10.2 Сборка

```powershell
npx tauri build
```

`beforeBuildCommand` = `npm run sidecars:check && npm run build`; сборка
откажется собирать установщик без ресурсов. Что нужно на машине: Node 20+,
Rust (edition 2021), MSVC + Windows SDK, Python 3.13 только для скриптов.
Для пересборки `ffmpeg.exe` дополнительно нужен Docker Desktop.

Плагины не подключены намеренно: `tauri-plugin-updater` и
`tauri-plugin-opener` закомментированы в `Cargo.toml`, потому что требуют
своих разрешений в `capabilities`. Подключать осознанно.

Цели бандла: `nsis` и `msi`; NSIS `installMode = currentUser` (без прав
администратора). `webviewInstallMode` — `downloadBootstrapper`.

### 10.3 Версия

Три места должны совпадать: `package.json`, `src-tauri/tauri.conf.json`,
`src-tauri/Cargo.toml` (версия в `CARGO_PKG_VERSION`). Есть тест
`tests/test_version_sync.py`, который это ловит.

### 10.4 Релиз

Порядок (детали — `docs/RELEASE.md`):

1. собрать установщик (`npx tauri build`);
2. получить portable exe (payload для автообновления) и установщики;
3. сгенерировать и подписать манифест:
   `python scripts/make_manifest.py --version X.Y.Z --file <setup.exe>
   --url <прямая ссылка> --key keys/private.key --channel stable
   --payload installer --out latest.json`;
4. опубликовать GitHub Release, загрузить как ассеты: portable exe,
   NSIS-установщик, MSI, `latest.json`;
5. проверить подпись:
   `python scripts/make_manifest.py --verify latest.json
   --public-key keys/public.key`.

GitHub заменяет пробелы в именах ассетов точками — учитывайте при указании
`url` в манифесте.

---

## 11. Тесты и проверка

### 11.1 Python

```powershell
$env:PYTHONPATH="src-tauri\resources\python\Lib\site-packages"; python -m pytest tests -q
```

Каталог `tests/`: `test_stems.py`, `test_tags.py`, `test_ffmpeg_utils.py`,
`test_sidecar_convert.py`, `test_sidecar_retry.py`, `test_file_ops.py`,
`test_settings.py`, `test_file_drop_list.py`, `test_tools_registry.py`,
`test_updater.py`, `test_updater_manifest.py`, `test_update_check.py`,
`test_version_sync.py`, `test_window_smoke.py`.

### 11.2 Rust

```powershell
cargo test --lib --manifest-path src-tauri\Cargo.toml
```

Тесты живут в `#[cfg(test)] mod tests` рядом с кодом: аргументы ffmpeg,
порядок разрешения сайдкаров, декодирование cp1251, парсеры версии и
прогресса, `save.rs`, проверка подписи реального манифеста
(`tests/fixtures/signed_manifest.json`), сценарии обновления. Есть
`#[ignore]`-тесты, требующие живого Python/сайтов
(`engine_quick_task`, `engine_preview_rejects_bad_url`,
`resolves_real_environment`) и отдельные `src-tauri/tests/analysis_manual.rs`,
`download_manual.rs`.

### 11.3 Фронтенд

```powershell
npx svelte-check --tsconfig ./tsconfig.json
npm run build      # svelte-check (порог error) + vite build
```

`svelte-check` — фактическая проверка соответствия фронтенд-типов IPC и
Rust-структур (в пределах того, что он умеет). Подробнее — `docs/QA.md`.

---

## 12. Известные ограничения и риски

**Технические:**

- **Дублирование ffmpeg-аргументов** в Rust (`tools/sidecar/mod.rs`) и Python
  (`core/ffmpeg_utils.py`). Тесты сверяют матрицы, но это две точки правки.
- **Общий Python-процесс** держит блокировку (`acquire`) на время задания;
  одновременно активно не больше одного задания. Если это перестанет быть
  верным, нужен пул процессов или очередь.
- **Прогресс Demucs парсится из лога-файла** (не из pipe) — обход зависания
  потока во встроенном Python. Изменение способа чтения требует осторожности.
- **`decode_output` с ручной cp1251** — костыль под замороженный yt-dlp; при
  смене способа запуска yt-dlp его можно упростить.
- **Анализ не учитывает интенсивность**: только огибающая атак; без `numpy`
  точность падает. Анализируются первые 10 минут.
- **Минимальный ffmpeg** (`scripts/ffmpeg`) содержит только нативные аудио-
  кодеки и контейнеры плюс LAME/libvorbis. Если понадобится новый формат или
  видео-кодек, его нужно добавить в конфигурацию и пересобрать; после замены
  прогонять матрицу форматов из `docs/QA.md`.
- **Обрезанный torch**: из рантайма удалены `torch/lib/*.lib`, заголовки и
  `sympy`/`networkx`/`mpmath`/`pip`. Demucs работает, но
  `torch.utils.cpp_extension` и сборка C++-расширений в этом рантайме
  недоступны.

**Внешние зависимости, которые могут «сломаться» сами:**

- `yt-dlp` и разметка сайтов (лечится кнопкой обновления yt-dlp);
- проверка YouTube «я не робот» (обходится сменой player_client);
- доступность релизов `python-build-standalone`, `yt-dlp`, сборки Essentia
  (нужны только при сборке).

**Безопасность:**

- Переносить файлы можно только из `%TEMP%` — не ослаблять `in_temp_dir`.
- `open_url` разрешает только http/https — не расширять.
- Проверка подписи обновления выполняется до доверия URL/хешу — не менять
  порядок. `ALLOW_UNSIGNED` остаётся `false`.
- Приватный ключ подписи хранится только в секретах CI.

**Не проверено вживую:** полное разделение 6 стемов на реальном аудио
тестировалось только загрузкой модели и юнит-тестами.

---

## 13. Как менять проект

### 13.1 Добавить инструмент (вкладку)

1. Rust: описать модуль в `src-tauri/src/tools/<имя>/mod.rs` с функцией
   `run_job(ctx, params)`, зарегистрировать команду в `commands.rs` и в
   `generate_handler!` (`lib.rs`).
2. Тип инструмента: новое значение `ToolKind` и запись в `builtin_tools()`
   (`tools_registry.rs`).
3. Python (если нужна обработка звука): новый `op` в `run_request`
   (`utils/sidecar.py`) и соответствующий раздел.
4. Фронтенд: компонент в `src/tools/`, запись в `src/lib/panes.ts`, типы и
   обёртку команды в `src/lib/ipc.ts`.
5. Тесты: чистые функции Rust + Python-тест операции.

Инвариант: команды и события **не меняются** — новый инструмент пользуется той
же схемой `job_id` + `job://event`.

### 13.2 Убрать наследие PyQt

Кандидаты на удаление после подтверждения паритета: `ui/`, `core/downloader.py`,
`core/converter.py`, `core/preview.py`, `core/updater.py`, `core/settings.py`,
`core/tools/*`. Перед удалением проверить, что на них нет ссылок: `utils/sidecar.py`
импортирует `core.ffmpeg_utils`, `utils.tags`, `utils.stems`, `utils.constants`
— только это реально нужно. `utils/logger.py` можно удалить, если никто не
импортирует. `core/file_ops.py` не подключён ни к одной команде.

### 13.3 Оптимизация

- **Размер установщика** — основной вес даёт встроенный Python (numpy,
  torch/Demucs) и ffmpeg. Если отказаться от `numpy`, точность BPM падает
  (см. `_onset_envelope`); если отказаться от Demucs-модели на диске —
  вкладка стемов сломается. Веса — обязательный минимум для функции.
- **Память**: движок держит numpy/torch лениво после первого использования;
  `run_task` удерживает блокировку. Тяжёлые модели грузятся в отдельном
  процессе Demucs, чтобы освобождать память между файлами.
- **Скорость**: `concurrent_fragment_downloads`, декодирование через ffmpeg
  (а не кодеками Python), уточнение BPM — маленькая сетка вокруг кандидата.

### 13.4 Рефакторинг

- ffmpeg-аргументы: привести к одному месту (Rust или Python) и удалить копию.
- `tools/sidecar/mod.rs` (1400 строк) натурально делится на
  `resolve` (поиск), `process` (запуск/чтение), `ffmpeg` (аргументы/парсинг).
- `protocol`: типы `Event`/`JobEvent` живут в `engine.rs` и `ipc.ts` — держать
  синхронными (`svelte-check` ловит не всё).

### 13.5 Инварианты, которые нельзя нарушать

- Один процесс Python-движка на сеанс; отмена — кооперативная, файлы чистатся.
- События только через `job://event`; фильтрация по `job_id`/`kind`.
- Перенос результатов только из `%TEMP%`.
- Подпись обновления проверяется первой; stable fail-closed.
- «Пустое поле — не трогать, пробел — удалить» для тегов.
- BPM: три знака, без нулей на конце, без колонки Camelot.
- Стемы: `<исходное имя>_<Stem>`; `other` → `Instruments`/«Инструменты».

---

### Дальнейшее чтение

- `docs/TAURI_ARCHITECTURE.md` — обоснование выбора Tauri/Svelte и исходный
  (частично устаревший) обзор IPC.
- `docs/BUILD.md` — подготовка окружения и сборка.
- `docs/RELEASE.md` — процедура выпуска.
- `docs/QA.md` — методика проверки.
- `README.md` — пользовательское описание и лицензия.
