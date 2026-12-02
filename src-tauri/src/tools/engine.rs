//! Python-движок скачивания, конвертации и анализа.
//!
//! Скачивание, конвертация и анализ вынесены в скрипт `utils/sidecar.py` — это
//! тот же код из `core/`, что использовала PyQt-версия 1.1.0. Rust-оболочка
//! запускает скрипт встроенным Python и общается с ним строками JSON:
//!
//! * запрос — одна строка stdin (`{"id": 1, "op": "download", ...}`);
//! * ответы — строки stdout (`{"id": 1, "event": "progress", "percent": 42}`);
//! * диагностика — stderr, попадает в журнал приложения.
//!
//! Отмена не убивает процесс: Rust отправляет `{"op": "cancel"}`, Python
//! останавливает текущее задание и убирает временные файлы. Дерево процессов
//! снимается только при падении скрипта или выходе из приложения.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout};
use tokio::sync::mpsc;
use tokio::sync::Mutex as AsyncMutex;

use crate::jobs::{JobContext, JobError, JobResult};
use crate::tools::sidecar::{self, CommandSpec};

/// Сколько ждать ответа на предпросмотр.
pub const PREVIEW_TIMEOUT: Duration = Duration::from_secs(60);

/// Сколько ждать появления файла скрипта при запуске.
pub const START_TIMEOUT: Duration = Duration::from_secs(15);

/// Имя скрипта относительно каталога ресурсов или корня репозитория.
const SCRIPT_NAME: &str = "sidecar.py";

/// Путь до скрипта: каталог ресурсов установки, затем `utils/` рядом с
/// репозиторием (отладочный запуск). Встроенный Python привязан к своему
/// каталогу, поэтому скрипт берётся оттуда же: смешивать копии нельзя.
pub fn script_path() -> Option<PathBuf> {
    if let Ok(dir) = sidecar::resolve_python() {
        // Каталог ресурсов: установка даёт `<приложение>\resources`, отладка
        // и сборка `target\release` — его же; portable exe лежит рядом.
        for candidate in [
            dir.join("utils").join(SCRIPT_NAME),
            dir.join("resources").join("utils").join(SCRIPT_NAME),
        ] {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    // Сборка не из репозитория (portable exe в `release/`): `utils/` в
    // репозитории был бы развилкой — движок берётся только из ресурсов.
    if !cfg!(debug_assertions) {
        return None;
    }

    // Общий каталог движка в репозитории: `utils/` рядом с `src-tauri`.
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent()?.to_path_buf();
    let candidate = root.join("utils").join(SCRIPT_NAME);
    candidate.is_file().then_some(candidate)
}

/// Готовый к работе процесс Python-движка.
pub struct Engine {
    events: AsyncMutex<mpsc::UnboundedReceiver<Event>>,
    child: Mutex<Option<Child>>,
}

/// Ввод движка отдельно от [`Engine`]: отмена не должна ждать, пока задание
/// отпустит блокировку общего состояния.
static STDIN: OnceLock<AsyncMutex<Option<ChildStdin>>> = OnceLock::new();

fn stdin_slot() -> &'static AsyncMutex<Option<ChildStdin>> {
    STDIN.get_or_init(|| AsyncMutex::new(None))
}

/// Событие из stdout скрипта.
#[derive(Debug, Clone, Deserialize)]
pub struct Event {
    pub id: u64,
    pub event: String,
    #[serde(default)]
    pub percent: Option<u8>,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub preview: Option<PreviewData>,
    #[serde(default)]
    pub result: Option<serde_json::Value>,
    #[serde(default)]
    pub data: Option<serde_json::Value>,
}

/// Данные предпросмотра в том виде, в каком их отдаёт скрипт.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PreviewData {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub thumbnail: String,
    #[serde(default)]
    pub heights: Vec<u32>,
}

/// Запрос задания скачивания.
#[derive(Debug, Serialize)]
pub struct DownloadRequest {
    pub id: u64,
    pub op: &'static str,
    pub url: String,
    pub format: String,
    pub quality: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub destination: Option<String>,
}

/// Запрос задания конвертации.
#[derive(Debug, Serialize)]
pub struct ConvertRequest {
    pub id: u64,
    pub op: &'static str,
    pub files: Vec<String>,
    pub format: String,
    pub quality: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub destination: Option<String>,
}

/// Учёт последнего полученного процента по каждому заданию.
#[derive(Debug, Default)]
struct ProgressTrack {
    last: u8,
    counter: u32,
}

static ENGINE: std::sync::OnceLock<tokio::sync::Mutex<Option<Engine>>> =
    std::sync::OnceLock::new();
static PROGRESS: OnceLock<Mutex<HashMap<u64, ProgressTrack>>> = OnceLock::new();

fn progress_map() -> &'static Mutex<HashMap<u64, ProgressTrack>> {
    PROGRESS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Общий процесс для всех заданий: запускается при первом обращении.
fn shared() -> &'static tokio::sync::Mutex<Option<Engine>> {
    ENGINE.get_or_init(|| tokio::sync::Mutex::new(None))
}

/// Есть ли во встроенном Python пакет `yt_dlp` (рантайм собран с движком).
pub fn bundled_has_ytdlp() -> bool {
    sidecar::resolve_python()
        .map(|dir| dir.join("python").join("Lib").join("site-packages").join("yt_dlp").is_dir())
        .unwrap_or(false)
}

/// Запускается ли движок на встроенном Python (а не на системном).
pub fn uses_embedded_python() -> bool {
    if std::env::var_os("MUSIC_TOOLS_PYTHON").is_some() {
        return false;
    }
    sidecar::resolve_python()
        .map(|dir| dir.join("python").join("python.exe").is_file())
        .unwrap_or(false)
}

fn bootstrap_path(script: &Path) -> Option<PathBuf> {
    let candidate = script.with_file_name("engine_bootstrap.py");
    candidate.is_file().then_some(candidate)
}

/// Запускает `engine_bootstrap.py` и переписывает его вывод в журнал:
/// иначе причина отказа видна только в консоли, которой у оконной сборки нет.
async fn run_bootstrap(python: &Path, bootstrap: &Path, cwd: &Path) -> Result<(), String> {
    let output = CommandSpec::new(python)
        .arg("-u")
        .arg(bootstrap.display().to_string())
        .cwd(cwd)
        .build()
        .output()
        .await
        .map_err(|e| format!("не удалось запустить {}: {e}", bootstrap.display()))?;

    let stderr = String::from_utf8_lossy(&output.stderr);
    for line in stderr.lines().filter(|line| !line.trim().is_empty()).take(200) {
        log::info!("движок (bootstrap): {line}");
    }

    if output.status.success() {
        Ok(())
    } else {
        let reason = stderr
            .lines()
            .last()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .unwrap_or("без вывода");
        Err(format!("код {:?}, {reason}", output.status.code()))
    }
}

/// Рабочий каталог движка — его корень: в репозитории `utils/`, в ресурсах
/// каталог, где лежат `core/`, `utils/` и `ffmpeg.exe`.
fn root_dir(script: &Path) -> PathBuf {
    script.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."))
}

/// Гарантирует, что процесс запущен, и возвращает эксклюзивный доступ.
///
/// Задания одного вида идут последовательно (в интерфейсе в каждый момент
/// активно не больше одного), поэтому держать блокировку на всё задание
/// безопасно и просто.
pub async fn acquire() -> JobResult<tokio::sync::MutexGuard<'static, Option<Engine>>> {
    let guard = shared().lock().await;
    if guard.is_none() {
        return Err(JobError::Failed(
            "Python-движок не запущен. Перезапустите приложение.".to_owned(),
        ));
    }
    Ok(guard)
}

/// Гарантирует, что движок запущен: первый запрос поднимает процесс сам.
async fn ensure_started() -> Result<(), String> {
    // Проверка и запуск идут под одной блокировкой `start()`, иначе два
    // одновременных задания создали бы два процесса.
    if shared().lock().await.is_some() {
        return Ok(());
    }
    start().await
}

/// Запускает процесс один раз за сеанс и читает его вывод в фоне.
pub async fn start() -> Result<(), String> {
    let mut guard = shared().lock().await;
    if guard.is_some() {
        return Ok(());
    }

    let script = script_path().ok_or_else(|| {
        "Движок не найден: рядом с приложением нет resources/utils/sidecar.py. \
         Запускайте установленную программу или portable exe рядом с каталогом resources."
            .to_owned()
    })?;
    let python = sidecar::python_executable();
    log::info!("движок: {} ({})", script.display(), python.display());

    let mut command = CommandSpec::new(&python)
        .arg("-u")
        .arg(script.display().to_string())
        .cwd(root_dir(&script))
        .build();
    command
        .stdin(std::process::Stdio::piped())
        .env("PYTHONUTF8", "1")
        .env("PYTHONIOENCODING", "utf-8")
        .env("PYTHONDONTWRITEBYTECODE", "1");

    if crate::tools::engine::uses_embedded_python() {
        // Готовый рантайм: интерпретатор лежит рядом с движком, PYTHONHOME
        // и PYTHONPATH пользователя его ломают.
        command
            .env_remove("PYTHONHOME")
            .env_remove("PYTHONPATH");
    } else if let Some(bootstrap) = bootstrap_path(&script) {
        // Системный Python: пакет мог остаться удалённой заглушкой, тогда его
        // переустанавливает bootstrap (встроенный рантайм этого не требует).
        log::info!("движок: проверка yt-dlp ({})", bootstrap.display());
        match run_bootstrap(&python, &bootstrap, &root_dir(&script)).await {
            Ok(()) => {}
            Err(reason) => log::warn!("движок: bootstrap не прошёл: {reason}"),
        }
    }

    let mut child = command
        .spawn()
        .map_err(|e| format!("Не удалось запустить Python-движок: {e}"))?;

    let stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    if let Some(stderr) = stderr {
        tokio::spawn(async move {
            let reader = BufReader::new(stderr);
            let mut lines = reader.lines();
            loop {
                match lines.next_line().await {
                    Ok(Some(line)) => log::info!("движок: {line}"),
                    Ok(None) => break,
                    Err(e) => {
                        log::warn!("движок stderr: {e}");
                        break;
                    }
                }
            }
        });
    }

    let (tx, rx) = mpsc::unbounded_channel();
    if let Some(stdout) = stdout {
        tokio::spawn(read_events(stdout, tx));
    }

    *stdin_slot().lock().await = stdin;

    *guard = Some(Engine {
        events: AsyncMutex::new(rx),
        child: Mutex::new(None),
    });

    // Процесс остаётся в структуре, чтобы отслеживать его жизненный цикл.
    if let Some(engine) = guard.as_mut() {
        *engine.child.lock().unwrap() = Some(child);
    }
    log::info!("Python-движок запущен");
    Ok(())
}

async fn read_events(stdout: ChildStdout, tx: mpsc::UnboundedSender<Event>) {
    let mut lines = BufReader::new(stdout).lines();
    loop {
        match lines.next_line().await {
            Ok(Some(line)) => {
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                match serde_json::from_str::<Event>(line) {
                    Ok(event) => {
                        if tx.send(event).is_err() {
                            break;
                        }
                    }
                    Err(e) => log::warn!("движок: неразборчивая строка: {e}: {line}"),
                }
            }
            Ok(None) => break,
            Err(e) => {
                log::warn!("движок stdout: {e}");
                break;
            }
        }
    }
    log::info!("Python-движок закрыл вывод");
}

/// Отправляет запрос в процесс.
async fn send(payload: &serde_json::Value) -> JobResult<()> {
    let mut stdin = stdin_slot().lock().await;
    let Some(stdin) = stdin.as_mut() else {
        return Err(JobError::Failed(
            "Python-движок недоступен. Перезапустите приложение.".to_owned(),
        ));
    };
    let mut line = serde_json::to_string(payload)
        .map_err(|e| JobError::Failed(format!("не удалось собрать запрос: {e}")))?;
    line.push('\n');
    stdin
        .write_all(line.as_bytes())
        .await
        .map_err(|e| JobError::Failed(format!("не удалось отправить задание движку: {e}")))?;
    stdin
        .flush()
        .await
        .map_err(|e| JobError::Failed(format!("не удалось отправить задание движку: {e}")))?;
    Ok(())
}

/// Просит движок остановить текущее задание.
///
/// Общую блокировку не берём: её держит выполняющееся задание, и отмена
/// ждала бы его завершения.
pub async fn request_cancel() {
    let payload = serde_json::json!({
        "id": 0,
        "op": "cancel",
    });
    if let Err(e) = send(&payload).await {
        log::warn!("не удалось отменить задание движка: {e}");
    }
}

/// Итог выполнения задания по событиям движка.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Outcome {
    Ok { path: Option<String>, size: Option<u64>, message: String },
    Canceled,
    Failed(String),
}

/// Выполняет задание: отправляет запрос и переводит события в прогресс UI.
pub(crate) async fn run_task(
    ctx: &JobContext,
    request: serde_json::Value,
    job_id: u64,
) -> JobResult<Outcome> {
    ensure_started().await.map_err(JobError::Failed)?;
    let guard = acquire().await?;
    let Some(engine) = guard.as_ref() else {
        return Err(JobError::Failed(
            "Python-движок не запущен. Перезапустите приложение.".to_owned(),
        ));
    };

    progress_map().lock().unwrap().insert(job_id, ProgressTrack::default());
    if let Err(e) = send(&request).await {
        progress_map().lock().unwrap().remove(&job_id);
        return Err(e);
    }

    let result = loop {
        let event = {
            let mut events = engine.events.lock().await;
            events.recv().await
        };

        let Some(event) = event else {
            break Err(JobError::Failed(
                "Python-движок завершился неожиданно. Перезапустите приложение.".to_owned(),
            ));
        };

        if event.id != job_id {
            continue;
        }

        match event.event.as_str() {
            "progress" => {
                if let Some(percent) = event.percent {
                    apply_progress(ctx, job_id, percent);
                }
            }
            "status" => {
                if let Some(message) = event.message {
                    ctx.status(message);
                }
            }
            "data" => {
                if let Some(data) = event.data {
                    ctx.data(data);
                }
            }
            "ok" => {
                let message = event
                    .message
                    .unwrap_or_else(|| "Готово".to_owned());
                let outcome = if event.preview.is_some() {
                    Outcome::Ok { path: None, size: None, message }
                } else {
                    Outcome::Ok { path: event.path, size: event.size, message }
                };
                break Ok(outcome);
            }
            "error" => {
                break Ok(Outcome::Failed(
                    event.message.unwrap_or_else(|| "Неизвестная ошибка движка".to_owned()),
                ));
            }
            "canceled" => break Ok(Outcome::Canceled),
            other => log::debug!("движок: событие {other}"),
        }
    };

    progress_map().lock().unwrap().remove(&job_id);
    result
}

/// Сглаживает проценты: UI не должен получать частые мелкие скачки.
fn apply_progress(ctx: &JobContext, job_id: u64, percent: u8) {
    let mut map = progress_map().lock().unwrap();
    let track = map.entry(job_id).or_default();
    track.counter = track.counter.wrapping_add(1);
    if percent <= track.last {
        return;
    }
    // Меняем значение не чаще, чем раз в 10 событий или когда шаг заметен.
    if track.counter % 5 != 0 && percent.saturating_sub(track.last) < 2 && percent < 100 {
        return;
    }
    track.last = percent;
    ctx.progress(percent);
}

/// Отправляет запрос и ждёт ответа с этим `id`, пока не истечёт `wait_for`.
async fn request_with_timeout(
    job_id: u64,
    payload: &serde_json::Value,
    wait_for: Duration,
) -> JobResult<Event> {
    ensure_started().await.map_err(JobError::Failed)?;
    let guard = acquire().await?;
    let Some(engine) = guard.as_ref() else {
        return Err(JobError::Failed("Python-движок не запущен.".to_owned()));
    };

    send(payload).await?;

    let deadline = tokio::time::Instant::now() + wait_for;
    loop {
        let event = {
            let mut events = engine.events.lock().await;
            match tokio::time::timeout_at(deadline, events.recv()).await {
                Ok(Some(event)) => event,
                Ok(None) => {
                    return Err(JobError::Failed(
                        "Python-движок завершился неожиданно. Перезапустите приложение.".to_owned(),
                    ))
                }
                Err(_) => {
                    return Err(JobError::Failed(format!(
                        "yt-dlp не ответил за {} секунд. Проверьте подключение и ссылку.",
                        wait_for.as_secs()
                    )))
                }
            }
        };
        if event.id == job_id {
            return Ok(event);
        }
    }
}

/// Загружает предпросмотр через движок.
pub async fn preview(url: &str) -> JobResult<PreviewData> {
    let payload = serde_json::json!({
        "id": PREVIEW_JOB_ID,
        "op": "preview",
        "url": url,
    });

    match request_with_timeout(PREVIEW_JOB_ID, &payload, PREVIEW_TIMEOUT).await? {
        Event { event, preview, .. } if event == "ok" => preview.ok_or_else(|| {
            JobError::Failed("Движок не передал сведения о ролике.".to_owned())
        }),
        Event { event, message, .. } if event == "error" => Err(JobError::Failed(
            message.unwrap_or_else(|| "Не удалось получить сведения о ролике".to_owned()),
        )),
        other => Err(JobError::Failed(format!(
            "Неожиданный ответ движка: {}",
            other.event
        ))),
    }
}

/// Идентификатор предпросмотра: специальный, чтобы не путать с заданиями.
const PREVIEW_JOB_ID: u64 = 0;

/// Завершает процесс движка вместе с потомками.
pub async fn shutdown() {
    let mut guard = shared().lock().await;
    let Some(engine) = guard.take() else { return };
    if let Some(mut stdin) = stdin_slot().lock().await.take() {
        let _ = stdin.shutdown().await;
    }
    if let Some(mut child) = engine.child.lock().unwrap().take() {
        let _ = tokio::time::timeout(Duration::from_secs(10), child.wait()).await;
        let _ = child.kill().await;
    }
    log::info!("Python-движок остановлен");
}

/// Диагностика для «О программе»: версии Python и yt-dlp.
pub async fn version_info() -> Option<String> {
    let guard = acquire().await.ok()?;
    let engine = guard.as_ref()?;
    send(&serde_json::json!({"id": 0, "op": "ping"})).await.ok()?;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let event = {
            let mut events = engine.events.lock().await;
            match tokio::time::timeout_at(deadline, events.recv()).await {
                Ok(Some(event)) => event,
                _ => return None,
            }
        };
        if event.id != 0 {
            continue;
        }
        if let Some(result) = event.result {
            let python = result.get("python").and_then(|v| v.as_str()).unwrap_or("?");
            let ytdlp = result.get("yt_dlp").and_then(|v| v.as_str()).unwrap_or("нет");
            return Some(format!("Python {python}, yt-dlp {ytdlp}"));
        }
    }
}

/// Ошибка ввода-вывода при запуске, приведённая к тексту для пользователя.
pub fn describe_error(error: io::Error) -> String {
    format!("Не удалось запустить Python-движок: {error}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Хост движка на быстром задании: процесс запускается сам, получает
    /// событие `ok` и завершается. Проверяет, что окно не висит после ответа.
    /// Запуск: `cargo test --lib engine_quick_task -- --ignored --nocapture`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "запускает внешний Python"]
    async fn engine_quick_task() {
        let (tx, _rx) = tokio::sync::broadcast::channel(64);
        let ctx = JobContext::for_test("download", tx);
        let started = std::time::Instant::now();
        let request = serde_json::json!({
            "id": ctx.job_id(),
            "op": "download",
            "url": "",
            "format": "mp3",
            "quality": "320kbps",
        });
        let outcome = run_task(&ctx, request, ctx.job_id()).await;
        let elapsed = started.elapsed();
        shutdown().await;
        println!("outcome: {outcome:?} за {elapsed:?}");

        match outcome {
            Ok(Outcome::Failed(message)) => {
                assert!(message.contains("http"), "неожиданная ошибка: {message}");
            }
            other => panic!("ожидалась ошибка проверки ссылки, получено {other:?}"),
        }
        assert!(elapsed < Duration::from_secs(30), "задание зависло: {elapsed:?}");
    }

    /// Предпросмотр отвечает и не блокирует вызывающего.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "запускает внешний Python"]
    async fn engine_preview_rejects_bad_url() {
        let started = std::time::Instant::now();
        let result = preview("не ссылка").await;
        shutdown().await;
        assert!(result.is_err(), "ожидалась ошибка ссылки");
        assert!(started.elapsed() < Duration::from_secs(30));
    }
}
