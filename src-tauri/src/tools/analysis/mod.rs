//! Анализ медиафайлов: темп и тональность.
//!
//! Считает Essentia — официальная Windows-сборка music extractor. Она встроена
//! в exe и распаковывается при первом запуске, поэтому автообновление одного
//! exe продолжает работать. Запускает её Python-движок (`utils/sidecar.py`),
//! как и остальные звуковые инструменты.

use std::io::Cursor;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::jobs::{JobContext, JobError, JobOutcome};
use crate::tools::engine;

/// Официальная сборка Essentia 2.1 beta2 для Windows (32-бит, ~20 МБ).
///
/// В exe лежит сжатой (xz, ~3.6 МБ): обновление скачивает один файл, и его
/// размер важен для медленных каналов. Распаковка — один раз при первом анализе.
const EXTRACTOR_XZ: &[u8] =
    include_bytes!("../../../essentia/streaming_extractor_music.exe.xz");

/// Размер распакованного экстрактора — проверка целостности после xz.
const EXTRACTOR_SIZE: usize = 20_701_667;

/// Версия встроенной сборки: по ней решается, распаковывать ли exe заново.
const EXTRACTOR_BUILD: &str = "2.1_beta2-1-ge3940c0";

/// Параметры задания из IPC.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnalysisParams {
    pub files: Vec<String>,
}

/// Выполняет задание анализа.
pub async fn run_job(ctx: &JobContext, params: AnalysisParams) -> JobOutcome {
    if params.files.is_empty() {
        return JobOutcome::failed("Выберите файлы для анализа.");
    }
    let extractor = match extractor_path() {
        Ok(path) => path,
        Err(message) => return JobOutcome::failed(message),
    };

    let request = serde_json::json!({
        "id": ctx.job_id(),
        "op": "analysis",
        "files": params.files,
        "extractor": extractor.display().to_string(),
    });

    match engine::run_task(ctx, request, ctx.job_id()).await {
        Ok(engine::Outcome::Ok { message, .. }) => JobOutcome::ok(message),
        Ok(engine::Outcome::Canceled) => JobOutcome::Canceled,
        Ok(engine::Outcome::Failed(message)) => JobOutcome::failed(message),
        Err(JobError::Cancelled) => JobOutcome::Canceled,
        Err(JobError::Failed(message)) => JobOutcome::failed(message),
    }
}

/// Распаковывает встроенный экстрактор в `%LOCALAPPDATA%\MusicTools\bin`.
///
/// Размер и маркер версии — единственная проверка: содержимое задано при
/// сборке, а запись идёт заново, если файл обрезан или остался от прерванной
/// записи. Потоковый стиль воспроизведения зависит от имени файла, поэтому
/// расширение сохраняем — движок запускает копию с именем `.exe`.
fn extractor_path() -> Result<PathBuf, String> {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let dir = base.join("MusicTools").join("bin");
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("не удалось создать каталог для Essentia: {e}"))?;

    let path = dir.join("essentia_extractor.exe");
    let marker = dir.join("essentia_extractor.version");
    let current = std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
    let build = std::fs::read_to_string(&marker).unwrap_or_default();
    if current != EXTRACTOR_SIZE as u64 || build.trim() != EXTRACTOR_BUILD {
        let bytes = extractor_bytes()?;
        let temp = path.with_extension("exe.tmp");
        std::fs::write(&temp, &bytes)
            .map_err(|e| format!("не удалось распаковать Essentia: {e}"))?;
        std::fs::rename(&temp, &path)
            .map_err(|e| format!("не удалось распаковать Essentia: {e}"))?;
        std::fs::write(&marker, EXTRACTOR_BUILD)
            .map_err(|e| format!("не удалось записать версию Essentia: {e}"))?;
        log::info!("Essentia распакована: {}", path.display());
    }
    Ok(path)
}

/// Распаковывает xz во встроенный exe и проверяет размер.
fn extractor_bytes() -> Result<Vec<u8>, String> {
    let mut bytes = Vec::with_capacity(EXTRACTOR_SIZE);
    lzma_rs::xz_decompress(&mut Cursor::new(EXTRACTOR_XZ), &mut bytes)
        .map_err(|e| format!("не удалось распаковать Essentia: {e}"))?;
    if bytes.len() != EXTRACTOR_SIZE {
        return Err(format!(
            "Essentia распакована неверно: {} байт вместо {EXTRACTOR_SIZE}",
            bytes.len()
        ));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_extractor_decompresses() {
        assert!(EXTRACTOR_XZ.len() > 1_000_000, "Essentia не встроена в exe");
        let bytes = extractor_bytes().expect("xz Essentia повреждён");
        assert_eq!(bytes.len(), EXTRACTOR_SIZE);
    }

    #[tokio::test]
    async fn empty_file_list_is_rejected() {
        let (tx, _rx) = tokio::sync::broadcast::channel(8);
        let ctx = JobContext::for_test("analysis", tx);
        let outcome = run_job(&ctx, AnalysisParams { files: Vec::new() }).await;
        assert!(matches!(outcome, JobOutcome::Failed { .. }));
    }
}
