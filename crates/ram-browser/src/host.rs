//! The app's side: starts a helper for each window and follows it.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use ram_core::{AccountId, SecretString};
use tokio::io::AsyncWriteExt;
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::{Instant, timeout, timeout_at};

use crate::error::BrowserError;
use crate::protocol::{self, Failure, Fill, ReadError, Reply, Request, Task};
use crate::{policy, profile};

/// File name of the helper, which ships beside the app's executable.
pub const HELPER_NAME: &str = "ram-browser-helper.exe";

/// The first start of a new profile is slow, more so under antivirus.
const STARTUP: Duration = Duration::from_secs(60);
/// The helper reports every two seconds. It is given up on after twice this,
/// so that waking the PC from sleep does not count against it.
const SILENCE: Duration = Duration::from_secs(15);
/// Time to close cleanly before the process is killed.
const CLOSING: Duration = Duration::from_secs(15);

/// How a sign-in ended.
#[derive(Clone, Debug)]
pub enum SignIn {
    Cookie(SecretString),
    /// The user closed the window.
    Closed,
}

/// Opens browser windows. Its async methods need a tokio runtime with time and
/// I/O enabled.
#[derive(Clone, Debug)]
pub struct BrowserHost {
    /// `None` when the running program's own folder is unknown.
    helper: Option<PathBuf>,
    profiles: PathBuf,
    startup: Duration,
    silence: Duration,
    fresh_sign_in: bool,
    clear_on_close: bool,
}

impl BrowserHost {
    /// `profiles` holds the browser profiles. `helper` is [`HELPER_NAME`]
    /// beside the current executable when `None`.
    pub fn new(profiles: impl Into<PathBuf>, helper: Option<PathBuf>) -> Self {
        let helper = helper.or_else(|| beside(std::env::current_exe()));
        Self {
            helper,
            profiles: profiles.into(),
            startup: STARTUP,
            silence: SILENCE,
            fresh_sign_in: false,
            clear_on_close: false,
        }
    }

    /// With `fresh_sign_in`, each sign-in window has an empty profile that is
    /// deleted after it. With `clear_on_close`, so is an account's profile when
    /// its window ends. Otherwise profiles are kept.
    pub fn with_profiles(mut self, fresh_sign_in: bool, clear_on_close: bool) -> Self {
        self.fresh_sign_in = fresh_sign_in;
        self.clear_on_close = clear_on_close;
        self
    }

    /// How long to wait for a window to open. An open window's helper is given
    /// up on after twice `silence` without a word.
    pub fn with_timeouts(mut self, startup: Duration, silence: Duration) -> Self {
        self.startup = startup;
        self.silence = silence;
        self
    }

    /// Opens the Roblox sign-in page and waits, with no time limit, for the
    /// user to sign in or close the window. Dropping the future closes it.
    pub async fn sign_in(&self) -> Result<SignIn, BrowserError> {
        self.sign_in_window(None, || {}).await
    }

    /// [`Self::sign_in`] with the username and password typed into the page.
    /// The user presses Log in. `unfilled` is called when the fields were not
    /// found, so the user has to type.
    pub async fn sign_in_filled(
        &self,
        username: &str,
        password: &SecretString,
        unfilled: impl Fn() + Send,
    ) -> Result<SignIn, BrowserError> {
        let fill = Fill {
            username: username.to_owned(),
            password: password.clone(),
        };
        self.sign_in_window(Some(fill), unfilled).await
    }

    async fn sign_in_window(
        &self,
        fill: Option<Fill>,
        unfilled: impl Fn() + Send,
    ) -> Result<SignIn, BrowserError> {
        let task = Task::SignIn { fill };
        let mut session = if self.fresh_sign_in {
            self.start_temporary(task).await?
        } else {
            self.start(profile::SIGN_IN, task, false)?
        };
        loop {
            match session.next().await? {
                Step::Ready => {}
                Step::Unfilled => unfilled(),
                Step::SignedIn(cookie) => return Ok(SignIn::Cookie(cookie)),
                Step::Closed => return Ok(SignIn::Closed),
            }
        }
    }

    /// Opens `url`, an https page on roblox.com, signed in as the account.
    /// Returns once the window is open. Dropping the future or the returned
    /// window closes it.
    pub async fn open_as(
        &self,
        account: AccountId,
        cookie: &SecretString,
        url: &str,
    ) -> Result<BrowserWindow, BrowserError> {
        let task = browse(cookie, url)?;
        let name = account.to_string();
        if self.clear_on_close {
            // The app may have ended before the last window's profile could go.
            self.delete(name.clone()).await?;
        }
        opened(self.start(&name, task, self.clear_on_close)?).await
    }

    /// Opens `url` with a cookie that belongs to no account here, such as one
    /// Roblox refused. No account's profile is touched.
    pub async fn open_temporary(
        &self,
        cookie: &SecretString,
        url: &str,
    ) -> Result<BrowserWindow, BrowserError> {
        let task = browse(cookie, url)?;
        opened(self.start_temporary(task).await?).await
    }

    async fn start_temporary(&self, task: Task) -> Result<Session, BrowserError> {
        self.blocking(|base| {
            profile::sweep_temporary(base);
            Ok(())
        })
        .await?;
        self.start(&profile::temporary(), task, true)
    }

    async fn blocking<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Path) -> Result<T, BrowserError> + Send + 'static,
    ) -> Result<T, BrowserError> {
        let base = self.profiles.clone();
        tokio::task::spawn_blocking(move || work(&base))
            .await
            .unwrap_or(Err(BrowserError::Profile(ErrorKind::Interrupted)))
    }

    async fn delete(&self, name: String) -> Result<(), BrowserError> {
        self.blocking(move |base| profile::delete(base, &name))
            .await
    }

    /// Deletes the account's profile. Close its window first.
    pub async fn delete_profile(&self, account: AccountId) -> Result<(), BrowserError> {
        self.delete(account.to_string()).await
    }

    /// Deletes the profile that sign-in windows share.
    pub async fn clear_sign_in(&self) -> Result<(), BrowserError> {
        self.delete(profile::SIGN_IN.to_owned()).await
    }

    /// How many profiles belong to no account in `known` and to no window.
    pub async fn count_leftovers(&self, known: Vec<AccountId>) -> Result<usize, BrowserError> {
        self.blocking(move |base| Ok(profile::leftovers(base, &known)?.len()))
            .await
    }

    /// Deletes those, and returns how many went and how many could not.
    pub async fn delete_leftovers(
        &self,
        known: Vec<AccountId>,
    ) -> Result<(usize, usize), BrowserError> {
        self.blocking(move |base| {
            let found = profile::leftovers(base, &known)?;
            let deleted = found.iter().filter(|n| profile::delete(base, n).is_ok());
            let deleted = deleted.count();
            Ok((deleted, found.len() - deleted))
        })
        .await
    }

    /// With `discard`, the profile is deleted once the helper has left.
    fn start(&self, profile: &str, task: Task, discard: bool) -> Result<Session, BrowserError> {
        let helper = self
            .helper
            .as_deref()
            .ok_or_else(|| BrowserError::HelperMissing {
                path: HELPER_NAME.into(),
            })?;
        let (base, name) = (self.profiles.clone(), profile.to_owned());
        let folder = std::path::absolute(self.profiles.join(profile))
            .map_err(|error| BrowserError::Profile(error.kind()))?;
        let profile = folder
            .to_str()
            .ok_or(BrowserError::Profile(ErrorKind::InvalidFilename))?
            .to_owned();
        let request =
            protocol::encode(&Request { profile, task }).map_err(BrowserError::Protocol)?;

        let mut command = Command::new(helper);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        // These override the options the helper gives WebView2.
        for (name, _) in std::env::vars_os() {
            if name
                .to_string_lossy()
                .to_ascii_uppercase()
                .starts_with("WEBVIEW2_")
            {
                command.env_remove(name);
            }
        }
        #[cfg(windows)]
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        let mut child = command.spawn().map_err(|error| match error.kind() {
            ErrorKind::NotFound => BrowserError::HelperMissing {
                path: helper.to_owned(),
            },
            kind => BrowserError::HelperStart(kind),
        })?;
        let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(BrowserError::HelperStart(ErrorKind::BrokenPipe));
        };

        let (steps, receiver) = mpsc::channel(4);
        let supervisor = Supervisor {
            startup: self.startup,
            silence: self.silence,
        };
        let task = tokio::spawn(async move {
            let replies = read_replies(stdout);
            // The caller dropping its end means "close the window".
            let end = tokio::select! {
                end = supervisor.run(&mut stdin, &request, replies, &steps) => Some(end),
                () = steps.closed() => None,
            };
            drop(stdin);
            // A helper that is stuck or talking nonsense gets no time to close.
            if matches!(
                end,
                Some(Err(BrowserError::HelperHung | BrowserError::Protocol(_)))
            ) {
                let _ = child.start_kill();
            }
            let code = stop(&mut child).await;
            let end = end.map(|end| match end {
                Err(BrowserError::HelperExited { .. }) => Err(BrowserError::HelperExited { code }),
                end => end,
            });
            let cleared = !discard
                || tokio::task::spawn_blocking(move || profile::delete(&base, &name))
                    .await
                    .is_ok_and(|deleted| deleted.is_ok());
            // Sent only now, so the profile is free when the caller hears. What
            // else the end has to say, a cookie above all, comes first.
            if let Some(end) = end.map(|end| match end {
                Ok(Step::Closed) if !cleared => Err(BrowserError::NotCleared),
                end => end,
            }) {
                let _ = steps.send(end).await;
            }
        });
        Ok(Session {
            steps: receiver,
            task,
        })
    }
}

fn browse(cookie: &SecretString, url: &str) -> Result<Task, BrowserError> {
    if !policy::allows_page(url, false) {
        return Err(BrowserError::UrlNotAllowed);
    }
    let value = cookie.expose();
    if value.is_empty() || value.contains(|c: char| c == ';' || c.is_control()) {
        return Err(BrowserError::InvalidCookie);
    }
    Ok(Task::Browse {
        cookie: cookie.clone(),
        url: url.to_owned(),
    })
}

/// Waits until a browse window is open.
async fn opened(mut session: Session) -> Result<BrowserWindow, BrowserError> {
    let ended = match session.next().await? {
        Step::Unfilled => return Err(BrowserError::Protocol("unexpected message")),
        Step::Ready => None,
        // Closed before it finished opening.
        Step::Closed => Some(Ok(())),
        Step::SignedIn(_) => return Err(BrowserError::Protocol("unexpected sign-in")),
    };
    Ok(BrowserWindow { session, ended })
}

/// The helper receives the cookie, so it is only ever the one beside the
/// running program: never searched for on PATH or in the working directory.
fn beside(exe: std::io::Result<PathBuf>) -> Option<PathBuf> {
    exe.ok()?.parent().map(|dir| dir.join(HELPER_NAME))
}

/// Waits for the helper to leave, killing it if it will not.
async fn stop(child: &mut Child) -> Option<i32> {
    match timeout(CLOSING, child.wait()).await {
        Ok(status) => status.ok().and_then(|status| status.code()),
        Err(_) => {
            let _ = child.kill().await;
            None
        }
    }
}

/// Reading is its own task because a timeout must not lose half a message.
fn read_replies(mut stdout: ChildStdout) -> mpsc::Receiver<Result<Reply, ReadError>> {
    let (sender, receiver) = mpsc::channel(4);
    tokio::spawn(async move {
        loop {
            let reply = tokio::select! {
                reply = protocol::read_async(&mut stdout) => reply,
                () = sender.closed() => return,
            };
            let failed = reply.is_err();
            if sender.send(reply).await.is_err() || failed {
                return;
            }
        }
    });
    receiver
}

enum Step {
    Ready,
    Unfilled,
    SignedIn(SecretString),
    Closed,
}

struct Supervisor {
    startup: Duration,
    silence: Duration,
}

impl Supervisor {
    /// Forwards `Ready` and returns how the window ended.
    async fn run(
        &self,
        stdin: &mut ChildStdin,
        request: &[u8],
        mut replies: mpsc::Receiver<Result<Reply, ReadError>>,
        steps: &mpsc::Sender<Result<Step, BrowserError>>,
    ) -> Result<Step, BrowserError> {
        let deadline = Instant::now() + self.startup;
        // A helper that has exited or will not read is reported by the replies
        // or the deadline, which say more than the failed write.
        let _ = timeout_at(deadline, stdin.write_all(request)).await;
        let mut ready = false;
        let mut missed = false;
        loop {
            let wait_until = if ready {
                Instant::now() + self.silence
            } else {
                deadline
            };
            let reply = match timeout_at(wait_until, replies.recv()).await {
                Ok(reply) => reply,
                Err(_) if ready && !missed => {
                    missed = true;
                    continue;
                }
                Err(_) => return Err(BrowserError::HelperHung),
            };
            missed = false;
            match reply {
                Some(Ok(Reply::Alive)) => {}
                Some(Ok(Reply::Ready)) if !ready => {
                    ready = true;
                    let _ = steps.send(Ok(Step::Ready)).await;
                }
                Some(Ok(Reply::Ready)) => return Err(BrowserError::Protocol("repeated message")),
                Some(Ok(Reply::Unfilled)) if ready => {
                    let _ = steps.send(Ok(Step::Unfilled)).await;
                }
                Some(Ok(Reply::Unfilled)) => {
                    return Err(BrowserError::Protocol("unexpected message"));
                }
                Some(Ok(Reply::SignedIn { cookie })) => return Ok(Step::SignedIn(cookie)),
                Some(Ok(Reply::Closed)) => return Ok(Step::Closed),
                Some(Ok(Reply::Failed(failure))) => return Err(failure.into()),
                Some(Err(ReadError::Invalid(what))) => return Err(BrowserError::Protocol(what)),
                // The exit code is filled in once the process has been waited for.
                Some(Err(ReadError::Ended)) | None => {
                    return Err(BrowserError::HelperExited { code: None });
                }
            }
        }
    }
}

impl From<Failure> for BrowserError {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::RuntimeMissing => Self::RuntimeMissing,
            Failure::RuntimeTooOld => Self::RuntimeTooOld,
            Failure::ProfileInUse => Self::ProfileInUse,
            Failure::Profile => Self::Profile(ErrorKind::Other),
            Failure::Window(code) => Self::Window { code },
            Failure::BrowserCrashed => Self::BrowserCrashed,
            Failure::BadRequest => Self::Protocol("request refused"),
        }
    }
}

struct Session {
    steps: mpsc::Receiver<Result<Step, BrowserError>>,
    task: JoinHandle<()>,
}

impl Session {
    async fn next(&mut self) -> Result<Step, BrowserError> {
        self.steps
            .recv()
            .await
            .unwrap_or(Err(BrowserError::HelperExited { code: None }))
    }
}

/// An open window. Dropping it closes the window.
pub struct BrowserWindow {
    session: Session,
    ended: Option<Result<(), BrowserError>>,
}

impl BrowserWindow {
    /// Waits for the window to end: `Ok` when it was closed, an error when the
    /// helper failed. Cancelling the wait leaves the window open.
    pub async fn closed(&mut self) -> Result<(), BrowserError> {
        if let Some(ended) = &self.ended {
            return ended.clone();
        }
        let ended = self.session.next().await.map(drop);
        self.ended = Some(ended.clone());
        ended
    }

    /// Closes the window and waits until its profile is free.
    pub async fn close(self) {
        let Session { steps, task } = self.session;
        drop(steps);
        // Fails only if the runtime is shutting down, which kills the helper.
        let _ = task.await;
    }
}

impl std::fmt::Debug for BrowserWindow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BrowserWindow")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn without_the_programs_folder_no_helper_is_started() {
        assert_eq!(beside(Err(ErrorKind::NotFound.into())), None);
        let mut host = BrowserHost::new("profiles", None);
        host.helper = beside(Err(ErrorKind::NotFound.into()));
        assert_eq!(
            host.sign_in().await.unwrap_err(),
            BrowserError::HelperMissing {
                path: HELPER_NAME.into()
            }
        );
    }
}
