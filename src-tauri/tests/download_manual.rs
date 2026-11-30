//! Ручная проверка скачивания: один файл в выбранное место.
//!
//! Запуск:
//! `cargo test --manifest-path src-tauri/Cargo.toml download_manual -- --ignored --nocapture`

use std::path::PathBuf;
use std::time::Instant;

use music_tools_lib::jobs::{JobContext, JobOutcome};
use music_tools_lib::tools::download::{run_job, DownloadFormat, DownloadParams};

fn fetch(runtime: &tokio::runtime::Runtime, format: DownloadFormat, quality: &str, destination: PathBuf) -> (u64, f64) {
    let url = std::env::var("MUSIC_TOOLS_TEST_URL")
        .unwrap_or_else(|_| "https://vkvideo.ru/video-147845620_456248107?t=5m37s".to_owned());
    runtime.block_on(async move {
        let (tx, _rx) = tokio::sync::broadcast::channel(256);
        let ctx = JobContext::for_test("download", tx);
        let started = Instant::now();
        let outcome = run_job(
            &ctx,
            DownloadParams {
                url,
                format,
                quality: quality.to_owned(),
                destination: Some(destination.display().to_string()),
            },
        )
        .await;
        let elapsed = started.elapsed().as_secs_f64();
        match outcome {
            JobOutcome::Ok { path, .. } => {
                let path = path.expect("путь результата");
                let size = std::fs::metadata(&path).expect("файл существует").len();
                println!("{}: {path} ({size} байт) за {elapsed:.1} с", format.code());
                (size, elapsed)
            }
            other => panic!("{format:?} не скачалось: {other:?}"),
        }
    })
}

#[test]
#[ignore = "обращается к сети, скачивает видео целиком"]
fn download_manual_to_destination() {
    let dir = std::env::temp_dir().join("music_tools_manual_check");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("каталог");

    // Один runtime на оба файла: встроенный Python живёт в нём, а stdin
    // процесса привязан к runtime, который его запустил.
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let (mp3_size, mp3_time) =
        fetch(&runtime, DownloadFormat::Mp3, "320kbps", dir.join("song.mp3"));
    let (mp4_size, mp4_time) =
        fetch(&runtime, DownloadFormat::Mp4, "720p", dir.join("video.mp4"));

    println!("mp3 {mp3_size} байт за {mp3_time:.1} с, mp4 {mp4_size} байт за {mp4_time:.1} с");
    for name in ["song.mp3", "video.mp4"] {
        let path = dir.join(name);
        assert!(path.is_file(), "нет файла {}", path.display());
        println!("  {name}: {} байт", std::fs::metadata(&path).expect("meta").len());
    }

    assert!(mp3_size > 10_000, "mp3 слишком мал");
    assert!(mp4_size > 100_000, "mp4 слишком мал");

    // Как в приложении: движок завершается перед выходом, иначе процесс
    // теста не отпускает дочерний Python.
    runtime.block_on(music_tools_lib::tools::engine::shutdown());
}
