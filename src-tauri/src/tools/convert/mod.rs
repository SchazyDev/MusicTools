//! Конвертация медиафайлов в mp3/wav/flac/ogg.
//!
//! Сама конвертация выполняется Python-движком ([`crate::tools::engine`]) —
//! это код `core/ffmpeg_utils.py` из PyQt-версии. Здесь остаются проверки
//! параметров, матрица качества для интерфейса и обработка результата.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::jobs::{JobContext, JobError, JobOutcome, JobResult};
use crate::tools::download::sanitize_file_stem;
use crate::tools::engine::{self, Outcome};

/// Расширения, которые принимает вкладка (как `ALLOWED_EXTENSIONS` в Python).
pub const ALLOWED_EXTENSIONS: [&str; 13] = [
    "mp4", "avi", "mkv", "mov", "flv", "wmv", "webm", "mp3", "wav", "flac", "aac", "ogg", "m4a",
];

/// Битрейты mp3 в кбит/с — порядок как в интерфейсе.
pub const MP3_BITRATES: [u32; 14] = [320, 256, 224, 192, 160, 128, 112, 96, 80, 64, 56, 48, 40, 32];

/// Битрейты ogg в кбит/с — порядок как в интерфейсе.
pub const OGG_BITRATES: [u32; 14] = [450, 350, 320, 256, 224, 192, 160, 128, 112, 96, 80, 64, 56, 48];

/// Разрядности wav в порядке интерфейса (сначала максимум).
pub const WAV_DEPTHS: [u32; 3] = [32, 24, 16];

/// Разрядности flac.
pub const FLAC_DEPTHS: [u32; 2] = [24, 16];

/// Уровни сжатия flac (0 — быстро, 12 — максимально).
pub const FLAC_COMPRESSION_LEVELS: u32 = 13;

// ---------------------------------------------------------------------------
// Типы
// ---------------------------------------------------------------------------

/// Выходной формат.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConvertFormat {
    Mp3,
    Wav,
    Flac,
    Ogg,
}

impl ConvertFormat {
    pub fn code(self) -> &'static str {
        match self {
            Self::Mp3 => "mp3",
            Self::Wav => "wav",
            Self::Flac => "flac",
            Self::Ogg => "ogg",
        }
    }
}

/// Параметры задания из IPC.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConvertParams {
    pub files: Vec<String>,
    pub format: ConvertFormat,
    /// `"320"` для mp3/ogg, `"24"` для wav, `"24:8"` для flac.
    pub quality: String,
    /// Куда сложить готовые файлы. Если не задано, они остаются во
    /// временном каталоге (тесты и отладочные запуски).
    #[serde(default)]
    pub destination: Option<String>,
}

// ---------------------------------------------------------------------------
// Чистые функции
// ---------------------------------------------------------------------------

/// Поддерживается ли расширение файла.
pub fn is_allowed_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| {
            let lower = e.to_ascii_lowercase();
            ALLOWED_EXTENSIONS.contains(&lower.as_str())
        })
        .unwrap_or(false)
}

/// Проверяет качество под формат; возвращает нормализованное значение.
pub fn normalize_quality(format: ConvertFormat, quality: &str) -> JobResult<String> {
    let raw = quality.trim();
    let valid = match format {
        ConvertFormat::Mp3 => parse_u32(raw).map(|v| MP3_BITRATES.contains(&v)).unwrap_or(false),
        ConvertFormat::Ogg => parse_u32(raw).map(|v| OGG_BITRATES.contains(&v)).unwrap_or(false),
        ConvertFormat::Wav => parse_u32(raw).map(|v| WAV_DEPTHS.contains(&v)).unwrap_or(false),
        ConvertFormat::Flac => is_valid_flac_quality(raw),
    };

    if valid {
        Ok(raw.to_owned())
    } else {
        Err(JobError::Failed(format!(
            "Недопустимое качество для {}: {raw}",
            format.code()
        )))
    }
}

fn parse_u32(raw: &str) -> Option<u32> {
    raw.parse::<u32>().ok()
}

fn is_valid_flac_quality(raw: &str) -> bool {
    let Some((depth, level)) = raw.split_once(':') else { return false };
    let Some(depth) = parse_u32(depth) else { return false };
    let Some(level) = parse_u32(level) else { return false };
    FLAC_DEPTHS.contains(&depth) && level < FLAC_COMPRESSION_LEVELS
}

/// Имя результата: исходное имя файла с новым расширением.
pub fn output_name(input: &Path, format: ConvertFormat) -> String {
    let stem = input.file_stem().and_then(|s| s.to_str()).unwrap_or("audio");
    format!("{}.{}", sanitize_file_stem(stem), format.code())
}

/// Отбирает существующие файлы с поддерживаемым расширением.
pub fn validated_files(files: &[String]) -> JobResult<Vec<PathBuf>> {
    if files.is_empty() {
        return Err(JobError::Failed("Выберите файлы для конвертации.".to_owned()));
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
            "Нет файлов для конвертации:\n{}",
            rejected.join("\n")
        )));
    }
    if !rejected.is_empty() {
        log::warn!("пропущены файлы: {}", rejected.join("; "));
    }
    Ok(accepted)
}

// ---------------------------------------------------------------------------
// Задание
// ---------------------------------------------------------------------------

/// Выполняет задание конвертации.
pub async fn run_job(ctx: &JobContext, params: ConvertParams) -> JobOutcome {
    match execute(ctx, &params).await {
        Ok(dir) => JobOutcome::ok_with_path(format!("Файлы сконвертированы: {dir}"), dir),
        Err(JobError::Cancelled) => JobOutcome::Canceled,
        Err(JobError::Failed(message)) => JobOutcome::failed(message),
    }
}

async fn execute(ctx: &JobContext, params: &ConvertParams) -> JobResult<String> {
    let files = validated_files(&params.files)?;
    let quality = normalize_quality(params.format, &params.quality)?;
    let destination = params
        .destination
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);

    if let Some(dir) = &destination {
        if !Path::new(dir).is_dir() {
            return Err(JobError::Failed(format!("Каталог не существует: {dir}")));
        }
    }

    let request = serde_json::json!({
        "id": ctx.job_id(),
        "op": "convert",
        "files": files.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
        "format": params.format.code(),
        "quality": quality,
        "destination": destination,
    });

    match engine::run_task(ctx, request, ctx.job_id(), true).await {
        Ok(Outcome::Ok { path, message, .. }) => {
            let dir = path.ok_or_else(|| {
                JobError::Failed("Движок не передал папку с готовыми файлами.".to_owned())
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
    fn accepts_known_extensions_case_insensitively() {
        assert!(is_allowed_extension(Path::new("song.MP3")));
        assert!(is_allowed_extension(Path::new("video.mkv")));
        assert!(!is_allowed_extension(Path::new("document.txt")));
        assert!(!is_allowed_extension(Path::new("no_extension")));
    }

    #[test]
    fn validates_quality_per_format() {
        assert_eq!(normalize_quality(ConvertFormat::Mp3, "320").expect("mp3"), "320");
        assert!(normalize_quality(ConvertFormat::Mp3, "300").is_err());
        assert!(normalize_quality(ConvertFormat::Ogg, "450").is_ok());
        assert!(normalize_quality(ConvertFormat::Ogg, "320").is_ok());
        assert!(normalize_quality(ConvertFormat::Wav, "16").is_ok());
        assert!(normalize_quality(ConvertFormat::Wav, "8").is_err());
        assert!(normalize_quality(ConvertFormat::Flac, "24:12").is_ok());
        assert!(normalize_quality(ConvertFormat::Flac, "24:13").is_err());
        assert!(normalize_quality(ConvertFormat::Flac, "32:0").is_err());
    }

    #[test]
    fn output_name_keeps_stem_and_changes_extension() {
        assert_eq!(
            output_name(Path::new("C:/music/My Song.flac"), ConvertFormat::Mp3),
            "My Song.mp3"
        );
        assert_eq!(
            output_name(Path::new("C:/music/weird:name?.wav"), ConvertFormat::Ogg),
            "weird_name_.ogg"
        );
    }

    #[test]
    fn empty_selection_is_rejected() {
        let error = validated_files(&[]).expect_err("пустой список");
        assert!(error.to_string().contains("Выберите файлы"));
    }
}
