//! Сохранение готовых файлов.
//!
//! Задание пишет результат во временный каталог, а место пользователь выбирает
//! после успешного завершения. Двинуть можно только файл из `%TEMP%` — путь,
//! пришедший из интерфейса, иначе мог бы указывать куда угодно.

use std::fs;
use std::path::{Path, PathBuf};

use crate::jobs::{JobError, JobResult};

/// Создаёт пустой временный каталог задания.
pub fn job_dir(prefix: &str) -> JobResult<PathBuf> {
    let base = std::env::temp_dir();
    for attempt in 0..100 {
        let name = if attempt == 0 {
            format!("music_tools_{prefix}")
        } else {
            format!("music_tools_{prefix}_{attempt}")
        };
        let dir = base.join(name);
        match fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(JobError::Failed(format!(
                    "не удалось создать временный каталог: {e}"
                )))
            }
        }
    }
    Err(JobError::Failed("не удалось создать временный каталог".to_owned()))
}

/// Удаляет временный каталог задания, если в нём ничего не осталось.
pub fn cleanup_dir(dir: &Path) {
    let _ = fs::remove_dir(dir);
}

/// Источник обязан лежать в `%TEMP%`: только такие пути можно переносить.
fn in_temp_dir(path: &Path) -> bool {
    let (Ok(temp), Ok(path)) = (fs::canonicalize(std::env::temp_dir()), fs::canonicalize(path))
    else {
        return false;
    };
    path.starts_with(temp)
}

/// Переносит готовый файл из временного каталога в выбранное место.
pub fn save_file(source: &str, destination: &str) -> JobResult<String> {
    let source = PathBuf::from(source.trim());
    let destination = PathBuf::from(destination.trim());
    if destination.as_os_str().is_empty() {
        return Err(JobError::Failed("Не указано место сохранения.".to_owned()));
    }
    if !source.is_file() || !in_temp_dir(&source) {
        return Err(JobError::Failed(
            "Файл задания не найден или лежит вне временного каталога.".to_owned(),
        ));
    }
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent).map_err(|e| {
            JobError::Failed(format!("не удалось создать каталог {}: {e}", parent.display()))
        })?;
    }
    // Диалог сохранения уже спросил про замену файла.
    if destination.exists() {
        // Могли выбрать сам временный файл: не удаляем источник.
        if fs::canonicalize(&destination).ok() == fs::canonicalize(&source).ok() {
            return Ok(destination.display().to_string());
        }
        fs::remove_file(&destination)
            .map_err(|e| JobError::Failed(format!("не удалось заменить файл: {e}")))?;
    }
    move_path(&source, &destination)?;
    if let Some(parent) = source.parent() {
        cleanup_dir(parent);
    }
    Ok(destination.display().to_string())
}

/// Переносит всё содержимое временного каталога в выбранную папку.
///
/// Подкаталоги (стемы одного трека) переносятся целиком; при совпадении имени
/// получают суффикс, как и файлы.
pub fn save_dir(source: &str, destination: &str) -> JobResult<String> {
    let source = PathBuf::from(source.trim());
    let destination = PathBuf::from(destination.trim());
    if destination.as_os_str().is_empty() {
        return Err(JobError::Failed("Не указана папка для сохранения.".to_owned()));
    }
    if !source.is_dir() || !in_temp_dir(&source) {
        return Err(JobError::Failed(
            "Папка задания не найдена или лежит вне временного каталога.".to_owned(),
        ));
    }
    fs::create_dir_all(&destination).map_err(|e| {
        JobError::Failed(format!("не удалось создать каталог {}: {e}", destination.display()))
    })?;

    let entries = fs::read_dir(&source)
        .map_err(|e| JobError::Failed(format!("не удалось прочитать {}: {e}", source.display())))?;
    for entry in entries {
        let entry = entry.map_err(|e| JobError::Failed(format!("не удалось прочитать файл: {e}")))?;
        let target = unique_path(&destination.join(entry.file_name()));
        move_path(&entry.path(), &target)?;
    }
    let _ = fs::remove_dir(&source);
    Ok(destination.display().to_string())
}

/// Перенос через переименование, с копированием на случай другого диска.
fn move_path(source: &Path, destination: &Path) -> JobResult<()> {
    if fs::rename(source, destination).is_ok() {
        return Ok(());
    }
    if source.is_dir() {
        return move_dir(source, destination);
    }
    fs::copy(source, destination)
        .map_err(|e| JobError::Failed(format!("не удалось сохранить файл: {e}")))?;
    fs::remove_file(source)
        .map_err(|e| JobError::Failed(format!("не удалось убрать временный файл: {e}")))?;
    Ok(())
}

/// Копирует каталог целиком и удаляет источник (перенос между дисками).
fn move_dir(source: &Path, destination: &Path) -> JobResult<()> {
    fs::create_dir_all(destination).map_err(|e| {
        JobError::Failed(format!("не удалось создать каталог {}: {e}", destination.display()))
    })?;
    let entries = fs::read_dir(source)
        .map_err(|e| JobError::Failed(format!("не удалось прочитать {}: {e}", source.display())))?;
    for entry in entries {
        let entry = entry.map_err(|e| JobError::Failed(format!("не удалось прочитать файл: {e}")))?;
        move_path(&entry.path(), &destination.join(entry.file_name()))?;
    }
    fs::remove_dir(source)
        .map_err(|e| JobError::Failed(format!("не удалось убрать временный каталог: {e}")))?;
    Ok(())
}

/// Не затирает существующий файл: `name (1).ext`.
fn unique_path(path: &Path) -> PathBuf {
    if !path.exists() {
        return path.to_owned();
    }
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("file");
    let extension = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    for counter in 1..1000 {
        let name = if extension.is_empty() {
            format!("{stem} ({counter})")
        } else {
            format!("{stem} ({counter}).{extension}")
        };
        let candidate = parent.join(name);
        if !candidate.exists() {
            return candidate;
        }
    }
    path.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_file(dir: &Path, name: &str) -> PathBuf {
        let path = dir.join(name);
        fs::write(&path, b"data").expect("файл");
        path
    }

    #[test]
    fn moves_file_out_of_temp_and_removes_job_dir() {
        let job = job_dir("save_test_file").expect("каталог");
        let source = temp_file(&job, "result.mp3");
        let destination = std::env::temp_dir().join("save_test_out").join("song.mp3");
        let _ = fs::remove_dir_all(destination.parent().unwrap());

        let saved = save_file(&source.display().to_string(), &destination.display().to_string())
            .expect("сохранение");

        assert_eq!(saved, destination.display().to_string());
        assert!(destination.is_file());
        assert!(!source.exists());
        assert!(!job.exists(), "пустой каталог задания должен исчезнуть");
        let _ = fs::remove_dir_all(destination.parent().unwrap());
    }

    #[test]
    fn keeps_file_when_destination_is_the_source() {
        let job = job_dir("save_test_same").expect("каталог");
        let source = temp_file(&job, "result.mp3");

        let saved = save_file(&source.display().to_string(), &source.display().to_string())
            .expect("сохранение");

        assert_eq!(saved, source.display().to_string());
        assert!(source.is_file(), "временный файл не должен удаляться");
        let _ = fs::remove_dir_all(&job);
    }

    #[test]
    fn refuses_sources_outside_temp() {
        let source = std::env::current_exe().expect("exe");
        let destination = std::env::temp_dir().join("save_test_forbidden.txt");

        let error = save_file(&source.display().to_string(), &destination.display().to_string());

        assert!(error.is_err());
        assert!(!destination.exists());
    }

    #[test]
    fn moves_directory_without_overwriting() {
        let job = job_dir("save_test_dir").expect("каталог");
        temp_file(&job, "song.mp3");
        let destination = std::env::temp_dir().join("save_test_dir_out");
        let _ = fs::remove_dir_all(&destination);
        fs::create_dir_all(&destination).expect("папка");
        temp_file(&destination, "song.mp3");

        let saved = save_dir(&job.display().to_string(), &destination.display().to_string())
            .expect("сохранение");

        assert_eq!(saved, destination.display().to_string());
        assert!(destination.join("song (1).mp3").is_file());
        assert!(!job.exists());
        let _ = fs::remove_dir_all(&destination);
    }

    #[test]
    fn moves_nested_stem_folders_without_overwriting() {
        let job = job_dir("save_test_stems").expect("каталог");
        let track = job.join("song");
        fs::create_dir_all(&track).expect("папка трека");
        temp_file(&track, "vocals.wav");
        temp_file(&track, "drums.wav");

        let destination = std::env::temp_dir().join("save_test_stems_out");
        let _ = fs::remove_dir_all(&destination);
        fs::create_dir_all(destination.join("song")).expect("чужая папка");
        temp_file(&destination.join("song"), "vocals.wav");

        save_dir(&job.display().to_string(), &destination.display().to_string())
            .expect("сохранение");

        assert!(destination.join("song").join("vocals.wav").is_file());
        assert!(destination.join("song (1)").join("vocals.wav").is_file());
        assert!(destination.join("song (1)").join("drums.wav").is_file());
        assert!(!job.exists());
        let _ = fs::remove_dir_all(&destination);
    }
}
