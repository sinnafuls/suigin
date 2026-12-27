//! The desktop window. [`run`] is the only entry point front ends need.

mod account_list;
mod app;
mod background;
mod dialog;
mod draft;
mod icons;
mod launch;
mod quick_login;
#[cfg(test)]
mod screen_tests;
#[cfg(test)]
mod tests;
mod theme;
mod view;
mod widgets;
mod win;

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
    /// Resize the window, in points.
    pub size: Option<[f32; 2]>,
    /// Scale the interface, to look at it as Windows scaling would draw it.
    pub zoom: Option<f32>,
    pub close: bool,
}

/// A screen a measuring tool can jump to. Nothing is sent to Roblox, except
/// that [`Scene::AddAccount`] asks for a login code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scene {
    Accounts,
    Faces,
    Details,
    Search,
    Menu,
    HideNames,
    /// A launch that is refused because multi-instance is off.
    Refused,
    Cookie,
    QuickLogin,
    /// Quick Log In after a code was looked up.
    QuickLoginConfirm,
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
    Running,
    /// The question before all clients are closed.
    CloseAll,
    Sessions,
    /// A session just started, with its queue.
    SessionStarting,
    Games,
    /// A game with its servers.
    GameServers,
    GameFind,
    Tools,
    ToolsPassword,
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
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Suigin")
        .with_app_id("suigin")
        .with_decorations(false)
        .with_inner_size([1180.0, 720.0])
        .with_min_inner_size([820.0, 480.0]);
    if let Some(icon) = icons::app_icon() {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions {
        viewport,
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        "suigin",
        options,
        Box::new(move |creation| {
            theme::install_fonts(&creation.egui_ctx);
            let mut app = App::new(engine, runtime, Platform::system());
            app.animate = win::animations_enabled();
            app.frame = win::Frame::install(creation, &creation.egui_ctx);
            app.attach(&creation.egui_ctx);
            app.probe = probe;
            Ok(Box::new(app))
        }),
    )
}
