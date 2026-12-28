//! Time, so that tests can move it.
//!
//! Steady time only moves forward, whatever is done to the PC's clock: waits
//! and limits are counted in it. Wall time is what the user's clock says.

use std::time::{Duration, Instant};

use time::OffsetDateTime;

/// One moment in both kinds of time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Now {
    /// Since some fixed point. Only differences mean anything.
    pub steady: Duration,
    /// With the local UTC offset, or UTC when Windows does not give it.
    pub local: OffsetDateTime,
}

pub trait Clock: Send + Sync {
    fn wall(&self) -> OffsetDateTime;
    fn steady(&self) -> Duration;

    fn now(&self) -> Now {
        Now {
            steady: self.steady(),
            local: self.wall(),
        }
    }
}

pub struct SystemClock(Instant);

impl Default for SystemClock {
    fn default() -> Self {
        Self(Instant::now())
    }
}

impl Clock for SystemClock {
    fn wall(&self) -> OffsetDateTime {
        OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc())
    }

    fn steady(&self) -> Duration {
        self.0.elapsed()
    }
}

/// For tests that give only a wall time: steady time is taken to follow it.
#[cfg(any(test, feature = "mock"))]
impl From<OffsetDateTime> for Now {
    fn from(wall: OffsetDateTime) -> Self {
        Self {
            steady: (wall - OffsetDateTime::UNIX_EPOCH)
                .try_into()
                .unwrap_or_default(),
            local: wall,
        }
    }
}

/// Stands still until a test moves it.
#[cfg(any(test, feature = "mock"))]
pub struct FakeClock(std::sync::Mutex<Now>);

#[cfg(any(test, feature = "mock"))]
impl FakeClock {
    pub fn new(wall: OffsetDateTime) -> Self {
        Self(std::sync::Mutex::new(Now {
            steady: Duration::ZERO,
            local: wall,
        }))
    }

    fn held(&self) -> std::sync::MutexGuard<'_, Now> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Time passing: both move.
    pub fn advance(&self, by: Duration) {
        let mut now = self.held();
        now.steady += by;
        now.local += by;
    }

    /// Someone changing the PC's clock: only wall time moves.
    pub fn set_wall(&self, wall: OffsetDateTime) {
        self.held().local = wall;
    }
}

#[cfg(any(test, feature = "mock"))]
impl Clock for FakeClock {
    fn wall(&self) -> OffsetDateTime {
        self.held().local
    }

    fn steady(&self) -> Duration {
        self.held().steady
    }
}
