//! Разделение трека на стемы (Demucs, CPU).
//!
//! Модель, веса и сам Demucs лежат во встроенном Python. Rust проверяет
//! параметры, запускает операцию `stems` и возвращает папку с результатом.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::jobs::{JobContext, JobError, JobOutcome, JobResult};
use crate::tools::engine::{self, Outcome};

/// Расширения, которые принимает вкладка. Вход всё равно декодируется ffmpeg.
pub const ALLOWED_EXTENSIONS: [&str; 6] = ["mp3", "wav", "flac", "aac", "ogg", "m4a"];

/// Параметры задания из IPC.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StemsParams {
    pub files: Vec<String>,
    /// Существующая папка: стемы пишутся прямо в неё.
    pub destination: String,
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

/// Проверяет папку результата: она должна существовать.
pub fn validated_destination(raw: &str) -> JobResult<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(JobError::Failed("Выберите папку для стемов.".to_owned()));
    }
    let path = PathBuf::from(trimmed);
    if !path.is_dir() {
        return Err(JobError::Failed(format!(
            "Папка для стемов не найдена: {}",
            path.display()
        )));
    }
    Ok(path)
}

/// Выполняет задание разделения.
pub async fn run_job(ctx: &JobContext, params: StemsParams) -> JobOutcome {
    match execute(ctx, &params).await {
        Ok(dir) => JobOutcome::ok_with_path(format!("Стемы сохранены: {dir}"), dir),
        Err(JobError::Cancelled) => JobOutcome::Canceled,
        Err(JobError::Failed(message)) => JobOutcome::failed(message),
    }
}

async fn execute(ctx: &JobContext, params: &StemsParams) -> JobResult<String> {
    let files = validated_files(&params.files)?;
    let destination = validated_destination(&params.destination)?;

    let request = serde_json::json!({
        "id": ctx.job_id(),
        "op": "stems",
        "files": files.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
        "destination": destination.display().to_string(),
    });

    match engine::run_task(ctx, request, ctx.job_id()).await {
        Ok(Outcome::Ok { path, message, .. }) => {
            let dir = path.unwrap_or_else(|| destination.display().to_string());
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
    fn missing_destination_is_rejected() {
        assert!(validated_destination("").is_err());
        assert!(validated_destination(r"C:\no\such\dir\for\stems").is_err());
    }
}
