//! Вспомогательные команды для будущих инструментов (metadata, bpm, stems).
//!
//! Модуль пуст на этапе скелета и существует, чтобы зафиксировать точку
//! расширения: новый инструмент добавляет сюда свои команды `start_*` и
//! `preview_*`, а вкладку — одной записью в `tools_registry::builtin_tools`.

pub mod analysis;
pub mod convert;
pub mod download;
pub mod engine;
pub mod save;
pub mod sidecar;
pub mod stems;
pub mod tags;
pub mod ytdlp_update;
