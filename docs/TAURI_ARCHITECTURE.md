# Архитектура Music Tools 2.0 (Tauri 2)

Документ описывает перевод приложения с PyQt5 на Tauri 2. Исходная версия
заморожена на ветке `legacy/pyqt` (v1.1.0) и остаётся источником истины по
поведению до достижения паритета. Документ ведётся вместе с кодом: любое
изменение контракта IPC обязано появиться здесь в том же коммите.

Весь пользовательский текст — на русском, без эмодзи.

> Актуальное и полное описание всего кода (все слои, IPC, протокол движка,
> сборка) — в `docs/DEVELOPER_GUIDE.md`. Этот документ описывает только
> причины перехода на Tauri и раннюю архитектуру 2.0; часть деталей устарела.

---

## 1. Почему Tauri, а не Electron и не веб-сервер

Tauri собирает интерфейс в системный WebView2, а логику — в нативный Rust.
Итоговый установщик и потребление памяти заметно меньше, чем у Electron,
а Rust-часть напрямую работает с реестром Windows, файловой системой и
дочерними процессами. Node используется только на этапе сборки (Vite), в
готовом приложении нет ни Node, ни локального HTTP-сервера: страница
загружается из `frontendDist`, а вызовы идут через IPC `invoke`/`event`.

Небольшая цена — привязка к WebView2 на Windows. Для одной целевой
платформы это приемлемо: runtime WebView2 входит в Windows 10/11 и
доставляется бутстраппером (`webviewInstallMode` в `tauri.conf.json`).

---

## 2. Выбор фронтенда

Выбран Vite + TypeScript + Svelte 5 (руны). Причины:

* Svelte 5 компилирует компоненты в обычный JS без виртуального DOM —
  для списка файлов конвертера это дешевле React;
* руны (`$state`, `$props`, `$derived`) дают локальное реактивное
  состояние без библиотеки сторов, что хорошо ложится на принцип
  «одна вкладка — один компонент»;
* TypeScript-модель IPC держится рядом с Rust-структурами и проверяется
  `svelte-check`.

Отвергнутые варианты: чистый JS без сборщика — неудобно с `@tauri-apps/api`
и типами; React — лишний рантайм без выигрыша; отдельный сервер — нарушает
требование не держать Node-сервер в проде.

Конфигурация Svelte — `svelte.config.js` в формате ES-модуля, а не JSON:
в проекте включён `"type": "module"`, и загрузчик Node исполняет `.js` как
модуль. Плагин `@sveltejs/vite-plugin-svelte` подключается в
`vite.config.ts` и сам находит конфиг.

---

## 3. Структура репозитория

```
H:\Development\FaunaTools
├── index.html                 точка входа Vite
├── package.json               фронтенд (Vite, Svelte 5, TypeScript)
├── vite.config.ts
├── svelte.config.js
├── tsconfig.json
├── src/                       исходники интерфейса
│   ├── main.ts
│   ├── App.svelte             вкладки из реестра инструментов
│   ├── lib/ipc.ts             единственное место с именами команд и событий
│   ├── lib/panes.ts           вид инструмента -> Svelte-компонент
│   ├── components/DemoJob.svelte
│   ├── tools/DownloadPane.svelte
│   ├── tools/ConvertPane.svelte
│   ├── tools/AboutPane.svelte
│   └── styles/global.css
├── src-tauri/                 нативная часть
│   ├── Cargo.toml
│   ├── build.rs
│   ├── tauri.conf.json
│   ├── capabilities/default.json
│   ├── icons/                 иконки приложения и трея
│   ├── resources/             движок: python/, utils/sidecar.py, core/, ffmpeg.exe
│   └── src/
│       ├── main.rs            точка входа бинарника
│       ├── lib.rs             сборка tauri::Builder, setup, generate_handler!
│       ├── state.rs           AppState
│       ├── jobs.rs            реестр заданий, JobContext, CancelToken
│       ├── tools_registry.rs  ToolDescriptor / ToolRegistry
│       ├── commands.rs        IPC-команды
│       ├── settings.rs        %APPDATA%\MusicTools\settings.json
│       ├── logging.rs         music_tools.log рядом с exe
│       ├── tray.rs            трей, автозапуск, скрытие при закрытии
│       └── tools/
│           ├── mod.rs
│           ├── engine.rs      клиент Python-движка: запуск, события, отмена
│           ├── download/      задание «Скачивание»
│           ├── convert/       задание «Конвертация»
│           └── sidecar/       поиск yt-dlp/ffmpeg и интерпретатора, процессы
├── dist/                      результат сборки фронтенда (артефакт)
└── docs/TAURI_ARCHITECTURE.md этот документ
```

Python-часть (`main.py`, `core/`, `ui/`, `utils/`, `tests/`, скрипты и
конфигурация сборки) не изменяется ни на одном шаге миграции.

---

## 4. Модули `src-tauri/src`

`main.rs` — только вызов `music_tools_lib::run()` и атрибут
`windows_subsystem = "windows"` для релизной сборки без консоли.

`lib.rs` — инициализация журнала, `JobRegistry`, `AppState`, трея и
обработчика закрытия окна, регистрация команд в `generate_handler!`.
Здесь же `resolve_resources_dir`: в отладочной сборке — `src-tauri/resources`,
в релизе — каталог ресурсов установки.

`state.rs` — `AppState`, управляемый через `tauri::State`: реестр
инструментов, `Arc<JobRegistry>`, настройки под `Mutex`, каталог ресурсов,
путь журнала, версия и флаг завершения.

Журнал пишется в `%APPDATA%\MusicTools\music_tools.log` (ротация 2 МБ,
три копии), а не рядом с exe: каталог установки может быть защищён от
записи обычным пользователем. В отладочной сборке журнал остаётся рядом
с exe — в `target/debug`.

`jobs.rs` — единая модель заданий (раздел 5).

`tools_registry.rs` — реестр инструментов (раздел 6).

`commands.rs` — IPC-команды (раздел 7). Команды тонкие: валидируют
аргументы, обращаются к `AppState` и `JobRegistry`, возвращают результат.
Дольше нескольких миллисекунд они не работают.

`settings.rs` — чтение и атомарная запись `{ "channel", "check_on_startup",
"close_to_tray" }` в `%APPDATA%\MusicTools\settings.json`. Канал — только
`stable` или `beta`; при порче файла возвращаются умолчания; неизвестные
ключи отбрасываются. Формат совместим с PyQt-версией, поэтому переход
не сбрасывает настройки пользователя.

`logging.rs` — файловый логгер `music_tools.log` рядом с exe, ротация по
2 МБ, три архивных файла, уровень из `MUSIC_TOOLS_LOG_LEVEL`.

`tray.rs` — левый клик переключает окно, меню «Открыть», «Запускать при
старте», «Выход». Автозапуск — значение `Music Tools` в
`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`. Закрытие окна
по умолчанию прячет его в трей.

`tools/engine` — клиент Python-движка (`utils/sidecar.py`): запуск, отправка
запросов, чтение событий, отмена, `version_info`. `tools/download`,
`tools/convert` готовят параметры и вызывают `engine::run_task`;
`tools/sidecar` ищет `yt-dlp`/`ffmpeg` и интерпретатор Python. Исходный код
движка — `core/downloader.py`, `core/converter.py`, `core/ffmpeg_utils.py`.

---

## 5. Единая модель заданий

Все длительные действия — скачивание, конвертация, проверка обновления,
будущие метаданные и разбиение на стемы — подчиняются одному контракту.

Свойства, обязательные для любого задания:

* команда возвращает `job_id` немедленно, работа идёт в tokio-runtime;
* прогресс и статусы публикуются через `JobContext` и доходят до интерфейса
  одним событием `job://event`;
* отмена идемпотентна и проверяется между шагами (`check_cancel`);
* дочерние процессы получают kill-tree при отмене и при выходе приложения;
* терминальное событие приходит ровно один раз: `ok`, `canceled` или `failed`.

Скелет (фактический код `src-tauri/src/jobs.rs`):

```rust
pub struct CancelToken(Arc<AtomicBool>);        // cancel() идемпотентен

pub enum JobOutcome {                            // терминальный результат
    Ok { message: String },
    Canceled,
    Failed { message: String },
}

pub enum JobError {                              // зеркало CancelException
    Cancelled,
    Failed(String),
}

pub enum JobEvent {                              // состояние работы
    Progress { percent: u8, file: Option<String> },
    Status { message: String },
    Ok { message: String },
    Canceled,
    Failed { message: String },
}

pub struct JobContext {                          // передаётся в тело задания
    job_id: u64,
    kind: String,
    tx: broadcast::Sender<JobEventEnvelope>,
    cancel: CancelToken,
}

impl JobContext {
    pub fn progress(&self, percent: u8);
    pub fn progress_file(&self, percent: u8, file: impl Into<String>);
    pub fn status(&self, message: impl Into<String>);
    pub fn check_cancel(&self) -> JobResult<()>;
    pub async fn sleep(&self, ms: u64) -> JobResult<()>;
    pub fn guarded<T: Into<String>>(
        &self,
        work: impl FnOnce(&JobContext) -> JobResult<T>,
    ) -> JobOutcome;
}

impl JobRegistry {
    pub fn new(app: AppHandle) -> Self;
    pub fn spawn<F>(&self, kind: impl Into<String>, body: F) -> u64
    where
        F: FnOnce(JobContext)
            -> Pin<Box<dyn Future<Output = JobOutcome> + Send>>
            + Send + 'static;
    pub fn cancel(&self, id: u64) -> bool;
    pub fn snapshot(&self) -> Vec<JobSnapshot>;
}
```

Типичное задание — замыкание от контекста к `Box::pin(async move { ... })`.
Внутри: `check_cancel`, `status`, затем вызов функции из `tools::*`,
которая регулярно докладывает прогресс. Пример уже работает в команде
`start_demo_job`; на фазе 1 вместо цикла окажется
`yt_dlp::download(ctx, params)`.

События идут через `tokio::sync::broadcast`, и одна подписка в реестре
превращает их в `AppHandle::emit("job://event", ...)`. Такой канал развязывает
регистрацию задания (в команде) и отправку в WebView (в клиенте):
задание публикует события через контекст, а реестр ведёт их учёт и
рассылку.

Снимки состояния защищены `RwLock`; держать их дольше проверки и записи
статуса нельзя. Отдельный `JoinHandle` не хранится: исход задания
фиксируется в его теле, после чего задача завершается.

---

## 6. Реестр инструментов

`ToolDescriptor` — прямой перенос `core/tools/base.py`: идентификатор,
русский заголовок, порядок, включённость, иконка. Вместо фабрики виджета
(`factory: Callable[[], QWidget]`) клиент получает `kind` и находит
компонент в `src/lib/panes.ts`. Это позволяет генерировать вкладки, не
таща в Rust знание о Svelte.

```rust
pub struct ToolDescriptor {
    pub id: String,            // ^[a-z0-9-]+$
    pub title: String,         // русский заголовок вкладки
    pub order: i32,            // сортировка по (order, title)
    pub enabled: bool,
    pub icon: Option<String>,
    pub kind: ToolKind,        // download | convert | about
    pub description: String,   // подсказка вкладки
}
```

`ToolRegistry` повторяет `core/tools/registry.py`: `register` проверяет
слаг и уникальность, `all` отдаёт список по (order, title), `enabled`
фильтрует по `enabled`. Ошибки зеркалят проверки PyQt-версии: недопустимый
слаг, пустой заголовок, дубликат идентификатора.

Три штатных инструмента — `download` (10), `convert` (20), `about` (90).
Вкладки строит `App.svelte` по ответу `get_tools`; фронтенд не знает
их заранее. Добавление инструмента фазы 3 (`metadata`, `bpm`, `stems`) —
одна запись в `builtin_tools`, новый вариант `ToolKind`, новый компонент
в `panes.ts` и новые команды `start_*`/`preview_*`. Существующий код,
команды и события не меняются.

---

## 7. IPC-контракт

Соглашения:

* команды в snake_case; во фронтенде аргументы передаются в camelCase
  (`jobId` для `job_id`), Tauri сам приводит имена к Rust-полям;
* любая ошибка — `Err(String)` с русским текстом; успех — сериализуемая
  структура;
* длительные операции возвращают `u64` (`job_id`), а не прогресс;
* структуры сериализуются в snake_case — типы TS в `src/lib/ipc.ts`
  повторяют имена полей один к одному.

Команды:

| Команда | Аргументы | Результат | Назначение |
|---|---|---|---|
| `app_info` | — | `AppInfo` | версия, пути, ОС, признак отладочной сборки |
| `get_tools` | — | `ToolDescriptor[]` | вкладки из реестра |
| `get_settings` | — | `Settings` | текущие настройки |
| `update_settings` | `patch: object` | `Settings` | частичное обновление, атомарная запись |
| `start_demo_job` | `steps?: number` | `number` | пример задания с прогрессом и отменой |
| `cancel_job` | `jobId: number` | `boolean` | запрос отмены |
| `list_jobs` | — | `JobSnapshot[]` | живые и завершённые задания |
| `hide_to_tray` | — | — | скрыть окно |
| `show_main_window` | — | — | показать окно из трея |
| `open_log_file` | — | — | открыть журнал в проводнике |
| `download_preview` | `url: string` | `PreviewInfo` | заголовок, миниатюра, доступные высоты |
| `download_start` | `params: DownloadParams` | `number` | запуск скачивания сразу в выбранное место |
| `convert_start` | `params: ConvertParams` | `number` | конвертация очереди файлов в выбранную папку |
| `check_updates` | — | `UpdateInfo \| null` | проверка обновлений для канала из настроек |
| `start_update` | `info: UpdateInfo` | `number` | загрузка, проверка SHA-256 и отложенная установка |
| `sidecars_status` | — | `SidecarStatus[]` | найденные `yt-dlp` и `ffmpeg`: путь и источник |
| `ytdlp_status` | — | `YtDlpStatus` | установленная и последняя версия yt-dlp |
| `ytdlp_update` | — | `number` | скачивание yt-dlp в `%LOCALAPPDATA%` с проверкой SHA-256 |

Команды фазы 1 и 2 (повторяют Python-код и появятся со своими заданиями):
`pick_files`, `pick_folder`, `list_input_files`. Все они возвращают либо
данные, либо `job_id`, подчиняясь тем же соглашениям.

Событие `job://event` — единственный канал заданий:

```ts
type JobEventEnvelope =
  | { job_id: number; kind: string; state: "progress"; percent: number; file?: string }
  | { job_id: number; kind: string; state: "status"; message: string }
  | { job_id: number; kind: string; state: "ok"; message: string; path?: string }
  | { job_id: number; kind: string; state: "canceled" }
  | { job_id: number; kind: string; state: "failed"; message: string };
```

Поле `kind` — это `id` инструмента (`download`, `convert`), чтобы одна
вкладка слушала только свои задания, не заботясь о числовых идентификаторах.
Поле `file` заполняется только для операций с пакетом файлов и служит для
строки списка (аналог `progress_file`).

Почему отдельный канал, а не событие на каждое задание: подписка и
отписка не нужны при каждом запуске, а порядок событий гарантирован.
При переполнении `broadcast` пишется предупреждение в журнал, а интерфейс
перезапрашивает `list_jobs`. Единственный источник имён — `src/lib/ipc.ts`
для фронтенда и `commands.rs` для Rust; изменение сигнатуры в одном файле
требует изменения в другом.

---

## 8. Стратегия sidecar и Python-движок

Скачивание, конвертация и предпросмотр выполняются Python-движком:
Rust-оболочка запускает `utils/sidecar.py` и обменивается с ним строками
JSON. Так весь код PyQt-версии (`core/downloader.py`, `core/converter.py`,
`core/ffmpeg_utils.py`) используется без переписывания, и набор сайтов и
форматов совпадает с прежним.

Что поставляется в `src-tauri/resources`:

| Путь | Что это |
| --- | --- |
| `python/` | Встроенный Python 3.11 с `yt-dlp` и зависимостями (~90 МБ) |
| `utils/sidecar.py` | Скрипт движка |
| `utils/engine_bootstrap.py` | Переустановка `yt-dlp` для системного Python |
| `yt_dlp-*.whl` | Колесо для этого bootstrap (в релизе не используется) |
| `core/`, `utils/*.py` | Код движка из PyQt-версии |
| `yt-dlp.exe` | Обновляемая копия (приоритетнее встроенной) |
| `ffmpeg.exe` | Извлечение звука и конвертация |

Файлы не хранятся в git. `scripts/prepare_sidecars.py` (`npm run sidecars`)
скачивает `yt-dlp.exe`, копирует `ffmpeg.exe`, переносит `core/` и `utils/`
и кладёт колесо `yt_dlp-*.whl` с PyPI (около 3 МБ) для отладочного запуска
на системном Python. `scripts/prepare_engine_runtime.py` (`npm run engine`)
собирает встроенный Python из `python-build-standalone`. `beforeBuildCommand`
(`npm run sidecars:check`) не даёт собрать установщик без файлов движка.
Порядок поиска `yt-dlp.exe` и `ffmpeg.exe` реализован в
`tools::sidecar::resolve_with`:

1. `%LOCALAPPDATA%\MusicTools\bin` — обновляемая копия yt-dlp;
2. каталог ресурсов (dev — `src-tauri/resources`, релиз —
   `<каталог установки>\resources`);
3. каталог исполняемого файла (рядом с `music-tools.exe`);
4. каталоги из `PATH`;
5. только в отладочной сборке: `python -m yt_dlp` и `ffmpeg.exe` в корне
   репозитория.

### Протокол движка

`tools::engine` запускает интерпретатор один раз за сеанс и читает stdout
построчно. Внутри сайдкара `sys.stdout` подменён на stderr, а настоящий
дескриптор хранится отдельно, поэтому строки самого yt-dlp не ломают
протокол; диагностика идёт в stderr и попадает в `music_tools.log`.

Запрос (одна строка JSON в stdin):

```json
{"id": 3, "op": "download", "url": "https://...", "format": "mp3",
 "quality": "320kbps", "destination": "C:\\Music\\song.mp3"}
```

`op` — `download`, `convert`, `preview`, `ping`, `cancel`. События (одна
строка JSON в stdout):

```json
{"id": 3, "event": "status", "message": "Скачивание звука"}
{"id": 3, "event": "progress", "percent": 42}
{"id": 3, "event": "ok", "path": "C:\\Music\\song.mp3", "size": 88753004, "message": "Готово"}
{"id": 3, "event": "error", "message": "..."}
{"id": 3, "event": "canceled"}
```

Предпросмотр отвечает `ok` с полем `preview` (заголовок, миниатюра,
доступные высоты). `ping` отдаёт версии Python и yt-dlp для вкладки
«О программе».

`run_task` переводит `progress` и `status` в события `job://event`,
сглаживая проценты. Отмена (`request_cancel`) отправляет `{"op": "cancel"}`:
движок останавливает текущее задание и удаляет временные файлы, но процесс
не завершается, поэтому следующее задание стартует без задержки. Процесс
останавливается при выходе из приложения (`RunEvent::ExitRequested`).

Рабочий каталог движка — его корень (в репозитории `utils/`, в ресурсах
каталог с `core/`, `utils/` и `ffmpeg.exe`), поэтому относительные пути
yt-dlp ведут себя одинаково; `ffmpeg` передаётся абсолютным путём.

### Выбор интерпретатора

`sidecar::python_executable` берёт `resources/python/python.exe`, затем
`python` из `PATH`, затем `py`. Каталог `Microsoft\WindowsApps` пропускается:
там лежат заглушки Store-версии Python, которые не выполняют скрипт. Для
встроенного рантайма снимаются `PYTHONHOME` и `PYTHONPATH` пользователя.
Для системного Python один раз запускается `utils/engine_bootstrap.py`: он
ставит пакет `yt_dlp` из колеса рядом с движком, затем напрямую с GitHub,
затем из PyPI. На встроенном рантайме этот шаг пропускается — движок
поднимается и без сети. Переопределить интерпретатор можно переменной
`MUSIC_TOOLS_PYTHON`.

Обновление `yt-dlp` (`tools::ytdlp_update`) остаётся отдельным заданием:
копия в `%LOCALAPPDATA%\MusicTools\bin\yt-dlp.exe` перекрывает закреплённую
в ресурсах. Команда:

1. берёт последний выпуск через GitHub API и версию из `tag_name`;
2. скачивает `SHA2-256SUMS` и проверяет `sha256` файла, а также его размер;
3. пишет во временный `.part`, затем подменяет файл с резервной копией
   `.old` и откатом при ошибке (перезапись идущего exe на Windows
   невозможна, поэтому сначала `rename` старой копии);
4. запускает `yt-dlp --version`; если новая копия не стартует, возвращает
   предыдущую и сообщает об ошибке.

`ffmpeg` закреплён и обновляется только вместе с приложением.

---

## 9. Обновления: совместимость с `latest.json`

Действующий контракт (`core/updater.py`, `scripts/make_manifest.py`):

```json
{
  "version": "1.2.0",
  "channel": "stable",
  "notes": "...",
  "platforms": {
    "windows-x86_64": { "url": "https://...", "sha256": "...", "size": 12345678 }
  },
  "signature": { "algorithm": "ed25519", "key_id": "...", "value": "base64" }
}
```

Подпись — Ed25519 над каноническими байтами манифеста без ключа
`signature`: `json.dumps(obj, sort_keys=True, separators=(",", ":"),
ensure_ascii=False)`. Проверка fail-closed для `stable`.

`tauri-plugin-updater` ожидает свой формат: `version`, `pub_date`,
`platforms.<target>` с полями `signature`, `url`, `size`, где `signature`
— строка Ed25519 в формате minisign над самим бинарником, а не над
манифестом. Переписать `latest.json` под плагин нельзя: это сломает
обновление как у PyQt-версии, так и у уже выпущенных сборок. Поэтому
выбран вариант «существующий манифест плюс собственный установщик»:

* проверка манифеста и подписи перенесена в Rust один к одному
  (`src-tauri/src/update`): `ed25519-dalek` проверяет подпись над
  каноническими байтами, `sha2` — контрольную сумму, версии сравнивает
  собственный разбор (числа выпуска и предрелизы `a`/`b`/`rc`);
* формат остаётся прежним, поле `signature` остаётся объектом;
* скачивание — задание `update` с прогрессом; после проверки `sha256`
  запускается bat-скрипт, который подменяет exe с `.old`-копией и
  откатом при ошибке, как `_build_batch_script` в PyQt-версии;
* совместимость канонизации подтверждена побайтово: Rust-функция
  `canonical_manifest_bytes` выдаёт те же байты, что Python-версия, а
  подпись, созданная `scripts/make_manifest.py`, проходит проверку в Rust.
  Подделанный манифест отклоняется.

`tauri-plugin-updater` не подключается намеренно: он добавил бы вторую
сигнатуру и вторую семантику, из-за чего клиент проверял бы не то, что
подписывает существующий выпуск. Если позже пое решение, а не побочный эффект миграции.

Каналы `stable` и `beta` остаются частью манифеста (`channel`), а
выбор канала — в `settings.json`.

---

## 10. Порядок миграции

Фаза 0 — скелет (сделано): каркас Tauri, реестр инструментов, модель
заданий, настройки, журнал, трей, три вкладки-заглушки, сборка и
проверки.

Фаза 1 — скачивание (сделано): `tools/engine` и `utils/sidecar.py`
(скачивание через yt-dlp с кодом `core/downloader.py`),
`tools/download` (предпросмотр, форматы mp4/mp3/wav, битрейты, глубины,
безопасное имя файла, сохранение через `name (1).ext`), вкладка
«Скачивание». Место выбирается до старта, и движок сразу пишет результат
туда; HLS-потоки (`m3u8_native`) исключены из селекторов, фрагменты
качаются параллельно.

Фаза 2 — конвертация (сделано): `tools/convert` (очередь файлов, матрица
качества, прогресс по файлам и внутри файла, отмена с очисткой временных
файлов, перенос в выбранную папку), вкладка «Конвертация» с перетаскиванием.

Фаза 3 — обновление (сделано): `update` (проверка манифеста, подпись
Ed25519, SHA-256, скачивание, отложенная установка с откатом),
проверка при старте по `check_on_startup`, индикатор в строке состояния.
Трей и автозапуск были сделаны в скелете.

Осталось: ручной чек-лист гибрида в собранном приложении (см. `docs/QA.md`).

Фаза 4 — будущие инструменты: `metadata` (lofty), `bpm` (sidecar или
crate), `stems` (Demucs на 4 или 6 стемов, веса в установке). Каждый —
одна запись в реестре, один компонент, общий `JobContext`.

Паритет считается достигнутым, когда: скачивание поддерживает все
форматы и качества PyQt-версии, включая отмену и `name (1).ext`;
конвертация проходит по тем же входным и выходным форматам с той же
матрицей и тем же поведением при ошибке; трей и автозапуск работают
идентично; автообновление проверяет ту же подпись и умеет откатиться;
«О программе» и журнал доступны; настройки читаются из того же файла;
сборка `cargo tauri build` даёт установщик, проходящий ручной чек-лист
из `docs/QA.md` в части, не зависящей от Qt.

---

## 11. Гибрид «Rust-окно + Python-движок»

Долгое время скачивание и конвертация были переписаны на Rust и запускали
`yt-dlp.exe` и `ffmpeg.exe` как отдельные процессы. Оказалось, что
селекторы форматов и обход ограничений сайтов проще и надёжнее держать в
одном месте — в коде PyQt-версии. Поэтому движок вернулся в Python, а
Руст остался окном: он управляет заданиями, прогрессом, отменой,
обновлениями и треем.

Что это даёт:

* набор сайтов и форматов совпадает с PyQt-версией без дублирования
  логики;
* установка по-прежнему без прав администратора и без системного Python:
  интерпретатор лежит в ресурсах;
* обновление кода скачивания не требует пересборки Rust-части.

Цена: установщик вырос примерно на 90 МБ, и на каждое задание тратится
несколько сотен миллисекунд на запуск интерпретатора (он один на сеанс).

