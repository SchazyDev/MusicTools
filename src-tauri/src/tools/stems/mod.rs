//! Разделение трека на стемы (Demucs, CPU).
//!
//! Модель, веса и сам Demucs лежат во встроенном Python. Rust проверяет
//! параметры, запускает операцию `stems` и возвращает временную папку с
//! результатом: место сохранения пользователь выбирает после задания.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::jobs::{JobContext, JobError, JobOutcome, JobResult};
use crate::tools::engine::{self, Outcome};

/// Расширения, которые принимает вкладка. Вход всё равно декодируется ffmpeg.
pub const ALLOWED_EXTENSIONS: [&str; 6] = ["mp3", "wav", "flac", "aac", "ogg", "m4a"];

/// Стемы, которые умеет отдавать Demucs (порядок вкладки).
pub const ALLOWED_STEMS: [&str; 4] = ["vocals", "drums", "bass", "other"];

/// Параметры задания из IPC.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StemsParams {
    pub files: Vec<String>,
    /// Какие стемы сохранить; пустой список — ошибка.
    pub stems: Vec<String>,
}

/// Поддерживается ли расширение файла.
pub fn is_allowed_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| ALLOWED_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

/// Отбирает существующие аудиофайлы.
pub fn validated_files(files: &[String]) -> JobResult<Vec<PathBuf>> {
    if files.is_empty() {
        return Err(JobError::Failed("Выберите файлы для разделения.".to_owned()));
    }

    let mut accepted = Vec::new();
    let mut rejected = Vec::new();
    for raw in files {
        let path = PathBuf::from(raw);
        if !path.is_file() {
            rejected.push(format!("файл не найден: {raw}"));
        } else if !is_allowed_extension(&path) {
            rejected.push(format!("неподдерживаемый формат: {raw}"));
        } else {
            accepted.push(path);
        }
    }

    if accepted.is_empty() {
        return Err(JobError::Failed(format!(
            "Нет файлов для разделения:\n{}",
            rejected.join("\n")
        )));
    }
    if !rejected.is_empty() {
        log::warn!("стемы: пропущены файлы: {}", rejected.join("; "));
    }
    Ok(accepted)
}

/// Проверяет и нормализует выбор стемов: только известные, без повторов.
pub fn validated_stems(stems: &[String]) -> JobResult<Vec<String>> {
    if stems.is_empty() {
        return Err(JobError::Failed("Выберите хотя бы один стем.".to_owned()));
    }
    let mut selected: Vec<String> = Vec::new();
    for raw in stems {
        let name = raw.trim().to_ascii_lowercase();
        if !ALLOWED_STEMS.contains(&name.as_str()) {
            return Err(JobError::Failed(format!(
                "Неизвестный стем: {raw}. Доступны: {}.",
                ALLOWED_STEMS.join(", ")
            )));
        }
        if !selected.contains(&name) {
            selected.push(name);
        }
    }
    // Порядок результата не зависит от порядка галочек в интерфейсе.
    selected.sort_by_key(|name| ALLOWED_STEMS.iter().position(|s| s == name));
    Ok(selected)
}

/// Выполняет задание разделения.
pub async fn run_job(ctx: &JobContext, params: StemsParams) -> JobOutcome {
    match execute(ctx, &params).await {
        Ok(dir) => JobOutcome::ok_with_path("Разделение завершено.".to_owned(), dir),
        Err(JobError::Cancelled) => JobOutcome::Canceled,
        Err(JobError::Failed(message)) => JobOutcome::failed(message),
    }
}

async fn execute(ctx: &JobContext, params: &StemsParams) -> JobResult<String> {
    let files = validated_files(&params.files)?;
    let stems = validated_stems(&params.stems)?;

    let request = serde_json::json!({
        "id": ctx.job_id(),
        "op": "stems",
        "files": files.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
        "stems": stems,
    });

    match engine::run_task(ctx, request, ctx.job_id()).await {
        Ok(Outcome::Ok { path, message, .. }) => {
            let dir = path.ok_or_else(|| {
                JobError::Failed("Движок не вернул папку со стемами.".to_owned())
            })?;
            ctx.progress(100);
            ctx.status(message);
            Ok(dir)
        }
        Ok(Outcome::Canceled) => Err(JobError::Cancelled),
        Ok(Outcome::Failed(message)) => Err(JobError::Failed(message)),
        Err(JobError::Cancelled) => Err(JobError::Cancelled),
        Err(JobError::Failed(message)) => Err(JobError::Failed(message)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_audio_extensions_case_insensitively() {
        assert!(is_allowed_extension(Path::new("song.MP3")));
        assert!(is_allowed_extension(Path::new("track.flac")));
        assert!(!is_allowed_extension(Path::new("clip.mp4")));
        assert!(!is_allowed_extension(Path::new("notes.txt")));
        assert!(!is_allowed_extension(Path::new("no_extension")));
    }

    #[test]
    fn empty_selection_is_rejected() {
        let error = validated_files(&[]).expect_err("пустой список");
        assert!(error.to_string().contains("Выберите файлы"));
    }

    #[test]
    fn empty_stem_selection_is_rejected() {
        let error = validated_stems(&[]).expect_err("пустой список");
        assert!(error.to_string().contains("хотя бы один стем"));
    }

    #[test]
    fn unknown_stem_is_rejected() {
        let error = validated_stems(&["vocals".to_owned(), "piano".to_owned()])
            .expect_err("неизвестный стем");
        assert!(error.to_string().contains("piano"));
    }

    #[test]
    fn stems_are_deduplicated_and_ordered() {
        let stems = validated_stems(&[
            "other".to_owned(),
            "VOCALS".to_owned(),
            "vocals".to_owned(),
        ])
        .expect("выбор стемов");
        assert_eq!(stems, ["vocals", "other"]);
    }
}
