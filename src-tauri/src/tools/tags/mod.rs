//! Теги аудиофайлов: чтение и запись метаданных.
//!
//! Файлы разбирает Python-движок (`utils/tags.py` на mutagen): формат
//! определяется по самому файлу, поэтому mp3, flac, ogg, m4a и wav пишутся
//! без отдельных веток в Rust. Здесь — проверка очереди и параметры задания.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::jobs::{JobContext, JobError, JobOutcome};
use crate::tools::engine;

/// Расширения, которые принимает вкладка.
pub const ALLOWED_EXTENSIONS: [&str; 6] = ["mp3", "wav", "flac", "aac", "ogg", "m4a"];

// ---------------------------------------------------------------------------
// Типы
// ---------------------------------------------------------------------------

/// Параметры чтения тегов: очередь файлов и значения формы до чтения —
/// движок возвращает поля, которые у всех файлов совпадают, и UI обновляет
/// только их, не стирая то, что пользователь успел ввести.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TagsReadParams {
    pub files: Vec<String>,
    #[serde(default)]
    pub fields: TagFields,
}

/// Теги одного файла. Пустая строка — тега нет.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TagRow {
    pub file: String,
    pub name: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_artist: String,
    pub date: String,
    pub genre: String,
    pub track: Option<u32>,
    pub error: Option<String>,
}

/// Значения формы: пустая строка — «не трогать», строка из пробелов — удалить.
///
/// `track` тоже строка: форму нельзя заставить прислать отдельный маркер
/// удаления, а пробел — то, что пользователь и так вводит.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TagFields {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub album: String,
    #[serde(default)]
    pub album_artist: String,
    #[serde(default)]
    pub date: String,
    #[serde(default)]
    pub genre: String,
    #[serde(default)]
    pub track: String,
}

/// Параметры записи: одни поля на всю очередь.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TagsWriteParams {
    pub files: Vec<String>,
    pub fields: TagFields,
}

// ---------------------------------------------------------------------------
// Проверки
// ---------------------------------------------------------------------------

/// Поддерживается ли расширение файла.
pub fn is_allowed_extension(path: &str) -> bool {
    let extension = PathBuf::from(path);
    extension
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| ALLOWED_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

/// Отбирает существующие файлы с поддерживаемым расширением.
pub fn validated_files(files: &[String]) -> Result<Vec<String>, String> {
    if files.is_empty() {
        return Err("Выберите аудиофайлы.".to_owned());
    }
    let accepted: Vec<String> = files
        .iter()
        .filter(|raw| PathBuf::from(raw).is_file() && is_allowed_extension(raw))
        .cloned()
        .collect();
    if accepted.is_empty() {
        return Err("Среди выбранных нет аудиофайлов с поддерживаемым форматом.".to_owned());
    }
    if accepted.len() != files.len() {
        log::warn!("теги: пропущено файлов: {}", files.len() - accepted.len());
    }
    Ok(accepted)
}

/// Открывает задание чтения тегов.
pub async fn read_job(ctx: &JobContext, params: TagsReadParams) -> JobOutcome {
    let files = match validated_files(&params.files) {
        Ok(files) => files,
        Err(message) => return JobOutcome::failed(message),
    };
    // Движок возвращает только общие поля очереди; форма достраивается из них,
    // а остальное остаётся тем, что пользователь уже ввёл или увидел.
    let request = serde_json::json!({
        "id": ctx.job_id(),
        "op": "tags-shared",
        "files": files,
        "fields": params.fields,
    });
    finish(ctx, request).await
}

/// Открывает задание записи тегов.
pub async fn write_job(ctx: &JobContext, params: TagsWriteParams) -> JobOutcome {
    let files = match validated_files(&params.files) {
        Ok(files) => files,
        Err(message) => return JobOutcome::failed(message),
    };
    let request = serde_json::json!({
        "id": ctx.job_id(),
        "op": "tags-write",
        "files": files,
        "fields": params.fields,
    });
    finish(ctx, request).await
}

async fn finish(ctx: &JobContext, request: serde_json::Value) -> JobOutcome {
    match engine::run_task(ctx, request, ctx.job_id()).await {
        Ok(engine::Outcome::Ok { message, .. }) => JobOutcome::ok(message),
        Ok(engine::Outcome::Canceled) => JobOutcome::Canceled,
        Ok(engine::Outcome::Failed(message)) => JobOutcome::failed(message),
        Err(JobError::Cancelled) => JobOutcome::Canceled,
        Err(JobError::Failed(message)) => JobOutcome::failed(message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_audio_extensions_only() {
        assert!(is_allowed_extension("C:/music/song.MP3"));
        assert!(is_allowed_extension("video.m4a"));
        assert!(!is_allowed_extension("clip.mp4"));
        assert!(!is_allowed_extension("notes.txt"));
    }

    #[test]
    fn empty_selection_is_rejected() {
        assert!(validated_files(&[]).is_err());
        assert!(validated_files(&["C:/nope/song.mp3".to_owned()]).is_err());
    }
}
