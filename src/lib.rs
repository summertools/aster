//! Aster: a calm, secure terminal coding agent.
//!
//! The crate is organised in layers:
//!
//! * [`config`], [`auth`], [`provider`], [`models`] — typed configuration, key
//!   storage, endpoint validation, and model catalogues
//! * [`api`], [`sse`] — Chat Completions client for DeepSeek and OpenCode
//! * [`tools`] — workspace-confined file/search tools, planning, and sandboxed
//!   shell execution
//! * [`session`], [`prompt`], [`agent`] — persistent sessions and the agent loop
//! * [`markdown`], [`theme`], [`input`], [`app`], [`ui`], [`tui`] — terminal UI
//! * [`cli`] — scriptable commands, one-shot runs, and diagnostics
//!
//! The library is usable independently of the binary; the TUI and CLI are thin
//! consumers of the same agent loop.

pub mod agent;
pub mod api;
pub mod app;
pub mod auth;
pub mod cli;
pub mod config;
pub mod error;
pub mod input;
pub mod markdown;
pub mod models;
pub mod prompt;
pub mod provider;
pub mod sanitize;
pub mod session;
pub mod sse;
pub mod theme;
pub mod tools;
pub mod tui;
pub mod ui;
pub mod util;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
