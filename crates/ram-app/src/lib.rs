//! The desktop window. [`run`] is the only entry point front ends need.

mod account_list;
mod account_state;
mod app;
mod background;
mod browser;
mod browser_at;
mod clipboard;
mod config;
mod dialog;
mod draft;
#[allow(
    dead_code,
    reason = "kept the same as in egui-template, which it comes from"
)]
mod editor;
mod icons;
mod join;
mod launch;
mod launch_link;
mod paste;
mod pictures;
mod protect;
mod quick_login;
mod refused;
mod report;
#[cfg(test)]
mod screen_tests;
mod services;
mod signin_list;
#[cfg(test)]
mod tests;
mod theme;
mod view;
mod widgets;
mod win;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use eframe::egui;
use ram_engine::Engine;
use tokio::runtime::Handle;

use crate::app::{App, Platform};

pub use crate::report::Recent;
pub use crate::services::Host;
pub use crate::services::instance::{Instance, claim};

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

/// A screen a measuring tool can jump to. For the demo, which runs on a mock
/// API: [`Scene::AddAccount`] asks for a login code and
/// [`Scene::QuickLoginConfirm`] looks one up. No other scene sends anything.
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
    /// Several notices on top of each other.
    Notices,
    /// A group just launched, with its queue.
    GroupStarting,
    Games,
    /// A game with its servers.
    GameServers,
    GameFind,
    Tools,
    ToolsPassword,
    Launching,
    Watcher,
    Notifications,
    Captcha,
    Proxies,
    Remote,
    About,
    WindowSettings,
    /// The settings as text.
    Config,
    Privacy,
    ErrorReport,
    Palette,
    Browser,
    CopyCookie,
    Schedules,
    Groups,
    ServerPools,
    /// The dialog that edits a server of a pool.
    AddServer,
    /// The goals on the Schedules page.
    Goals,
    /// The Scripts settings.
    Scripts,
    /// The question before finished accounts are removed.
    RemoveFinished,
    /// The question before a join code is renewed.
    RenewCode,
}

/// Lets a measuring tool watch and drive the window. See `examples/demo.rs`.
pub trait Probe {
    fn frame(&mut self, report: FrameReport) -> FrameRequest;
    fn screenshot(&mut self, size: [usize; 2], rgba: &[u8]);
}

/// What the caller has to do after the window closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    Quit,
    /// An update replaced the program: start it again.
    Restart,
}

/// Asks a running copy to save and close, as its tray menu does. `false` when
/// none was found.
pub fn quit_running() -> bool {
    services::shell::quit_running()
}

/// Opens the window, with the tray, notifications, local API and updates of the
/// real app, and returns when the user closes it. Call on the main thread.
/// `engine` must have been created on `runtime`.
pub fn run(engine: Arc<Engine>, runtime: Handle, host: Host) -> eframe::Result<Exit> {
    let restart = Arc::new(AtomicBool::new(false));
    open(engine, runtime, Some((host, Arc::clone(&restart))), None)?;
    Ok(if restart.load(Ordering::SeqCst) {
        Exit::Restart
    } else {
        Exit::Quit
    })
}

/// The window alone, without services that reach outside it, and with a
/// [`Probe`] attached. For measuring tools.
pub fn run_with(
    engine: Arc<Engine>,
    runtime: Handle,
    probe: Option<Box<dyn Probe>>,
) -> eframe::Result {
    open(engine, runtime, None, probe)
}

fn open(
    engine: Arc<Engine>,
    runtime: Handle,
    real: Option<(Host, Arc<AtomicBool>)>,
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
            let mut platform = Platform::system();
            // A measuring tool must not open windows on Roblox.
            if probe.is_some() {
                platform.browser = None;
            }
            let mut app = App::new(engine, runtime, platform);
            app.animate = win::animations_enabled();
            app.frame = win::Frame::install(creation, &creation.egui_ctx);
            app.attach(&creation.egui_ctx);
            app.probe = probe;
            if let Some((host, restart)) = real {
                app.services.restart = restart;
                app.start_services(host);
            }
            Ok(Box::new(app))
        }),
    )
}
