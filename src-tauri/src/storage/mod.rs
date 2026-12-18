//! Local persistence. Everything is stored as small JSON documents in the app data
//! directory and written atomically (temp file + rename).

pub mod history;
pub mod json_store;
pub mod paths;
pub mod settings;
