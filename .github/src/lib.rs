//! subplease: find, verify and synchronize subtitles for local videos.
//!
//! The binary (`src/main.rs`) only calls [`app::run`]. Modules are layered:
//! pure logic (`lang`, `i18n`, `subtitle`, `sync`, `media::name`,
//! `matching`) has no I/O; `media`, `archive`, `api`, `config` and `fsio`
//! perform I/O behind small interfaces; `pipeline` and `app` orchestrate.

pub mod api;
pub mod app;
pub mod archive;
pub mod cli;
pub mod config;
pub mod fsio;
pub mod i18n;
pub mod lang;
pub mod matching;
pub mod media;
pub mod pipeline;
pub mod report;
pub mod subtitle;
pub mod sync;
pub mod update;
