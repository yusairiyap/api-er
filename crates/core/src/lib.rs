//! Engine behind api-er. Nothing in this crate knows about the UI, so every
//! feature here can be tested with plain `cargo test -p api-er-core`.

pub mod cloudwatch;
pub mod codegen;
pub mod complete;
pub mod curl;
pub mod history;
pub mod http;
pub mod insights;
pub mod logs;
pub mod model;
pub mod past;
pub mod postman;
pub mod runner;
pub mod script;
pub mod send;
pub mod store;
pub mod telnet;
pub mod transcript;
pub mod vars;
pub mod vault;

pub use model::*;
