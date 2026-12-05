//! rustmad installer: renders config and service files, asks the questions.
//! Every file is rendered by a pure function (tested); `main.rs` only asks,
//! writes and runs commands.

pub mod answers;
pub mod components;
pub mod compose;
pub mod config;
pub mod i18n;
pub mod local;
pub mod prompt;
