//! Ручная проверка анализа на реальном файле.
//!
//! Запуск:
//! `cargo test --manifest-path src-tauri/Cargo.toml analysis_manual -- --ignored --nocapture`
//! Файл задаётся `MUSIC_TOOLS_TEST_FILE`; по умолчанию — mp3 из ручного
//! теста скачивания.

use std::path::Path;

use music_tools_lib::jobs::{JobContext, JobEvent, JobOutcome};
use music_tools_lib::tools::analysis::{run_job, AnalysisParams};

#[test]
#[ignore = "нужен реальный медиафайл"]
fn analysis_manual() {
    let path = std::env::var("MUSIC_TOOLS_TEST_FILE").unwrap_or_else(|_| {
        std::env::temp_dir()
            .join("music_tools_manual_check")
            .join("song.mp3")
            .display()
            .to_string()
    });
    assert!(Path::new(&path).is_file(), "нет файла {path}");

    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let (tx, mut rx) = tokio::sync::broadcast::channel(64);
    let outcome = runtime.block_on(async {
        let ctx = JobContext::for_test("analysis", tx);
        run_job(&ctx, AnalysisParams { files: vec![path.clone()] }).await
    });
    runtime.shutdown_background();

    let mut bpm = None;
    let mut key = None;
    while let Ok(envelope) = rx.try_recv() {
        if let JobEvent::Data { data } = envelope.event {
            println!("{}", serde_json::to_string(&data).expect("json"));
            bpm = data["bpm"].as_f64();
            key = data["key"].as_str().map(str::to_owned);
        }
    }

    match outcome {
        JobOutcome::Ok { message, .. } => println!("{message}"),
        other => panic!("анализ не удался: {other:?}"),
    }
    let bpm = bpm.expect("bpm найден");
    let key = key.expect("тональность найдена");
    assert!((40.0..=220.0).contains(&bpm), "неправдоподобный bpm {bpm}");
    assert!(!key.is_empty(), "пустая тональность");
}
