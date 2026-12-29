//! Typed Roblox web client.
//!
//! Every request goes through [`http`], which owns the cookie, CSRF, rotation
//! and error rules. All URLs are in [`endpoints`].

mod actions;
mod auth;
mod challenge;
mod endpoints;
mod games;
mod http;
mod quick_login;
#[cfg(test)]
mod tests;
mod users;
mod webshare;

pub use endpoints::Endpoints;
pub use http::RobloxClient;
