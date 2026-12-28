//! Engine behind api-er. Nothing in this crate knows about the UI, so every
//! feature here can be tested with plain `cargo test -p api-er-core`.

pub mod certs;
pub mod cloudwatch;
pub mod codegen;
pub mod columns;
pub mod complete;
pub mod cookies;
pub mod curl;
pub mod history;
pub mod http;
pub mod insights;
pub mod logs;
pub mod model;
pub mod oauth;
pub mod past;
pub mod postman;
pub mod runner;
pub mod script;
pub mod send;
pub mod span;
pub mod store;
pub mod telnet;
pub mod trace;
pub mod transcript;
pub mod update;
pub mod vars;
pub mod vault;

pub use model::*;
