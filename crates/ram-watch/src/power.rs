//! [`PowerControl`] for Windows. A request lasts as long as the thread that
//! made it, so one thread of its own makes them all.

use std::sync::mpsc::{Sender, channel};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use ram_core::power::{PowerControl, Wake};

use crate::win;

type Request = (Wake, Sender<bool>);

#[derive(Default)]
pub struct WindowsPower(Mutex<Option<Sender<Request>>>);

impl WindowsPower {
    pub fn new() -> Self {
        Self::default()
    }

    /// Ends when the sender is dropped, and the request with it.
    fn start() -> Option<Sender<Request>> {
        let (send, requests) = channel::<Request>();
        let thread = std::thread::Builder::new().name("keep-awake".to_owned());
        thread
            .spawn(move || {
                for (wake, reply) in requests {
                    // The caller may have given up.
                    let _ = reply.send(win::power::keep(wake));
                }
                win::power::keep(Wake::Released);
            })
            .ok()?;
        Some(send)
    }
}

impl PowerControl for WindowsPower {
    fn keep(&self, wake: Wake) -> bool {
        let mut thread = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if thread.is_none() {
            // Nothing to release before the first request.
            if wake == Wake::Released {
                return true;
            }
            *thread = Self::start();
        }
        let (reply, answer) = channel();
        let sent = thread
            .as_ref()
            .is_some_and(|t| t.send((wake, reply)).is_ok());
        sent && answer.recv_timeout(Duration::from_secs(1)) == Ok(true)
    }
}
