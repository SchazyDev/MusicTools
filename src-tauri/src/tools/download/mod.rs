//! Задание скачивания: предпросмотр, форматы mp4/mp3/wav, сохранение.
//!
//! Сама загрузка и извлечение звука выполняются Python-движком
//! ([`crate::tools::engine`]) — это код `core/downloader.py` из PyQt-версии.
//! Здесь остаются проверки параметров, модель качества для интерфейса и
//! преобразование событий движка в события задания.

use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::jobs::{JobContext, JobError, JobOutcome, JobResult};
use crate::tools::engine::{self, Outcome, PreviewData};

/// Минимальная высота кадра для списка разрешений (как в Python).
const MIN_HEIGHT: u32 = 144;

/// Разрешения, предлагаемые без предпросмотра.
pub const FALLBACK_HEIGHTS: [u32; 4] = [1080, 720, 480, 360];

/// Битрейты mp3 в кбит/с — порядок как в `ui/download_tab.py`.
pub const MP3_BITRATES: [u32; 14] = [320, 256, 224, 192, 160, 128, 112, 96, 80, 64, 56, 48, 40, 32];

/// Разрядность wav.
pub const WAV_DEPTHS: [u32; 3] = [16, 24, 32];

/// Сколько секунд ждать предпросмотр.
pub const PREVIEW_TIMEOUT: Duration = engine::PREVIEW_TIMEOUT;

// ---------------------------------------------------------------------------
// Типы
// ---------------------------------------------------------------------------

/// Формат результата.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DownloadFormat {
    Mp4,
    Mp3,
    Wav,
}

impl DownloadFormat {
    pub fn code(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Mp3 => "mp3",
            Self::Wav => "wav",
        }
    }
}

/// Параметры задания из IPC.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadParams {
    pub url: String,
    pub format: DownloadFormat,
    /// `"1080p"`-стиль для mp4, `"320kbps"`..`"32kbps"` для mp3,
    /// `"16bit"|"24bit"|"32bit"` для wav.
    pub quality: String,
}

/// Данные предпросмотра.
pub type PreviewInfo = PreviewData;

/// Итог задания: путь и размер файла.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DownloadResult {
    pub path: String,
    pub size_bytes: u64,
}

// ---------------------------------------------------------------------------
// Разбор качества
// ---------------------------------------------------------------------------

/// Разбирает `"1080p"` в число; принимает и голое `"1080"`.
pub fn parse_video_quality(quality: &str) -> Option<u32> {
    let raw = quality.trim();
    let digits = raw.strip_suffix(['p', 'P']).unwrap_or(raw);
    let height: u32 = digits.parse().ok()?;
    (height >= MIN_HEIGHT && height <= 4320).then_some(height)
}

/// Битрейт mp3 из `"320kbps"` (допускается `"320"`); только из списка Python.
pub fn parse_audio_bitrate(quality: &str) -> Option<u32> {
    let raw = quality.trim().to_ascii_lowercase();
    let digits = raw.strip_suffix("kbps").unwrap_or(&raw);
    let bitrate: u32 = digits.parse().ok()?;
    MP3_BITRATES.contains(&bitrate).then_some(bitrate)
}

/// Разрядность wav из `"24bit"` (допускается `"24"`).
pub fn parse_bit_depth(quality: &str) -> Option<u32> {
    let raw = quality.trim().to_ascii_lowercase();
    let digits = raw.strip_suffix("bit").unwrap_or(&raw);
    let depth: u32 = digits.parse().ok()?;
    WAV_DEPTHS.contains(&depth).then_some(depth)
}

/// Проверяет, что строка похожа на URL (схема + хост, без пробелов).
pub fn validate_url(url: &str) -> JobResult<&str> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Err(JobError::Failed("Введите URL.".to_owned()));
    }
    let has_scheme = trimmed.starts_with("http://") || trimmed.starts_with("https://");
    if !has_scheme || trimmed.contains(char::is_whitespace) || trimmed.len() < 12 {
        return Err(JobError::Failed(format!("Некорректный URL: {trimmed}")));
    }
    Ok(trimmed)
}

/// Проверяет качество под формат; возвращает нормализованное значение
/// в том виде, в каком его принимает движок.
pub fn normalize_quality(format: DownloadFormat, quality: &str) -> JobResult<String> {
    let raw = quality.trim();
    match format {
        DownloadFormat::Mp4 => parse_video_quality(raw)
            .map(|h| format!("{h}p"))
            .ok_or_else(|| JobError::Failed(format!("Выберите разрешение: {raw}"))),
        DownloadFormat::Mp3 => parse_audio_bitrate(raw)
            .map(|b| format!("{b}kbps"))
            .ok_or_else(|| JobError::Failed(format!("Выберите битрейт: {raw}"))),
        DownloadFormat::Wav => parse_bit_depth(raw)
            .map(|d| format!("{d}bit"))
            .ok_or_else(|| JobError::Failed(format!("Выберите разрядность: {raw}"))),
    }
}

/// Убирает символы, запрещённые в именах Windows.
pub fn sanitize_file_stem(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if (c as u32) < 0x20 => '_',
            c => c,
        })
        .collect();
    while out.ends_with(' ') || out.ends_with('.') {
        out.pop();
    }
    if out.trim().is_empty() {
        "download".to_owned()
    } else {
        out
    }
}

/// `name (1).ext`, `name (2).ext`, … — вариант, которого ещё нет на диске.
fn collision_free(dir: &Path, stem: &str, ext: &str) -> std::path::PathBuf {
    let mut candidate = dir.join(format!("{stem}.{ext}"));
    let mut counter = 1u32;
    while candidate.exists() {
        candidate = dir.join(format!("{stem} ({counter}).{ext}"));
        counter += 1;
    }
    candidate
}

/// Разрешает имя сохранения в каталоге `dir` безопасно и без коллизий.
/// Возвращает целевой путь и итоговое имя.
pub fn resolve_save_target(
    dir: &Path,
    requested: &str,
    fallback_stem: &str,
    fallback_ext: &str,
) -> (std::path::PathBuf, String) {
    let requested_name = Path::new(requested)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(fallback_stem);

    let (stem, ext) = match requested_name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (sanitize_file_stem(s), sanitize_extension(e)),
        _ => (sanitize_file_stem(requested_name), fallback_ext.to_owned()),
    };

    let path = collision_free(dir, &stem, &ext);
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or(&stem).to_owned();
    (path, name)
}

fn sanitize_extension(ext: &str) -> String {
    let cleaned: String = ext
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(10)
        .collect::<String>()
        .to_ascii_lowercase();
    if cleaned.is_empty() {
        "mp4".to_owned()
    } else {
        cleaned
    }
}

/// Имя файла по умолчанию (для диалога сохранения).
pub fn default_file_name(stem: &str, ext: &str) -> String {
    format!("{}.{ext}", sanitize_file_stem(stem))
}

/// Высоты для интерфейса: только из списка, по убыванию, без повторов.
pub fn heights_for_ui(heights: &[u32]) -> Vec<u32> {
    let mut set: BTreeSet<u32> = heights.iter().copied().filter(|h| *h >= MIN_HEIGHT).collect();
    if set.is_empty() {
        return FALLBACK_HEIGHTS.to_vec();
    }
    std::mem::take(&mut set).into_iter().rev().collect()
}

// ---------------------------------------------------------------------------
// Предпросмотр
// ---------------------------------------------------------------------------

/// Загружает предпросмотр через Python-движок.
pub async fn preview(url: &str) -> JobResult<PreviewInfo> {
    let url = validate_url(url)?;
    engine::preview(url).await
}

// ---------------------------------------------------------------------------
// Задание
// ---------------------------------------------------------------------------

/// Выполняет задание скачивания.
pub async fn run_job(ctx: &JobContext, params: DownloadParams) -> JobOutcome {
    match execute(ctx, &params).await {
        Ok(result) => JobOutcome::ok_with_path(
            format!("Файл скачан: {} ({} байт)", result.path, result.size_bytes),
            result.path,
        ),
        Err(JobError::Cancelled) => JobOutcome::Canceled,
        Err(JobError::Failed(message)) => JobOutcome::failed(message),
    }
}

async fn execute(ctx: &JobContext, params: &DownloadParams) -> JobResult<DownloadResult> {
    let url = validate_url(&params.url)?.to_owned();
    let quality = normalize_quality(params.format, &params.quality)?;

    // Результат пишется во временный каталог: место пользователь выберет
    // после успешного скачивания.
    let temp_dir = crate::tools::save::job_dir("download")?;
    let target = temp_dir.join(format!("result.{}", params.format.code()));

    let request = serde_json::json!({
        "id": ctx.job_id(),
        "op": "download",
        "url": url,
        "format": params.format.code(),
        "quality": quality,
        "destination": target.display().to_string(),
    });

    let outcome = engine::run_task(ctx, request, ctx.job_id(), true).await;

    if !matches!(outcome, Ok(Outcome::Ok { .. })) {
        crate::tools::save::cleanup_dir(&temp_dir);
    }

    match outcome {
        Ok(Outcome::Ok { path, size, message }) => {
            let path = path.ok_or_else(|| {
                JobError::Failed("Движок не передал путь к готовому файлу.".to_owned())
            })?;
            ctx.progress(100);
            ctx.status(message);
            Ok(DownloadResult { path, size_bytes: size.unwrap_or(0) })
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
    fn parses_video_quality() {
        assert_eq!(parse_video_quality("1080p"), Some(1080));
        assert_eq!(parse_video_quality("720"), Some(720));
        assert_eq!(parse_video_quality("100p"), None);
        assert_eq!(parse_video_quality("abc"), None);
    }

    #[test]
    fn parses_audio_bitrate_and_depth() {
        assert_eq!(parse_audio_bitrate("320kbps"), Some(320));
        assert_eq!(parse_audio_bitrate("999"), None);
        assert_eq!(parse_bit_depth("24bit"), Some(24));
        assert_eq!(parse_bit_depth("12bit"), None);
    }

    #[test]
    fn normalizes_quality_for_engine() {
        assert_eq!(normalize_quality(DownloadFormat::Mp4, "720p").unwrap(), "720p");
        assert_eq!(normalize_quality(DownloadFormat::Mp3, "192").unwrap(), "192kbps");
        assert_eq!(normalize_quality(DownloadFormat::Wav, "16").unwrap(), "16bit");
    }

    #[test]
    fn validates_url() {
        assert!(validate_url("https://vkvideo.ru/video-1_2").is_ok());
        assert!(validate_url("vkvideo.ru/video").is_err());
        assert!(validate_url("").is_err());
    }

    #[test]
    fn heights_fall_back_and_sort() {
        assert_eq!(heights_for_ui(&[]), FALLBACK_HEIGHTS.to_vec());
        assert_eq!(heights_for_ui(&[720, 1080, 720, 240]), vec![1080, 720, 240]);
    }

    #[test]
    fn sanitizes_file_names() {
        assert_eq!(sanitize_file_stem(r#"a/b:c*d?. "#), "a_b_c_d_");
        assert_eq!(default_file_name("Трек", "mp3"), "Трек.mp3");
    }
}
