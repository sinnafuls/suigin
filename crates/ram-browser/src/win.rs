//! The helper process: one window on the main thread, driven by a 100 ms timer.
#![allow(unsafe_code)]

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;

use ram_core::SecretString;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    BrowserProcessExitedEventHandler, CoreWebView2EnvironmentOptions,
    CreateCoreWebView2ControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler,
    DownloadStartingEventHandler, ExecuteScriptCompletedHandler, GetCookiesCompletedHandler,
    LaunchingExternalUriSchemeEventHandler, NavigationCompletedEventHandler,
    NavigationStartingEventHandler, NewWindowRequestedEventHandler,
    PermissionRequestedEventHandler, ProcessFailedEventHandler, WebResourceRequestedEventHandler,
    WindowCloseRequestedEventHandler, take_pwstr, wait_with_pump,
};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{COLOR_WINDOW, HBRUSH};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, HSTRING, PCWSTR, PWSTR, w};
use windows_core::Interface;
use zeroize::Zeroizing;

use crate::protocol::{self, Failure, Fill, Reply, Request, Task};
use crate::{BrowserError, policy, profile};

const SIGN_IN_URL: &str = "https://www.roblox.com/login";
const COOKIE_URL: &str = "https://www.roblox.com/";
const COOKIE_NAME: &str = ".ROBLOSECURITY";
const CLASS: PCWSTR = w!("RamBrowser");

/// Ticks of the 100 ms timer.
const ALIVE_EVERY: u64 = 20;
const COOKIE_EVERY: u64 = 5;
const EXIT_TICKS: u64 = 100;
/// How much of that may go on removing the session cookie.
const FORGET_TICKS: u64 = 50;
const REMEMBERED_REFUSALS: usize = 64;
const FILL_EVERY: u64 = 5;
/// How long the sign-in fields are waited for.
const FILL_TICKS: u64 = 200;

/// Types the two values into the sign-in page and nothing else: it never
/// submits or presses anything. The values arrive as a JSON argument, so none
/// of their text is read as script. The field ids are those the original app
/// used and are unverified on live Roblox.
const FILL_SCRIPT: &str = r#"(function (values) {
  if (window.top !== window || location.protocol !== "https:"
      || location.host !== "www.roblox.com" || location.pathname.toLowerCase() !== "/login") {
    return false;
  }
  const name = document.getElementById("login-username");
  const password = document.getElementById("login-password");
  if (!(name instanceof HTMLInputElement) || !(password instanceof HTMLInputElement)) {
    return false;
  }
  const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set;
  for (const [field, value] of [[name, values.username], [password, values.password]]) {
    set.call(field, value);
    field.dispatchEvent(new Event("input", { bubbles: true }));
    field.dispatchEvent(new Event("change", { bubbles: true }));
  }
  return true;
})"#;

/// Set only by the window tests, in code. The shipped helper uses the default,
/// and nothing on its command line or in its environment changes it.
#[derive(Default)]
pub struct Options {
    pub browser_arguments: String,
    /// A WebView2 runtime to use instead of the installed one.
    pub runtime_folder: Option<PathBuf>,
    /// Must load before anything else does: proves the tests' network
    /// redirection is in effect.
    pub probe: Option<String>,
}

/// Set when the app closes our stdin.
static HOST_GONE: AtomicBool = AtomicBool::new(false);

thread_local! {
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
    static TICKS: Cell<u64> = const { Cell::new(0) };
}

struct View {
    window: HWND,
    controller: ICoreWebView2Controller,
}

struct App {
    environment: ICoreWebView2Environment,
    signing_in: bool,
    /// The first is the main window; the rest are pop-ups.
    views: RefCell<Vec<View>>,
    closing: RefCell<Vec<HWND>>,
    cookies: RefCell<Option<ICoreWebView2CookieManager>>,
    reading_cookies: Cell<bool>,
    /// Set once; the next tick closes everything and reports it.
    outcome: RefCell<Option<Reply>>,
    exit_at: Cell<Option<u64>>,
    /// The session cookie is out of the profile, or we gave up on it.
    forgotten: Cell<bool>,
    forgetting: Cell<bool>,
    browser_gone: Cell<bool>,
    /// The script still to run, with the values in it. Wiped once it worked.
    fill: RefCell<Option<Zeroizing<Vec<u16>>>>,
    filling: Cell<bool>,
    fill_until: Cell<Option<u64>>,
}

fn send(reply: &Reply) {
    let Ok(bytes) = protocol::encode(reply) else {
        return;
    };
    let mut out = std::io::stdout().lock();
    if out.write_all(&bytes).and_then(|()| out.flush()).is_err() {
        HOST_GONE.store(true, Ordering::Relaxed);
    }
}

pub fn run(options: Options) {
    for (name, _) in std::env::vars_os() {
        if name
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("WEBVIEW2_")
        {
            // SAFETY: called first thing in the helper, while it has one thread.
            unsafe { std::env::remove_var(name) };
        }
    }
    let Ok(request) = protocol::read::<Request>(&mut std::io::stdin().lock()) else {
        send(&Reply::Failed(Failure::BadRequest));
        return;
    };
    std::thread::spawn(|| {
        // Nothing more is expected, so any result means "close".
        let _ = std::io::stdin().lock().read(&mut [0; 1]);
        HOST_GONE.store(true, Ordering::Relaxed);
    });

    let folder = PathBuf::from(&request.profile);
    // Held until the process ends.
    let _lock = match profile::lock(&folder) {
        Ok(lock) => lock,
        Err(BrowserError::ProfileInUse) => {
            return send(&Reply::Failed(Failure::ProfileInUse));
        }
        Err(_) => return send(&Reply::Failed(Failure::Profile)),
    };
    match open(&request, &options) {
        Ok(()) => message_loop(),
        Err(failure) => send(&Reply::Failed(failure)),
    }
}

fn message_loop() {
    let mut message = MSG::default();
    // SAFETY: `message` is a valid MSG that outlives each call.
    unsafe {
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

fn window_failure(error: windows_core::Error) -> Failure {
    Failure::Window(error.code().0)
}

fn com_failure(error: webview2_com::Error) -> Failure {
    match error {
        webview2_com::Error::WindowsError(error) => window_failure(error),
        _ => Failure::Window(0),
    }
}

fn open(request: &Request, options: &Options) -> Result<(), Failure> {
    // Empty means the installed runtime.
    let runtime = options
        .runtime_folder
        .as_ref()
        .map_or_else(HSTRING::new, |folder| HSTRING::from(folder.as_os_str()));
    let mut version = PWSTR::null();
    // SAFETY: `runtime` is a live string; `version` is an out pointer whose
    // string `take_pwstr` frees.
    let found = unsafe { GetAvailableCoreWebView2BrowserVersionString(&runtime, &mut version) };
    if found.is_err() || take_pwstr(version).is_empty() {
        return Err(Failure::RuntimeMissing);
    }

    // SAFETY: plain calls made once, before any window exists, on this thread.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CoInitializeEx(None, COINIT_APARTMENTTHREADED)
            .ok()
            .map_err(window_failure)?;
        register_class().map_err(window_failure)?;
        // A hidden window owns the timer, so it outlives the visible ones and
        // still ticks inside modal loops such as resizing.
        let timer = create_window(w!(""), WINDOW_STYLE(0)).map_err(window_failure)?;
        if SetTimer(Some(timer), 1, 100, None) == 0 {
            return Err(window_failure(windows_core::Error::from_thread()));
        }
    }

    let environment = create_environment(&request.profile, &runtime, options)?;
    let signing_in = matches!(request.task, Task::SignIn { .. });
    let fill = match &request.task {
        Task::SignIn { fill: Some(fill) } => Some(fill_script(fill)?),
        _ => None,
    };
    let app = Rc::new(App {
        environment,
        signing_in,
        views: RefCell::default(),
        closing: RefCell::default(),
        cookies: RefCell::default(),
        reading_cookies: Cell::new(false),
        outcome: RefCell::default(),
        exit_at: Cell::new(None),
        forgotten: Cell::new(false),
        forgetting: Cell::new(false),
        browser_gone: Cell::new(false),
        fill: RefCell::default(),
        filling: Cell::new(false),
        fill_until: Cell::new(None),
    });
    APP.set(Some(app.clone()));
    app.watch_browser_process().map_err(window_failure)?;

    let title = if signing_in {
        w!("Sign in to Roblox - Suigin")
    } else {
        w!("Roblox - Suigin")
    };
    let webview = app.create_main_view(title)?;
    if let Some(probe) = &options.probe {
        load_probe(&webview, probe)?;
    }
    app.configure(&webview).map_err(window_failure)?;
    let cookies = webview
        .cast::<ICoreWebView2_2>()
        // SAFETY: a COM call on a live interface on its own thread.
        .and_then(|webview| unsafe { webview.CookieManager() })
        .map_err(|_| Failure::RuntimeTooOld)?;
    app.cookies.replace(Some(cookies.clone()));

    let url = match &request.task {
        Task::SignIn { .. } => {
            // An earlier attempt may have been cut off after signing in.
            // SAFETY: a COM call on a live interface on its own thread.
            unsafe { cookies.DeleteAllCookies() }.map_err(window_failure)?;
            SIGN_IN_URL
        }
        Task::Browse { cookie, url } => {
            if !policy::allows_page(url, false) {
                return Err(Failure::BadRequest);
            }
            set_cookie(&cookies, cookie).map_err(window_failure)?;
            url
        }
    };
    // A round trip, so the cookie change is in place before the first request.
    let (sender, receiver) = mpsc::channel();
    read_cookie(&cookies, move |_| {
        let _ = sender.send(());
    })
    .map_err(window_failure)?;
    wait_with_pump(receiver).map_err(com_failure)?;

    // SAFETY: the HSTRING lives for the call.
    unsafe { webview.Navigate(&HSTRING::from(url)) }.map_err(window_failure)?;
    send(&Reply::Ready);
    // Set only now, so that `Unfilled` can never come before `Ready`.
    app.fill.replace(fill);
    Ok(())
}

/// The script with its argument, NUL terminated.
fn fill_script(fill: &Fill) -> Result<Zeroizing<Vec<u16>>, Failure> {
    #[derive(serde::Serialize)]
    struct Values<'a> {
        username: &'a str,
        password: &'a str,
    }
    // Large enough that neither buffer moves and leaves a copy behind: JSON
    // writes one byte as six at most.
    let size = (fill.username.len() + fill.password.expose().len()) * 6 + FILL_SCRIPT.len() + 64;
    let mut script = Zeroizing::new(Vec::with_capacity(size));
    script.extend_from_slice(FILL_SCRIPT.as_bytes());
    script.push(b'(');
    let values = Values {
        username: &fill.username,
        password: fill.password.expose(),
    };
    serde_json::to_writer(&mut *script, &values).map_err(|_| Failure::BadRequest)?;
    script.push(b')');
    let script = std::str::from_utf8(&script).map_err(|_| Failure::BadRequest)?;
    let mut wide = Zeroizing::new(Vec::with_capacity(size + 1));
    wide.extend(script.encode_utf16());
    wide.push(0);
    Ok(wide)
}

fn create_environment(
    profile: &str,
    runtime: &HSTRING,
    options: &Options,
) -> Result<ICoreWebView2Environment, Failure> {
    let settings = CoreWebView2EnvironmentOptions::default();
    // SAFETY: the setter only requires that no one else is using `settings`,
    // which has not been shared yet.
    unsafe { settings.set_additional_browser_arguments(options.browser_arguments.clone()) };
    let settings = ICoreWebView2EnvironmentOptions::from(settings);
    let folder = HSTRING::from(profile);
    let runtime = runtime.clone();
    let (sender, receiver) = mpsc::channel();
    CreateCoreWebView2EnvironmentCompletedHandler::wait_for_async_operation(
        Box::new(move |handler| {
            // SAFETY: the strings and interfaces are live for the call and
            // WebView2 copies what it keeps.
            unsafe {
                CreateCoreWebView2EnvironmentWithOptions(&runtime, &folder, &settings, &handler)
            }
            .map_err(webview2_com::Error::WindowsError)
        }),
        Box::new(move |result, environment| {
            let _ = sender.send(result.map(|()| environment));
            Ok(())
        }),
    )
    .map_err(com_failure)?;
    receiver
        .recv()
        .map_err(|_| Failure::Window(0))?
        .map_err(window_failure)?
        .ok_or(Failure::Window(0))
}

fn load_probe(webview: &ICoreWebView2, url: &str) -> Result<(), Failure> {
    let (sender, receiver) = mpsc::channel();
    let handler = NavigationCompletedEventHandler::create(Box::new(move |_, args| {
        let mut ok = BOOL(0);
        if let Some(args) = args {
            // SAFETY: `ok` is a valid out pointer.
            unsafe { args.IsSuccess(&mut ok)? };
        }
        let _ = sender.send(ok.as_bool());
        Ok(())
    }));
    let mut token = 0;
    // SAFETY: COM calls on a live webview with valid arguments.
    unsafe {
        webview
            .add_NavigationCompleted(&handler, &mut token)
            .map_err(window_failure)?;
        webview
            .Navigate(&HSTRING::from(url))
            .map_err(window_failure)?;
    }
    let loaded = wait_with_pump(receiver).map_err(com_failure)?;
    // SAFETY: `token` came from the matching add call.
    unsafe { webview.remove_NavigationCompleted(token) }.map_err(window_failure)?;
    if loaded {
        Ok(())
    } else {
        Err(Failure::BadRequest)
    }
}

fn set_cookie(
    manager: &ICoreWebView2CookieManager,
    cookie: &SecretString,
) -> windows_core::Result<()> {
    let value: Zeroizing<Vec<u16>> =
        Zeroizing::new(cookie.expose().encode_utf16().chain([0]).collect());
    // No expiry, so it is a session cookie and is not written to the profile.
    // SAFETY: `value` is NUL terminated and outlives the call; the other
    // strings are constants.
    unsafe {
        let cookie = manager.CreateCookie(
            &HSTRING::from(COOKIE_NAME),
            PCWSTR(value.as_ptr()),
            w!(".roblox.com"),
            w!("/"),
        )?;
        cookie.SetIsSecure(true)?;
        cookie.SetIsHttpOnly(true)?;
        manager.AddOrUpdateCookie(&cookie)
    }
}

/// Calls `done` with the `.ROBLOSECURITY` cookie Roblox would be sent.
fn read_cookie(
    manager: &ICoreWebView2CookieManager,
    done: impl FnOnce(windows_core::Result<Option<SecretString>>) + 'static,
) -> windows_core::Result<()> {
    let handler = GetCookiesCompletedHandler::create(Box::new(move |result, list| {
        done(result.and_then(|()| find_cookie(list)));
        Ok(())
    }));
    // SAFETY: COM call with a constant URI and a live handler.
    unsafe { manager.GetCookies(&HSTRING::from(COOKIE_URL), &handler) }
}

fn find_cookie(
    list: Option<ICoreWebView2CookieList>,
) -> windows_core::Result<Option<SecretString>> {
    let Some(list) = list else {
        return Ok(None);
    };
    let mut count = 0;
    // SAFETY: out pointers are valid, and the returned strings are owned by us
    // and freed by `take_pwstr`.
    unsafe {
        list.Count(&mut count)?;
        for index in 0..count {
            let cookie = list.GetValueAtIndex(index)?;
            let mut name = PWSTR::null();
            cookie.Name(&mut name)?;
            if take_pwstr(name) == COOKIE_NAME {
                let mut value = PWSTR::null();
                cookie.Value(&mut value)?;
                let value = SecretString::new(take_pwstr(value));
                return Ok((!value.expose().is_empty()).then_some(value));
            }
        }
    }
    Ok(None)
}

/// Addresses as `WebResourceRequested` reports them, without the fragment.
fn without_fragment(url: &str) -> &str {
    url.split_once('#').map_or(url, |(address, _)| address)
}

fn uri(read: impl FnOnce(*mut PWSTR) -> windows_core::Result<()>) -> windows_core::Result<String> {
    let mut value = PWSTR::null();
    read(&mut value)?;
    Ok(take_pwstr(value))
}

impl App {
    fn finish(&self, reply: Reply) {
        self.outcome.borrow_mut().get_or_insert(reply);
    }

    fn create_main_view(self: &Rc<Self>, title: PCWSTR) -> Result<ICoreWebView2, Failure> {
        // SAFETY: the class is registered.
        let window =
            unsafe { create_window(title, WS_OVERLAPPEDWINDOW) }.map_err(window_failure)?;
        let (sender, receiver) = mpsc::channel();
        self.create_view(window, move |result| {
            let _ = sender.send(result);
        })
        .map_err(window_failure)?;
        wait_with_pump(receiver)
            .map_err(com_failure)?
            .map_err(window_failure)
    }

    /// Puts a webview in `window`, shows it and hands the webview to `done`.
    fn create_view(
        self: &Rc<Self>,
        window: HWND,
        done: impl FnOnce(windows_core::Result<ICoreWebView2>) + 'static,
    ) -> windows_core::Result<()> {
        let app = self.clone();
        let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
            move |result, controller| {
                let view = result.and_then(|()| {
                    let controller = controller.ok_or_else(windows_core::Error::empty)?;
                    app.views.borrow_mut().push(View {
                        window,
                        controller: controller.clone(),
                    });
                    fit(window, &controller);
                    // SAFETY: COM calls on a live controller; `window` is ours.
                    unsafe {
                        controller.SetIsVisible(true)?;
                        let _ = ShowWindow(window, SW_SHOWNORMAL);
                        let _ = SetForegroundWindow(window);
                        controller.CoreWebView2()
                    }
                });
                done(view);
                Ok(())
            },
        ));
        // SAFETY: `window` is a live window of this thread.
        unsafe {
            self.environment
                .CreateCoreWebView2Controller(window, &handler)
        }
    }

    /// The restrictions every webview gets, main window and pop-up alike.
    fn configure(self: &Rc<Self>, webview: &ICoreWebView2) -> windows_core::Result<()> {
        let signing_in = self.signing_in;
        let mut token = 0;
        // SAFETY: COM calls on live interfaces on their own thread, with valid
        // out pointers and handlers that WebView2 keeps alive.
        unsafe {
            let settings = webview.Settings()?;
            settings.SetAreDevToolsEnabled(false)?;
            settings.SetAreHostObjectsAllowed(false)?;
            settings.SetIsWebMessageEnabled(false)?;
            let settings: ICoreWebView2Settings4 = settings.cast()?;
            settings.SetIsPasswordAutosaveEnabled(false)?;
            settings.SetIsGeneralAutofillEnabled(false)?;

            // Cancelling a navigation only discards the page: the request is
            // still sent. So the refused address is remembered and its request
            // is answered here, before it reaches the network.
            let refused = Rc::new(RefCell::new(VecDeque::<String>::new()));
            let remember = refused.clone();
            webview.add_NavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let url = uri(|out| args.Uri(out));
                    if !url
                        .as_ref()
                        .is_ok_and(|url| policy::allows_top_level(url, signing_in))
                    {
                        args.SetCancel(true)?;
                        let mut refused = remember.borrow_mut();
                        refused.truncate(REMEMBERED_REFUSALS - 1);
                        refused.push_front(without_fragment(&url?).to_owned());
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            webview.AddWebResourceRequestedFilter(
                w!("*"),
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT,
            )?;
            let environment = self.environment.clone();
            webview.add_WebResourceRequested(
                &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let request = args.Request()?;
                    let url = uri(|out| request.Uri(out));
                    // Frames come through here too, so the top-level rule
                    // cannot be applied directly.
                    let allowed = url.is_ok_and(|url| {
                        let address = without_fragment(&url);
                        policy::allows_frame(&url) && !refused.borrow().iter().any(|r| r == address)
                    });
                    if !allowed {
                        let response = environment.CreateWebResourceResponse(
                            None,
                            403,
                            w!("Blocked"),
                            w!(""),
                        )?;
                        args.SetResponse(&response)?;
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            webview.add_FrameNavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(|_, args| {
                    let Some(args) = args else { return Ok(()) };
                    if !uri(|out| args.Uri(out)).is_ok_and(|uri| policy::allows_frame(&uri)) {
                        args.SetCancel(true)?;
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            // Also covers frames: nothing may start another program.
            webview
                .cast::<ICoreWebView2_18>()?
                .add_LaunchingExternalUriScheme(
                    &LaunchingExternalUriSchemeEventHandler::create(Box::new(|_, args| {
                        if let Some(args) = args {
                            args.SetCancel(true)?;
                        }
                        Ok(())
                    })),
                    &mut token,
                )?;
            webview.add_PermissionRequested(
                &PermissionRequestedEventHandler::create(Box::new(|_, args| {
                    if let Some(args) = args {
                        args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?;
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            webview.cast::<ICoreWebView2_4>()?.add_DownloadStarting(
                &DownloadStartingEventHandler::create(Box::new(|_, args| {
                    if let Some(args) = args {
                        args.SetCancel(true)?;
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            let app = self.clone();
            webview.add_NewWindowRequested(
                &NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    // Handled with no window given means nothing opens.
                    args.SetHandled(true)?;
                    if policy::allows_top_level(&uri(|out| args.Uri(out))?, signing_in) {
                        app.open_popup(args)?;
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            let app = self.clone();
            webview.add_WindowCloseRequested(
                &WindowCloseRequestedEventHandler::create(Box::new(move |webview, _| {
                    let views = app.views.borrow();
                    let closed = views
                        .iter()
                        .find(|view| view.controller.CoreWebView2().ok() == webview);
                    if let Some(view) = closed {
                        app.closing.borrow_mut().push(view.window);
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            let app = self.clone();
            webview.add_ProcessFailed(
                &ProcessFailedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                    args.ProcessFailedKind(&mut kind)?;
                    if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED {
                        app.browser_gone.set(true);
                        app.finish(Reply::Failed(Failure::BrowserCrashed));
                    }
                    Ok(())
                })),
                &mut token,
            )?;
        }
        Ok(())
    }

    /// A real second window, so sign-in pop-ups can talk to their opener.
    fn open_popup(
        self: &Rc<Self>,
        args: ICoreWebView2NewWindowRequestedEventArgs,
    ) -> windows_core::Result<()> {
        // SAFETY: the class is registered; `args` is live, and the deferral
        // keeps it so until `Complete`.
        let (window, deferral) = unsafe {
            (
                create_window(w!("Roblox - Suigin"), WS_OVERLAPPEDWINDOW)?,
                args.GetDeferral()?,
            )
        };
        let app = self.clone();
        self.create_view(window, move |webview| {
            let attached = webview.and_then(|webview| {
                app.configure(&webview)?;
                // SAFETY: an unused webview from the same environment.
                unsafe { args.SetNewWindow(&webview) }
            });
            if attached.is_err() {
                app.closing.borrow_mut().push(window);
            }
            // SAFETY: completes the deferral taken above, once.
            let _ = unsafe { deferral.Complete() };
        })
    }

    fn watch_browser_process(self: &Rc<Self>) -> windows_core::Result<()> {
        let app = self.clone();
        let handler = BrowserProcessExitedEventHandler::create(Box::new(move |_, _| {
            app.browser_gone.set(true);
            Ok(())
        }));
        let environment: ICoreWebView2Environment5 = self.environment.cast()?;
        let mut token = 0;
        // SAFETY: COM call with a valid out pointer and a live handler.
        unsafe { environment.add_BrowserProcessExited(&handler, &mut token) }
    }

    fn remove_view(&self, window: HWND) {
        let view = {
            let mut views = self.views.borrow_mut();
            let index = views.iter().position(|view| view.window == window);
            index.map(|index| views.remove(index))
        };
        // SAFETY: our own controller and window, released once.
        unsafe {
            if let Some(view) = view {
                let _ = view.controller.Close();
            }
            let _ = DestroyWindow(window);
        }
    }

    fn tick(self: &Rc<Self>, tick: u64) {
        if HOST_GONE.load(Ordering::Relaxed) {
            self.finish(Reply::Closed);
        }
        let closing: Vec<HWND> = self.closing.take();
        let main = self.views.borrow().first().map(|view| view.window);
        for window in closing {
            if Some(window) == main {
                self.finish(Reply::Closed);
            } else {
                self.remove_view(window);
            }
        }

        if self.outcome.borrow().is_none() {
            if self.signing_in && tick.is_multiple_of(COOKIE_EVERY) {
                self.look_for_sign_in();
            }
            if tick.is_multiple_of(FILL_EVERY) {
                self.try_fill(tick);
            }
            return;
        }
        let exit_at = match self.exit_at.get() {
            Some(at) => at,
            None => {
                self.exit_at.set(Some(tick + EXIT_TICKS));
                tick + EXIT_TICKS
            }
        };
        if !self.forgotten.get() {
            if tick + EXIT_TICKS >= exit_at + FORGET_TICKS {
                self.forgotten.set(true);
                let mut outcome = self.outcome.borrow_mut();
                if matches!(*outcome, Some(Reply::Closed)) {
                    *outcome = Some(Reply::Failed(Failure::Profile));
                }
            } else {
                self.forget_session();
            }
        }
        if self.forgotten.get() {
            let windows: Vec<HWND> = self.views.borrow().iter().map(|view| view.window).collect();
            for window in windows.into_iter().rev() {
                self.remove_view(window);
            }
        }
        // The browser process writes the profile out as it leaves.
        if self.browser_gone.get() || tick >= exit_at {
            if let Some(reply) = self.outcome.borrow().as_ref() {
                send(reply);
            }
            // SAFETY: ends this thread's message loop.
            unsafe { PostQuitMessage(0) };
        }
    }

    /// Roblox may have reissued the session cookie with an expiry, which puts it
    /// in the profile. The windows close once it is gone. Called every tick
    /// until then, because the browser can still list it just after a delete.
    fn forget_session(self: &Rc<Self>) {
        let Some(manager) = self.cookies.borrow().clone() else {
            // No page was opened yet.
            self.forgotten.set(true);
            return;
        };
        if self.forgetting.replace(true) {
            return;
        }
        let app = self.clone();
        // By domain: `DeleteCookies` with an address left a domain cookie behind.
        // SAFETY: a COM call on a live interface on its own thread, with
        // strings that live for the call.
        let started = unsafe {
            manager.DeleteCookiesWithDomainAndPath(
                &HSTRING::from(COOKIE_NAME),
                w!(".roblox.com"),
                w!("/"),
            )
        }
        .and_then(|()| {
            read_cookie(&manager, move |left| {
                // A failed read proves nothing, so it is tried again.
                app.forgotten.set(matches!(left, Ok(None)));
                app.forgetting.set(false);
            })
        });
        if started.is_err() {
            self.forgetting.set(false);
        }
    }

    /// Types the username and password once the sign-in page has its fields.
    fn try_fill(self: &Rc<Self>, tick: u64) {
        if self.fill.borrow().is_none() {
            return;
        }
        let Some((window, controller)) = self
            .views
            .borrow()
            .first()
            .map(|view| (view.window, view.controller.clone()))
        else {
            return;
        };
        let until = self.fill_until.get().unwrap_or(tick + FILL_TICKS);
        self.fill_until.set(Some(until));
        if tick >= until {
            self.fill.replace(None);
            send(&Reply::Unfilled);
            // SAFETY: our own window and a constant string.
            let _ =
                unsafe { SetWindowTextW(window, w!("Type your username and password - Suigin")) };
            return;
        }
        // SAFETY: a COM call on a live controller on its own thread.
        let Ok(webview) = (unsafe { controller.CoreWebView2() }) else {
            return;
        };
        // SAFETY: a COM call with a valid out pointer.
        let page = uri(|out| unsafe { webview.Source(out) });
        if !page.is_ok_and(|page| policy::is_login_page(&page)) || self.filling.replace(true) {
            return;
        }
        let app = self.clone();
        let handler = ExecuteScriptCompletedHandler::create(Box::new(move |result, value| {
            if result.is_ok() && value == "true" {
                app.fill.replace(None);
            }
            app.filling.set(false);
            Ok(())
        }));
        let started = self.fill.borrow().as_ref().map(|script| {
            // SAFETY: `script` is NUL terminated and outlives the call, which
            // copies it.
            unsafe { webview.ExecuteScript(PCWSTR(script.as_ptr()), &handler) }
        });
        if !matches!(started, Some(Ok(()))) {
            self.filling.set(false);
        }
    }

    fn look_for_sign_in(self: &Rc<Self>) {
        let Some(manager) = self.cookies.borrow().clone() else {
            return;
        };
        if self.reading_cookies.replace(true) {
            return;
        }
        let app = self.clone();
        let started = read_cookie(&manager, move |found| match found {
            Ok(None) | Err(_) => app.reading_cookies.set(false),
            // `reading_cookies` stays set, so nothing reads again.
            Ok(Some(cookie)) => app.signed_in(cookie),
        });
        if started.is_err() {
            self.reading_cookies.set(false);
        }
    }

    /// Signs the shared profile out before reporting, so the next sign-in does
    /// not start as this user. All cookies go. The cache, local storage and
    /// other site data stay, which keeps the profile from looking brand new.
    fn signed_in(self: &Rc<Self>, cookie: SecretString) {
        let Some(manager) = self.cookies.borrow().clone() else {
            return;
        };
        let app = self.clone();
        // SAFETY: a COM call on a live interface on its own thread.
        let cleared = unsafe { manager.DeleteAllCookies() }.and_then(|()| {
            read_cookie(&manager, move |left| match left {
                Ok(None) => app.finish(Reply::SignedIn { cookie }),
                Ok(Some(_)) | Err(_) => app.finish(Reply::Failed(Failure::Profile)),
            })
        });
        if let Err(error) = cleared {
            self.finish(Reply::Failed(window_failure(error)));
        }
    }
}

fn fit(window: HWND, controller: &ICoreWebView2Controller) {
    let mut bounds = RECT::default();
    // SAFETY: `bounds` is a valid out pointer and both objects are ours.
    unsafe {
        if GetClientRect(window, &mut bounds).is_ok() {
            let _ = controller.SetBounds(bounds);
        }
    }
}

/// # Safety
/// Must run once on the thread that creates the windows.
unsafe fn register_class() -> windows_core::Result<()> {
    // SAFETY: `class` is fully initialised and its strings are constants; the
    // window procedure has the required signature.
    unsafe {
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: GetModuleHandleW(None)?.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hbrBackground: HBRUSH((COLOR_WINDOW.0 as usize + 1) as *mut _),
            lpszClassName: CLASS,
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err(windows_core::Error::from_thread());
        }
    }
    Ok(())
}

/// # Safety
/// The class must be registered.
unsafe fn create_window(title: PCWSTR, style: WINDOW_STYLE) -> windows_core::Result<HWND> {
    // SAFETY: the class and title are valid strings and there is no parent.
    unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            CLASS,
            title,
            style,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            1000,
            800,
            None,
            None,
            Some(GetModuleHandleW(None)?.into()),
            None,
        )
    }
}

extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let app = APP.with_borrow(Clone::clone);
    // Cloned out, so no borrow is held while COM may call back into us.
    let controller = app.as_ref().and_then(|app| {
        let views = app.views.try_borrow().ok()?;
        let view = views.iter().find(|view| view.window == window)?;
        Some(view.controller.clone())
    });
    match message {
        WM_TIMER => {
            let tick = TICKS.get() + 1;
            TICKS.set(tick);
            if tick.is_multiple_of(ALIVE_EVERY) {
                send(&Reply::Alive);
            }
            match &app {
                Some(app) => app.tick(tick),
                // Still starting, with nothing to save.
                None if HOST_GONE.load(Ordering::Relaxed) => std::process::exit(0),
                None => {}
            }
            LRESULT(0)
        }
        // Closing is left to the next tick.
        WM_CLOSE => {
            if let Some(app) = app {
                app.closing.borrow_mut().push(window);
            }
            LRESULT(0)
        }
        _ => {
            if let Some(controller) = controller {
                // SAFETY: COM calls on a live controller on its own thread.
                unsafe {
                    match message {
                        WM_SIZE => fit(window, &controller),
                        WM_MOVE => {
                            let _ = controller.NotifyParentWindowPositionChanged();
                        }
                        WM_SETFOCUS => {
                            let _ =
                                controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
                        }
                        _ => {}
                    }
                }
            }
            // SAFETY: passes on the arguments we were given.
            unsafe { DefWindowProcW(window, message, wparam, lparam) }
        }
    }
}
