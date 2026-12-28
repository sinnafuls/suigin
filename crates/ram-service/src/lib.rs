//! The optional `SuiginService`. It does two things: start and stop the app in
//! the console session, for the one user who installed it. See
//! `docs/remote.md`.
//!
//! The service runs as LocalSystem, so nothing a normal user can write decides
//! what it does: its program, settings and token are under Program Files, and
//! the app is started with the signed-in user's own rights.

pub mod config;
pub mod log;
pub mod protocol;
pub mod uac;
mod win;

pub use win::{ServiceState, installed_program, run_command, service_state};

/// The name Windows knows the service by.
pub const SERVICE_NAME: &str = "SuiginService";
/// The program, as shipped beside the app.
pub const PROGRAM: &str = "suigin-service.exe";
/// The only program the service starts.
pub const APP: &str = "suigin-app.exe";
