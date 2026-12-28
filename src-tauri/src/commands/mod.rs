//! Thin Tauri command handlers. They validate input, delegate to domain modules and
//! map results; no business logic lives here.

pub mod access;
pub mod app;
pub mod clipboard;
pub mod files;
pub mod device;
pub mod history;
pub mod preview;
pub mod server;
pub mod session;
pub mod settings;
pub mod update;
pub mod viewer;
