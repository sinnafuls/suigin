//! Runs engine calls off the UI thread and brings the results back.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, OnceLock};

use eframe::egui;
use tokio::runtime::Handle;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

use crate::app::App;

/// A change to apply on the UI thread.
pub(crate) type Update = Box<dyn FnOnce(&mut App) + Send>;
type Job = Pin<Box<dyn Future<Output = ()> + Send>>;

pub(crate) fn update(apply: impl FnOnce(&mut App) + Send + 'static) -> Update {
    Box::new(apply)
}

#[derive(Clone)]
pub(crate) struct Poster {
    sender: Sender<Update>,
    window: Arc<OnceLock<egui::Context>>,
}

impl Poster {
    pub fn post(&self, change: Update) {
        // Fails only when the window is gone.
        if self.sender.send(change).is_ok()
            && let Some(window) = self.window.get()
        {
            window.request_repaint();
        }
    }
}

pub(crate) struct Background {
    pub runtime: Handle,
    pub poster: Poster,
    received: Receiver<Update>,
    writes: UnboundedSender<Job>,
    /// Calls started and not yet answered.
    pub busy: Arc<AtomicUsize>,
    pub writing: Arc<AtomicUsize>,
}

impl Background {
    pub fn new(runtime: Handle) -> Self {
        let (sender, received) = channel();
        let (writes, mut queue) = unbounded_channel::<Job>();
        // One at a time, so that a later change can never be overtaken.
        runtime.spawn(async move {
            while let Some(job) = queue.recv().await {
                job.await;
            }
        });
        Self {
            runtime,
            poster: Poster {
                sender,
                window: Arc::default(),
            },
            received,
            writes,
            busy: Arc::default(),
            writing: Arc::default(),
        }
    }

    pub fn attach(&self, window: &egui::Context) {
        // Only the first window counts, and there is only one.
        let _ = self.poster.window.set(window.clone());
    }

    /// The window, once there is one.
    pub fn window(&self) -> Option<egui::Context> {
        self.poster.window.get().cloned()
    }

    pub fn next(&self) -> Option<Update> {
        self.received.try_recv().ok()
    }

    /// For calls that change nothing. They may finish in any order.
    pub fn read(&self, work: impl Future<Output = Update> + Send + 'static) {
        let (poster, busy) = (self.poster.clone(), Arc::clone(&self.busy));
        busy.fetch_add(1, Ordering::SeqCst);
        self.runtime.spawn(async move {
            poster.post(work.await);
            busy.fetch_sub(1, Ordering::SeqCst);
        });
    }

    /// For calls that change saved data. They run in the order they were made.
    pub fn write(&self, work: impl Future<Output = Update> + Send + 'static) {
        let (poster, busy) = (self.poster.clone(), Arc::clone(&self.busy));
        let writing = Arc::clone(&self.writing);
        busy.fetch_add(1, Ordering::SeqCst);
        writing.fetch_add(1, Ordering::SeqCst);
        let job = Box::pin(async move {
            let change = work.await;
            writing.fetch_sub(1, Ordering::SeqCst);
            poster.post(change);
            busy.fetch_sub(1, Ordering::SeqCst);
        });
        // Fails only when the runtime is shutting down.
        let _ = self.writes.send(job);
    }
}
