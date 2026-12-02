//! Анализ медиафайлов: темп (BPM) и тональность.
//!
//! В отличие от скачивания и конвертации, анализ не обращается к Python:
//! звук декодируется `ffmpeg`, а темп и тональность считаются в Rust
//! ([`dsp`]). Поэтому новая зависимость не увеличивает установку на сотни
//! мегабайт и работает после автообновления одного exe.

pub mod dsp;

use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde::{Deserialize, Serialize};
use tokio::io::AsyncReadExt;

use crate::jobs::{JobContext, JobError, JobOutcome, JobResult};
use crate::tools::sidecar::{self, ResolvedSidecar, SidecarName};

/// Больше десяти минут не анализируем: темп и тональность дальше не меняются,
/// а память и время растут линейно.
pub const MAX_ANALYSIS_SECONDS: u32 = 600;

/// Параметры задания из IPC.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnalysisParams {
    pub files: Vec<String>,
}

/// Результат одного файла; приходит в событии `data`.
#[derive(Debug, Clone, Serialize)]
pub struct AnalysisResult {
    pub file: String,
    pub name: String,
    /// `None`, если темп не удалось определить (тишина, речь, короткий файл).
    pub bpm: Option<f32>,
    pub key: Option<String>,
    pub camelot: Option<String>,
    pub error: Option<String>,
}

/// Выполняет задание анализа.
pub async fn run_job(ctx: &JobContext, params: AnalysisParams) -> JobOutcome {
    match execute(ctx, &params).await {
        Ok((analyzed, failed)) => {
            let mut message = format!("Проанализировано файлов: {analyzed}");
            if failed > 0 {
                message.push_str(&format!(", с ошибками: {failed}"));
            }
            JobOutcome::ok(message)
        }
        Err(JobError::Cancelled) => JobOutcome::Canceled,
        Err(JobError::Failed(message)) => JobOutcome::failed(message),
    }
}

async fn execute(ctx: &JobContext, params: &AnalysisParams) -> JobResult<(usize, usize)> {
    if params.files.is_empty() {
        return Err(JobError::Failed("Выберите файлы для анализа.".to_owned()));
    }
    let ffmpeg = sidecar::resolve(SidecarName::Ffmpeg)
        .map_err(|e| JobError::Failed(format!("ffmpeg не найден: {e}")))?;

    let total = params.files.len();
    let mut analyzed = 0usize;
    let mut failures: Vec<String> = Vec::new();

    for (index, raw) in params.files.iter().enumerate() {
        ctx.check_cancel()?;
        let path = PathBuf::from(raw);
        let name = path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or(raw)
            .to_owned();
        let base = |part: f32| {
            (((index as f32 + part) / total as f32) * 100.0).min(99.0) as u8
        };

        ctx.status(format!("Анализ файла {}/{}: {name}", index + 1, total));
        ctx.progress(base(0.0));

        let result = match decode(ctx, &ffmpeg, &path).await {
            Ok(samples) => {
                ctx.progress(base(0.4));
                let bpm = dsp::detect_bpm(&samples);
                ctx.check_cancel()?;
                ctx.progress(base(0.7));
                let key = dsp::detect_key(&samples);
                AnalysisResult {
                    file: raw.clone(),
                    name: name.clone(),
                    bpm,
                    key: key.as_ref().map(|found| found.name.clone()),
                    camelot: key.map(|found| found.camelot),
                    error: None,
                }
            }
            Err(JobError::Cancelled) => return Err(JobError::Cancelled),
            Err(JobError::Failed(message)) => AnalysisResult {
                file: raw.clone(),
                name: name.clone(),
                bpm: None,
                key: None,
                camelot: None,
                error: Some(message),
            },
        };

        if result.error.is_none() {
            analyzed += 1;
        } else if let Some(error) = &result.error {
            failures.push(format!("{name}: {error}"));
        }
        ctx.data(serde_json::to_value(&result).unwrap_or_default());
    }

    if analyzed == 0 {
        return Err(JobError::Failed(if failures.is_empty() {
            "Не удалось проанализировать файлы.".to_owned()
        } else {
            failures.join("\n")
        }));
    }
    ctx.progress(100);
    Ok((analyzed, failures.len()))
}

/// Декодирует файл в моно PCM с частотой [`dsp::SAMPLE_RATE`].
async fn decode(
    ctx: &JobContext,
    ffmpeg: &ResolvedSidecar,
    path: &Path,
) -> JobResult<Vec<f32>> {
    let mut command = ffmpeg.command();
    command = command
        .arg("-nostdin")
        .arg("-v")
        .arg("error")
        .arg("-t")
        .arg(MAX_ANALYSIS_SECONDS.to_string())
        .arg("-i")
        .arg(path.to_string_lossy().into_owned())
        .arg("-f")
        .arg("s16le")
        .arg("-ac")
        .arg("1")
        .arg("-ar")
        .arg(dsp::SAMPLE_RATE.to_string())
        .arg("-");

    let mut child = command
        .build()
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| JobError::Failed(format!("не удалось запустить ffmpeg: {e}")))?;

    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| JobError::Failed("нет вывода ffmpeg".to_owned()))?;
    let mut stderr = child
        .stderr
        .take()
        .ok_or_else(|| JobError::Failed("нет вывода ошибок ffmpeg".to_owned()))?;
    let stderr_task = tokio::spawn(async move {
        let mut data = Vec::new();
        let _ = stderr.read_to_end(&mut data).await;
        String::from_utf8_lossy(&data).into_owned()
    });

    let mut buffer = vec![0u8; 64 * 1024];
    let mut samples: Vec<f32> = Vec::new();
    let mut pending: Option<u8> = None;
    loop {
        if ctx.is_cancelled() {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err(JobError::Cancelled);
        }
        let read = match stdout.read(&mut buffer).await {
            Ok(0) => break,
            Ok(read) => read,
            Err(e) => {
                let _ = child.kill().await;
                return Err(JobError::Failed(format!("ошибка чтения звука: {e}")));
            }
        };
        let chunk = &buffer[..read];
        let mut index = 0;
        if let Some(high) = pending.take() {
            samples.push(i16::from_le_bytes([high, chunk[0]]) as f32 / 32768.0);
            index = 1;
        }
        while index + 1 < read {
            samples.push(
                i16::from_le_bytes([chunk[index], chunk[index + 1]]) as f32 / 32768.0,
            );
            index += 2;
        }
        if index < read {
            pending = Some(chunk[index]);
        }
    }

    let status = child
        .wait()
        .await
        .map_err(|e| JobError::Failed(format!("ffmpeg не завершился: {e}")))?;
    let stderr_text = stderr_task.await.unwrap_or_default();
    if !status.success() {
        let detail = stderr_text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .last()
            .map(|line| line.trim())
            .unwrap_or("ffmpeg завершился с ошибкой");
        let detail: String = detail.chars().take(300).collect();
        return Err(JobError::Failed(format!("ffmpeg не смог прочитать файл: {detail}")));
    }
    if samples.is_empty() {
        return Err(JobError::Failed("в файле нет звуковой дорожки".to_owned()));
    }
    Ok(samples)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn result_serializes_without_values_as_null() {
        let result = AnalysisResult {
            file: "C:\\music\\song.mp3".to_owned(),
            name: "song.mp3".to_owned(),
            bpm: None,
            key: None,
            camelot: None,
            error: Some("нет звука".to_owned()),
        };
        let json = serde_json::to_value(result).expect("сериализация");
        assert!(json["bpm"].is_null());
        assert_eq!(json["error"], "нет звука");
    }

    #[tokio::test]
    async fn empty_file_list_is_rejected() {
        let (tx, _rx) = tokio::sync::broadcast::channel(8);
        let ctx = JobContext::for_test("analysis", tx);
        let outcome = run_job(&ctx, AnalysisParams { files: Vec::new() }).await;
        assert!(matches!(outcome, JobOutcome::Failed { .. }));
    }
}
