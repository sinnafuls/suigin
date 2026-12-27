//! The desktop window. [`run`] is the only entry point front ends need.

mod account_list;
mod app;
mod background;
mod dialog;
mod draft;
mod quick_login;
#[cfg(test)]
mod tests;
mod theme;
mod view;

use std::sync::Arc;

use eframe::egui;
use ram_engine::Engine;
use tokio::runtime::Handle;

use crate::app::{App, Platform};

/// One drawn frame, for measuring.
#[derive(Clone, Copy, Debug)]
pub struct FrameReport {
    /// Rows the account list holds, including group headers. Zero until the
    /// list is shown.
    pub rows: usize,
    /// Time spent on the previous frame, in seconds.
    pub cpu_seconds: Option<f32>,
}

/// What a measuring tool wants from the next frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameRequest {
    pub scroll_to: Option<f32>,
    pub open: Option<Scene>,
    /// Hand a picture of the window to [`Probe::screenshot`].
    pub screenshot: bool,
    pub close: bool,
}

/// A screen a measuring tool can jump to. Nothing is sent to Roblox, except
/// that [`Scene::AddAccount`] asks for a login code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scene {
    Accounts,
    Details,
    Search,
    Menu,
    HideNames,
    QuickLogin,
    AddAccount,
    Import,
    Remove,
    General,
    MultiInstance,
    MultiInstanceRisk,
    LocalApi,
    Themes,
    LightTheme,
    Backups,
    Password,
}

/// Lets a measuring tool watch and drive the window. See `examples/demo.rs`.
pub trait Probe {
    fn frame(&mut self, report: FrameReport) -> FrameRequest;
    fn screenshot(&mut self, size: [usize; 2], rgba: &[u8]);
}

/// Opens the window and returns when the user closes it. Call on the main
/// thread. `engine` must have been created on `runtime`.
pub fn run(engine: Arc<Engine>, runtime: Handle) -> eframe::Result {
    run_with(engine, runtime, None)
}

/// [`run`] with a [`Probe`] attached.
pub fn run_with(
    engine: Arc<Engine>,
    runtime: Handle,
    probe: Option<Box<dyn Probe>>,
) -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Roblox Account Manager")
            .with_inner_size([1180.0, 720.0])
            .with_min_inner_size([820.0, 480.0]),
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        "rbx-account-manager",
        options,
        Box::new(move |creation| {
            theme::install_fonts(&creation.egui_ctx);
            let mut app = App::new(engine, runtime, Platform::system());
            app.attach(&creation.egui_ctx);
            app.probe = probe;
            Ok(Box::new(app))
        }),
    )
}
