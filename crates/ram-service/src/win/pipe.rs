//! The named pipe between an administrator's command and the service: one
//! request and one answer per connection, each one line.

use std::os::windows::io::AsRawHandle;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeServer, PipeMode, ServerOptions};
use tokio::sync::watch;
use zeroize::Zeroizing;

use super::security::Descriptor;
use crate::protocol::{Answer, LARGEST, Request};

pub(crate) const NAME: &str = r"\\.\pipe\SuiginService";
/// Only administrators and the system may connect.
pub(crate) const ACCESS: &str = "D:P(A;;GA;;;SY)(A;;GA;;;BA)";
/// How long one connection may take.
const PATIENCE: Duration = Duration::from_secs(5);

/// The one instance of the pipe. Fails when the name is taken already.
pub(crate) fn listen(name: &str, access: &str) -> Result<NamedPipeServer, String> {
    let descriptor = Descriptor::new(access)?;
    let mut attributes = descriptor.attributes();
    let mut options = ServerOptions::new();
    options
        .pipe_mode(PipeMode::Byte)
        .first_pipe_instance(true)
        .reject_remote_clients(true)
        .max_instances(1);
    // SAFETY: `attributes` and the descriptor it points to outlive the call.
    unsafe { options.create_with_security_attributes_raw(name, (&raw mut attributes).cast()) }
        .map_err(|error| format!("The pipe could not be made: {error}"))
}

/// [`listen`], tried again after `pause` while the name is taken: whoever holds
/// it must not be able to end the service. `None` when told to stop.
pub(crate) async fn listen_when_free(
    name: &str,
    access: &str,
    pause: Duration,
    stop: &mut watch::Receiver<bool>,
    taken: impl FnOnce(),
) -> Option<NamedPipeServer> {
    let mut taken = Some(taken);
    while !*stop.borrow_and_update() {
        if let Ok(server) = listen(name, access) {
            return Some(server);
        }
        if let Some(say) = taken.take() {
            say();
        }
        tokio::select! {
            () = tokio::time::sleep(pause) => {}
            changed = stop.changed() => if changed.is_err() {
                return None;
            },
        }
    }
    None
}

/// One line of at most `LARGEST` bytes. Read straight into the buffer that is
/// wiped, as it can hold the token.
async fn line(mut from: impl tokio::io::AsyncRead + Unpin) -> std::io::Result<Zeroizing<Vec<u8>>> {
    let mut bytes = Zeroizing::new(vec![0; LARGEST + 1]);
    let mut held = 0;
    while held < bytes.len() {
        let read = from.read(&mut bytes[held..]).await?;
        if read == 0 {
            break;
        }
        let end = bytes[held..held + read].iter().position(|&b| b == b'\n');
        held += end.map_or(read, |at| at + 1);
        if end.is_some() {
            break;
        }
    }
    bytes.truncate(held);
    Ok(bytes)
}

/// Answers one connection after another until `stop` says so. `judge` gets the
/// request as it came.
pub(crate) async fn serve(
    mut server: NamedPipeServer,
    mut stop: watch::Receiver<bool>,
    mut judge: impl FnMut(&[u8]) -> Answer,
) {
    while !*stop.borrow_and_update() {
        tokio::select! {
            connected = server.connect() => {
                if connected.is_ok() {
                    let one = async {
                        let request = line(&mut server).await?;
                        let mut answer = serde_json::to_vec(&judge(&request))?;
                        answer.push(b'\n');
                        server.write_all(&answer).await?;
                        // Until the other end has read it and gone.
                        server.read(&mut [0]).await
                    };
                    // A client that is slow or gone is simply dropped.
                    let _ = tokio::time::timeout(PATIENCE, one).await;
                }
                if server.disconnect().is_err() {
                    tokio::time::sleep(PATIENCE).await;
                }
            }
            changed = stop.changed() => {
                if changed.is_err() {
                    return;
                }
            }
        }
    }
}

/// Sends one request. With `service`, the pipe's server must be that process:
/// anybody can make a pipe of this name while the service is not running, and
/// must not be handed the token.
pub(crate) fn ask(name: &str, request: &Request, service: Option<u32>) -> Result<Answer, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| error.to_string())?;
    runtime.block_on(exchange(name, request, service))
}

pub(crate) async fn exchange(
    name: &str,
    request: &Request,
    service: Option<u32>,
) -> Result<Answer, String> {
    let failed = |error: std::io::Error| format!("The service did not answer: {error}");
    let mut pipe = ClientOptions::new().open(name).map_err(failed)?;
    if let Some(expected) = service {
        let mut process = 0;
        // SAFETY: the handle is the open pipe; `process` is a live local.
        let asked = unsafe {
            windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId(
                pipe.as_raw_handle(),
                &mut process,
            )
        };
        if asked == 0 || process != expected {
            return Err("Something else holds the service's pipe. Nothing was sent.".to_owned());
        }
    }
    let mut bytes = Zeroizing::new(serde_json::to_vec(request).map_err(|e| e.to_string())?);
    bytes.push(b'\n');
    let talk = async {
        pipe.write_all(&bytes).await?;
        line(&mut pipe).await
    };
    let answer = tokio::time::timeout(PATIENCE, talk)
        .await
        .map_err(|_| "The service did not answer in time.".to_owned())?
        .map_err(failed)?;
    serde_json::from_slice(&answer).map_err(|_| "The service's answer was not understood.".into())
}

#[cfg(test)]
#[path = "pipe_tests.rs"]
mod tests;
