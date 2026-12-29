//! Join links, launching, multi-instance and client settings.
//!
//! Nothing here touches another process: no handles closed in it, no memory
//! read or written, nothing injected and nothing killed.

mod discover;
mod env;
mod files;
mod fps;
mod guard;
mod launcher;
mod privacy;
pub mod queue;
#[cfg(test)]
mod testing;
mod uri;
mod win;

pub use discover::usable_client;
pub use guard::NamedObjectGuard;
pub use launcher::WindowsLauncher;
