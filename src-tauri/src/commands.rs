//! Команды Tauri: единый IPC-контракт.
//!
//! Каждая команда возвращает `Result<T, String>` — UI получает локализованную
//! строку. Длительные операции возвращают `job_id` немедленно; события идут
//! в `job://event`. Контракт описан в `docs/TAURI_ARCHITECTURE.md`.

use serde::Serialize;
use tauri::{AppHandle, State, WebviewWindow};

use crate::jobs::{JobError, JobOutcome, JobSnapshot};
use crate::settings::Settings;
use crate::state::AppState;
use crate::tools_registry::ToolDescriptor;

/// Унифицированный ответ об ошибке для IPC.
pub type IpcResult<T> = Result<T, String>;

// ---------------------------------------------------------------------------
// Служебные команды
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct AppInfo {
    pub name: String,
    pub version: String,
    pub identifier: String,
    pub log_path: String,
    pub settings_path: String,
    pub os: String,
    pub debug: bool,
}

/// Сведения о приложении: версия из `tauri.conf.json`, пути, ОС.
#[tauri::command]
pub async fn app_info(state: State<'_, AppState>, app: AppHandle) -> IpcResult<AppInfo> {
    Ok(AppInfo {
        name: app.package_info().name.clone(),
        version: state.version.clone(),
        identifier: app.config().identifier.clone(),
        log_path: state.log_path.display().to_string(),
        settings_path: crate::settings::settings_path().display().to_string(),
        os: format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
        debug: cfg!(debug_assertions),
    })
}

// ---------------------------------------------------------------------------
// Реестр инструментов
// ---------------------------------------------------------------------------

/// Возвращает включённые инструменты, отсортированные по (order, title).
#[tauri::command]
pub async fn get_tools(state: State<'_, AppState>) -> IpcResult<Vec<ToolDescriptor>> {
    Ok(state.tools.enabled().into_iter().cloned().collect())
}

// ---------------------------------------------------------------------------
// Настройки
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn get_settings(state: State<'_, AppState>) -> IpcResult<Settings> {
    let guard = state.settings.lock().map_err(|_| "блокировка настроек отравлена".to_string())?;
    Ok(guard.clone())
}

/// Частичное обновление настроек: неизвестные ключи отбрасываются,
/// некорректные каналы откатываются к `stable`, запись атомарна.
#[tauri::command]
pub async fn update_settings(
    state: State<'_, AppState>,
    patch: serde_json::Value,
) -> IpcResult<Settings> {
    let mut guard = state.settings.lock().map_err(|_| "блокировка настроек отравлена".to_string())?;
    let mut merged = serde_json::to_value(&*guard).map_err(|e| format!("сериализация настроек: {e}"))?;
    if let (Some(dst), Some(src)) = (merged.as_object_mut(), patch.as_object()) {
        for (k, v) in src {
            dst.insert(k.clone(), v.clone());
        }
    }
    let updated: Settings =
        serde_json::from_value(merged).map_err(|e| format!("некорректные настройки: {e}"))?;
    updated.save().map_err(|e| format!("не удалось сохранить настройки: {e}"))?;
    *guard = updated.clone();
    Ok(updated)
}

// ---------------------------------------------------------------------------
// Задания
// ---------------------------------------------------------------------------

/// Демонстрация контракта задания: шаги с прогрессом и отменой.
/// Реальные download/convert пишутся так же (см. docs/TAURI_ARCHITECTURE.md).
#[tauri::command]
pub async fn start_demo_job(state: State<'_, AppState>, steps: Option<u8>) -> IpcResult<u64> {
    let steps = steps.unwrap_or(20).max(1);
    let id = state.jobs.spawn("demo", move |ctx| {
        Box::pin(async move {
            for step in 1..=steps {
                if let Err(JobError::Cancelled) = ctx.check_cancel() {
                    return JobOutcome::Canceled;
                }
                ctx.status(format!("Шаг {step} из {steps}"));
                ctx.progress((step as u32 * 100 / steps as u32) as u8);
                if let Err(JobError::Cancelled) = ctx.sleep(50).await {
                    return JobOutcome::Canceled;
                }
            }
            JobOutcome::ok(format!("демонстрация завершена: {steps} шагов"))
        })
    });
    Ok(id)
}

#[tauri::command]
pub async fn cancel_job(state: State<'_, AppState>, job_id: u64) -> IpcResult<bool> {
    Ok(state.jobs.cancel(job_id))
}

#[tauri::command]
pub async fn list_jobs(state: State<'_, AppState>) -> IpcResult<Vec<JobSnapshot>> {
    Ok(state.jobs.snapshot())
}

// ---------------------------------------------------------------------------
// Скачивание
// ---------------------------------------------------------------------------

/// Предпросмотр ссылки: заголовок, миниатюра, доступные разрешения.
///
/// Выполняется синхронно для UI (до 60 секунд), поэтому вызывается только
/// после паузы ввода и с индикатором загрузки на стороне фронтенда.
#[tauri::command]
pub async fn download_preview(url: String) -> IpcResult<crate::tools::download::PreviewInfo> {
    crate::tools::download::preview(&url).await.map_err(|e| e.to_string())
}

/// Запускает скачивание и сразу возвращает `job_id`.
#[tauri::command]
pub async fn download_start(
    state: State<'_, AppState>,
    params: crate::tools::download::DownloadParams,
) -> IpcResult<u64> {
    let id = state.jobs.spawn("download", move |ctx| {
        Box::pin(async move { crate::tools::download::run_job(&ctx, params).await })
    });
    Ok(id)
}

// ---------------------------------------------------------------------------
// Конвертация
// ---------------------------------------------------------------------------

/// Запускает конвертацию очереди файлов, возвращает `job_id`.
#[tauri::command]
pub async fn convert_start(
    state: State<'_, AppState>,
    params: crate::tools::convert::ConvertParams,
) -> IpcResult<u64> {
    let id = state.jobs.spawn("convert", move |ctx| {
        Box::pin(async move { crate::tools::convert::run_job(&ctx, params).await })
    });
    Ok(id)
}

// ---------------------------------------------------------------------------
// Анализ
// ---------------------------------------------------------------------------

/// Запускает анализ темпа и тональности, возвращает `job_id`.
#[tauri::command]
pub async fn analysis_start(
    state: State<'_, AppState>,
    params: crate::tools::analysis::AnalysisParams,
) -> IpcResult<u64> {
    let id = state.jobs.spawn("analysis", move |ctx| {
        Box::pin(async move { crate::tools::analysis::run_job(&ctx, params).await })
    });
    Ok(id)
}

// ---------------------------------------------------------------------------
// Теги
// ---------------------------------------------------------------------------

/// Запускает чтение тегов, возвращает `job_id`; строки приходят событием `data`.
#[tauri::command]
pub async fn tags_read(
    state: State<'_, AppState>,
    params: crate::tools::tags::TagsReadParams,
) -> IpcResult<u64> {
    let id = state.jobs.spawn("tags-read", move |ctx| {
        Box::pin(async move { crate::tools::tags::read_job(&ctx, params).await })
    });
    Ok(id)
}

/// Запускает запись тегов, возвращает `job_id`.
#[tauri::command]
pub async fn tags_write(
    state: State<'_, AppState>,
    params: crate::tools::tags::TagsWriteParams,
) -> IpcResult<u64> {
    let id = state.jobs.spawn("tags-write", move |ctx| {
        Box::pin(async move { crate::tools::tags::write_job(&ctx, params).await })
    });
    Ok(id)
}

// ---------------------------------------------------------------------------
// Стемы
// ---------------------------------------------------------------------------

/// Запускает разделение очереди на стемы, возвращает `job_id`.
#[tauri::command]
pub async fn stems_start(
    state: State<'_, AppState>,
    params: crate::tools::stems::StemsParams,
) -> IpcResult<u64> {
    let id = state.jobs.spawn("stems", move |ctx| {
        Box::pin(async move { crate::tools::stems::run_job(&ctx, params).await })
    });
    Ok(id)
}

/// Переносит готовый файл задания из временного каталога в выбранное место.
#[tauri::command]
pub async fn save_download(path: String, destination: String) -> IpcResult<String> {
    crate::tools::save::save_file(&path, &destination).map_err(|e| e.to_string())
}

/// Переносит готовые файлы задания из временной папки в выбранную.
#[tauri::command]
pub async fn save_convert(dir: String, destination: String) -> IpcResult<String> {
    crate::tools::save::save_dir(&dir, &destination).map_err(|e| e.to_string())
}

/// Переносит папки стемов из временного каталога задания в выбранную папку.
#[tauri::command]
pub async fn save_stems(dir: String, destination: String) -> IpcResult<String> {
    crate::tools::save::save_dir(&dir, &destination).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// Обновления
// ---------------------------------------------------------------------------

/// Проверяет обновления для выбранного канала. Сетевые ошибки — это `None`.
#[tauri::command]
pub async fn check_updates(
    state: State<'_, AppState>,
) -> IpcResult<Option<crate::update::UpdateInfo>> {
    let channel = state
        .settings
        .lock()
        .map(|guard| guard.channel.clone())
        .unwrap_or_else(|_| crate::settings::DEFAULT_CHANNEL.to_owned());

    Ok(
        crate::update::check_for_updates(
            crate::update::GITHUB_REPO,
            &channel,
            &state.version,
        )
        .await,
    )
}

/// Скачивает обновление и запускает отложенную установку.
///
/// После успеха приложение завершается: скрипт ждёт освобождения exe,
/// подменяет его и запускает новую версию.
#[tauri::command]
pub async fn start_update(
    state: State<'_, AppState>,
    app: AppHandle,
    info: crate::update::UpdateInfo,
) -> IpcResult<u64> {
    let current_exe = std::env::current_exe()
        .map_err(|e| format!("не удалось определить путь к приложению: {e}"))?;

    let id = state.jobs.spawn("update", move |ctx| {
        Box::pin(async move {
            let mut last: u8 = 0;
            let result = crate::update::perform_update(&info, &current_exe, |percent| {
                if percent != last {
                    last = percent;
                    ctx.progress(percent);
                }
            })
            .await;

            match result {
                Ok(message) => {
                    // Даём событию `ok` дойти до интерфейса, затем выходим:
                    // скрипт обновления ждёт освобождения exe.
                    let handle = app.clone();
                    tauri::async_runtime::spawn(async move {
                        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
                        handle.exit(0);
                    });
                    JobOutcome::ok(message)
                }
                Err(message) => JobOutcome::failed(message),
            }
        })
    });
    Ok(id)
}

// ---------------------------------------------------------------------------
// Обновление yt-dlp
// ---------------------------------------------------------------------------

/// Найденные программы (`yt-dlp`, `ffmpeg`): путь и источник.
#[tauri::command]
pub async fn sidecars_status() -> IpcResult<Vec<crate::tools::sidecar::SidecarStatus>> {
    Ok(crate::tools::sidecar::all_statuses())
}

/// Текущая и доступная версия yt-dlp. Без сети возвращает локальные данные.
#[tauri::command]
pub async fn ytdlp_status() -> IpcResult<crate::tools::ytdlp_update::YtDlpStatus> {
    Ok(crate::tools::ytdlp_update::status().await)
}

/// Скачивает последний yt-dlp в профиль пользователя с проверкой SHA-256.
#[tauri::command]
pub async fn ytdlp_update(state: State<'_, AppState>) -> IpcResult<u64> {
    let id = state.jobs.spawn("ytdlp_update", move |ctx| {
        Box::pin(async move {
            let last = std::sync::atomic::AtomicU8::new(255);
            match crate::tools::ytdlp_update::update(&ctx, |percent| {
                let prev = last.swap(percent, std::sync::atomic::Ordering::Relaxed);
                if prev != percent {
                    ctx.progress(percent);
                }
            })
            .await
            {
                Ok(outcome) => outcome,
                Err(JobError::Cancelled) => JobOutcome::Canceled,
                Err(JobError::Failed(message)) => JobOutcome::failed(message),
            }
        })
    });
    Ok(id)
}

// ---------------------------------------------------------------------------
// Окно и трей
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn hide_to_tray(window: WebviewWindow) -> IpcResult<()> {
    window.hide().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn show_main_window(app: AppHandle) -> IpcResult<()> {
    crate::tray::show_main_window(&app);
    Ok(())
}

/// Открывает файл журнала в проводнике Windows.
#[tauri::command]
pub async fn open_log_file(state: State<'_, AppState>) -> IpcResult<()> {
    let path = state.log_path.clone();
    #[cfg(windows)]
    {
        std::process::Command::new("explorer")
            .arg(&path)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("не удалось открыть {}: {e}", path.display()))
    }
    #[cfg(not(windows))]
    {
        Err(format!("открытие файла поддерживается только в Windows: {}", path.display()))
    }
}

/// Открывает ссылку в браузере по умолчанию.
///
/// Разрешены только `http` и `https`: команда не должна становиться способом
/// запустить произвольную программу из интерфейса.
#[tauri::command]
pub async fn open_url(url: String) -> IpcResult<()> {
    let trimmed = url.trim();
    let allowed = trimmed.starts_with("https://") || trimmed.starts_with("http://");
    if !allowed {
        return Err("открывать можно только ссылки http и https".to_string());
    }

    #[cfg(windows)]
    {
        // `cmd /c start` разбирает и `&` в URL, поэтому первый аргумент после
        // `start` — пустая строка: она задаёт заголовок окна и защищает URL.
        std::process::Command::new("cmd")
            .args(["/c", "start", "", trimmed])
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("не удалось открыть ссылку: {e}"))
    }
    #[cfg(not(windows))]
    {
        std::process::Command::new("xdg-open")
            .arg(trimmed)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("не удалось открыть ссылку: {e}"))
    }
}
