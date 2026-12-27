//! Both directions of Quick Log In, without any drawing.

use std::sync::Arc;
use std::time::Duration;

use ram_core::quick_login::{DeviceInfo, LoginOffer, OfferStatus, QuickLoginCode};
use ram_core::{AccountId, ApiError, Explain, Explanation, SecretString};
use ram_engine::{Approval, Engine, EngineError};
use time::OffsetDateTime;
use tokio::sync::oneshot::{self, error::TryRecvError};
use tokio::task::JoinHandle;

use crate::app::App;
use crate::background::{Poster, update};
use crate::dialog::{Dialog, SecretInput};

pub(crate) const POLL_EVERY: Duration = Duration::from_secs(4);
/// An offer is short-lived, so a longer `Retry-After` would only stop the polling.
pub(crate) const LONGEST_PAUSE: Duration = Duration::from_secs(60);

// ---------------------------------------------------------------- approving

pub(crate) enum Step {
    Enter,
    LookingUp,
    Confirm(Box<Approval>),
    Approving(DeviceInfo),
    Approved,
    Declined,
}

/// Signing another device in with one of our accounts.
pub(crate) struct QuickLogin {
    pub serial: u64,
    pub account: AccountId,
    pub code: SecretInput,
    pub from_clipboard: bool,
    pub step: Step,
    pub error: Option<Explanation>,
    /// The code field or Decline was given the keyboard once.
    pub focused: bool,
    /// When the confirm step was first drawn, on the UI clock.
    pub asked_at: Option<f64>,
}

/// Seconds before Approve can be pressed, so that a second click meant for
/// "Look up code" cannot land on it.
pub(crate) const APPROVE_AFTER: f64 = 1.0;

/// Whether there is anything the user can recognise the device by.
pub(crate) fn identified(device: &DeviceInfo) -> bool {
    device.device.is_some() || device.location.is_some()
}

impl QuickLogin {
    /// The clipboard only fills the field, and only when it looks like a code.
    pub fn new(serial: u64, account: AccountId, clipboard: Option<SecretString>) -> Self {
        let code = clipboard.and_then(|text| QuickLoginCode::parse(text.expose()).ok());
        Self {
            serial,
            account,
            from_clipboard: code.is_some(),
            code: SecretInput(code.map(|c| c.expose().to_owned()).unwrap_or_default()),
            step: Step::Enter,
            error: None,
            focused: false,
            asked_at: None,
        }
    }
}

impl App {
    pub(crate) fn open_quick_login(&mut self, account: AccountId) {
        let clipboard = (self.platform.clipboard)();
        let serial = self.next_serial();
        self.dialog = Some(Dialog::QuickLogin(QuickLogin::new(
            serial, account, clipboard,
        )));
    }

    fn quick_login(&mut self, serial: u64) -> Option<&mut QuickLogin> {
        match &mut self.dialog {
            Some(Dialog::QuickLogin(dialog)) if dialog.serial == serial => Some(dialog),
            _ => None,
        }
    }

    /// Only for the "Look up" button, and for `Scene::QuickLoginConfirm` in the
    /// demo, which runs on a mock API.
    pub(crate) fn look_up(&mut self) {
        let Some(Dialog::QuickLogin(dialog)) = &mut self.dialog else {
            return;
        };
        if !matches!(dialog.step, Step::Enter | Step::Declined) {
            return;
        }
        let code = match QuickLoginCode::parse(&dialog.code.0) {
            Ok(code) => code,
            Err(error) => {
                dialog.error = Some(error.explain());
                return;
            }
        };
        dialog.code.clear();
        dialog.from_clipboard = false;
        dialog.error = None;
        dialog.step = Step::LookingUp;
        let (serial, account) = (dialog.serial, dialog.account);
        let engine = Arc::clone(&self.engine);
        self.background.read(async move {
            let found = engine.look_up_code(account, code).await;
            update(move |app| {
                let Some(dialog) = app.quick_login(serial) else {
                    return;
                };
                match found {
                    Ok(approval) => {
                        dialog.step = Step::Confirm(Box::new(approval));
                        // Decline takes the keyboard.
                        dialog.focused = false;
                        dialog.asked_at = None;
                    }
                    Err(error) => {
                        dialog.step = Step::Enter;
                        dialog.error = Some(error.explain());
                    }
                }
            })
        });
    }

    /// Only for the "Approve" button.
    pub(crate) fn approve(&mut self) {
        let Some(Dialog::QuickLogin(dialog)) = &mut self.dialog else {
            return;
        };
        let approval = match std::mem::replace(&mut dialog.step, Step::Enter) {
            Step::Confirm(approval) if identified(approval.device()) => *approval,
            other => {
                dialog.step = other;
                return;
            }
        };
        dialog.step = Step::Approving(approval.device().clone());
        let serial = dialog.serial;
        let engine = Arc::clone(&self.engine);
        self.background.read(async move {
            let done = engine.approve_code(approval).await;
            update(move |app| {
                let Some(dialog) = app.quick_login(serial) else {
                    // The dialog was closed, but the user still has to know.
                    match done {
                        Ok(()) => app.info("The other device was approved."),
                        Err(error) => app.report(&error),
                    }
                    return;
                };
                match done {
                    Ok(()) => dialog.step = Step::Approved,
                    Err(error) => {
                        dialog.step = Step::Enter;
                        dialog.error = Some(error.explain());
                    }
                }
            })
        });
    }

    /// Drops the approval. Nothing is sent.
    pub(crate) fn decline(&mut self) {
        if let Some(Dialog::QuickLogin(dialog)) = &mut self.dialog
            && matches!(dialog.step, Step::Confirm(_))
        {
            dialog.step = Step::Declined;
        }
    }
}

// ------------------------------------------------------------------- adding

pub(crate) enum AddStep {
    Creating,
    Waiting {
        code: SecretString,
        expires_at: OffsetDateTime,
        /// `Some` once another device entered the code, with the name it gave.
        linked: Option<Option<String>>,
    },
    Finishing,
    Done(AccountId),
    Expired,
    Cancelled,
    Failed(Explanation),
}

/// Adding an account by letting another device approve us.
pub(crate) struct AddAccount {
    pub serial: u64,
    pub step: AddStep,
    /// Why the last check failed. Checking goes on.
    pub problem: Option<Explanation>,
    /// Seconds the code had when it was first shown, for the expiry bar.
    pub lifetime: Option<i64>,
    /// Dropping this cancels the offer.
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl AddAccount {
    /// Cancels the offer. The handle finishes when that is done.
    pub fn close(self) -> JoinHandle<()> {
        drop(self.stop);
        self.task
    }
}

impl App {
    pub(crate) fn open_add_account(&mut self) {
        let serial = self.next_serial();
        let (stop, stopped) = oneshot::channel();
        let task = self.background.runtime.spawn(run_offer(
            Arc::clone(&self.engine),
            self.background.poster.clone(),
            serial,
            stopped,
        ));
        self.dialog = Some(Dialog::AddAccount(AddAccount {
            serial,
            step: AddStep::Creating,
            problem: None,
            lifetime: None,
            stop,
            task,
        }));
    }

    fn add_account(&mut self, serial: u64) -> Option<&mut AddAccount> {
        match &mut self.dialog {
            Some(Dialog::AddAccount(dialog)) if dialog.serial == serial => Some(dialog),
            _ => None,
        }
    }
}

fn show(poster: &Poster, serial: u64, step: AddStep) {
    poster.post(update(move |app| {
        if let Some(dialog) = app.add_account(serial) {
            dialog.step = step;
            dialog.problem = None;
        }
    }));
}

/// Owns the offer from creation until it is redeemed or cancelled.
pub(crate) async fn run_offer(
    engine: Arc<Engine>,
    poster: Poster,
    serial: u64,
    mut stopped: oneshot::Receiver<()>,
) {
    let offer = match engine.create_offer().await {
        Ok(offer) => offer,
        Err(error) => return show(&poster, serial, AddStep::Failed(error.explain())),
    };
    show(&poster, serial, waiting(&offer, None));
    let mut pause = POLL_EVERY;
    loop {
        tokio::select! {
            biased;
            _ = &mut stopped => {
                // Nothing to tell the user: an offer left behind expires by itself.
                let _ = engine.cancel_offer(offer).await;
                return;
            }
            () = tokio::time::sleep(pause) => {}
        }
        pause = POLL_EVERY;
        let polled = engine.poll_offer(&offer).await;
        // The dialog may have been closed while the answer was on its way, and
        // then an approval must not add the account.
        if !matches!(stopped.try_recv(), Err(TryRecvError::Empty)) {
            let _ = engine.cancel_offer(offer).await;
            return;
        }
        match polled {
            Ok(OfferStatus::Created) => show(&poster, serial, waiting(&offer, None)),
            Ok(OfferStatus::UserLinked { account_name }) => {
                show(&poster, serial, waiting(&offer, Some(account_name)));
            }
            Ok(OfferStatus::Validated) => break,
            Ok(OfferStatus::Cancelled) => return show(&poster, serial, AddStep::Cancelled),
            Ok(OfferStatus::Expired) => return show(&poster, serial, AddStep::Expired),
            Err(error) => {
                if let EngineError::Api(ApiError::RateLimited {
                    retry_after: Some(wait),
                }) = &error
                {
                    pause = (*wait).clamp(POLL_EVERY, LONGEST_PAUSE);
                }
                let why = error.explain();
                poster.post(update(move |app| {
                    if let Some(dialog) = app.add_account(serial) {
                        dialog.problem = Some(why);
                    }
                }));
            }
        }
    }
    show(&poster, serial, AddStep::Finishing);
    let added = engine.finish_offer(offer).await;
    poster.post(update(move |app| {
        let step = match &added {
            Ok(id) => AddStep::Done(*id),
            Err(error) => AddStep::Failed(error.explain()),
        };
        let shown = app.add_account(serial).map(|dialog| dialog.step = step);
        match app.saved(added) {
            Some(id) => app.selection.set(id),
            // Without the dialog a failure would otherwise go unseen.
            None if shown.is_none() => app.info("The new account was not added."),
            None => {}
        }
        app.refetch();
    }));
}

fn waiting(offer: &LoginOffer, linked: Option<Option<String>>) -> AddStep {
    AddStep::Waiting {
        code: offer.code.expose().into(),
        expires_at: offer.expires_at,
        linked,
    }
}
