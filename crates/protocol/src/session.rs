//! One phone-owned, exclusive, ask-every-time gate per user-started service run.
//! Inputs are local events, NOT messages a remote peer can send.
use std::{collections::HashSet, sync::Arc, time::Duration};

/// SHA-256 of a raw Ed25519 key, obtained from independently verified peer evidence.
/// A claimed ID from the relay is never sufficient.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Host(pub [u8; 32]);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Debug,
    Pair,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Pending,
    Active,
    Recovering,
}

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub prompt: Duration,
    pub session: Duration,
    pub grace: Duration,
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("service stopped")]
    Stopped,
    #[error("host is not trusted")]
    Untrusted,
    #[error("exclusive slot occupied")]
    Busy,
    #[error("stale local operation")]
    Stale,
    #[error("invalid session transition")]
    Phase,
    #[error("peer does not match session")]
    Peer,
    #[error("invalid or overflowing time limit")]
    Limit,
    #[error("local clock moved backwards")]
    Clock,
}

/// Local correlation only. Pointer identity prevents reuse across service runs.
/// Never serialize a handle or treat it as peer authentication.
#[derive(Clone)]
pub struct Handle(Arc<()>);

impl Handle {
    fn fresh() -> Self {
        Self(Arc::new(()))
    }
}

struct Slot {
    host: Host,
    purpose: Purpose,
    phase: Phase,
    handle: Handle,
    deadline: Duration,
    session_end: Duration,
}

#[derive(Clone, Copy)]
pub struct Snapshot {
    pub host: Host,
    pub purpose: Purpose,
    pub phase: Phase,
    /// Current phase deadline, exclusive, on the same clock as the input.
    pub deadline: Duration,
}

pub struct Gate {
    trusted: HashSet<Host>,
    limits: Limits,
    slot: Option<Slot>,
    stopped: bool,
    last: Duration,
}

impl Gate {
    /// Supply only phone-approved host identities, never the relay membership list.
    pub fn new(trusted: impl IntoIterator<Item = Host>, limits: Limits) -> Result<Self, Error> {
        if limits.prompt.is_zero() || limits.session.is_zero() {
            return Err(Error::Limit);
        }
        Ok(Self {
            trusted: trusted.into_iter().collect(),
            limits,
            slot: None,
            stopped: false,
            last: Duration::ZERO,
        })
    }

    /// Use local monotonic elapsed time including suspend. Drive from timers as
    /// well as callbacks. The owner must close streams when a grant ends.
    pub fn snapshot(&mut self, now: Duration) -> Result<Option<Snapshot>, Error> {
        self.advance(now)?;
        Ok(self.slot.as_ref().map(|s| Snapshot {
            host: s.host,
            purpose: s.purpose,
            phase: s.phase,
            deadline: s.deadline,
        }))
    }

    fn advance(&mut self, now: Duration) -> Result<(), Error> {
        if self.stopped {
            return Err(Error::Stopped);
        }
        if now < self.last {
            self.stop();
            return Err(Error::Clock);
        }
        self.last = now;
        if self.slot.as_ref().is_some_and(|s| now >= s.deadline) {
            self.disconnect();
        }
        Ok(())
    }

    fn current(
        &mut self,
        now: Duration,
        handle: &Handle,
        phase: Phase,
    ) -> Result<&mut Slot, Error> {
        self.advance(now)?;
        let slot = self.slot.as_mut().ok_or(Error::Stale)?;
        if !Arc::ptr_eq(&slot.handle.0, &handle.0) {
            return Err(Error::Stale);
        }
        if slot.phase != phase {
            return Err(Error::Phase);
        }
        Ok(slot)
    }

    /// The host must already have authenticated independently of enrollment.
    pub fn request(
        &mut self,
        now: Duration,
        host: Host,
        purpose: Purpose,
    ) -> Result<Handle, Error> {
        self.advance(now)?;
        if !self.trusted.contains(&host) {
            return Err(Error::Untrusted);
        }
        if self.slot.is_some() {
            return Err(Error::Busy);
        }
        let deadline = now.checked_add(self.limits.prompt).ok_or(Error::Limit)?;
        let handle = Handle::fresh();
        self.slot = Some(Slot {
            host,
            purpose,
            phase: Phase::Pending,
            handle: handle.clone(),
            deadline,
            session_end: Duration::ZERO,
        });
        Ok(handle)
    }

    /// Only the phone's local approval callback may call this.
    pub fn decide(
        &mut self,
        now: Duration,
        prompt: &Handle,
        approve: bool,
    ) -> Result<Option<Handle>, Error> {
        let duration = self.limits.session;
        let slot = self.current(now, prompt, Phase::Pending)?;
        if !approve {
            self.disconnect();
            return Ok(None);
        }
        slot.session_end = now.checked_add(duration).ok_or(Error::Limit)?;
        slot.deadline = slot.session_end;
        slot.phase = Phase::Active;
        slot.handle = Handle::fresh();
        Ok(Some(slot.handle.clone()))
    }

    /// Recheck immediately before use. This does not validate the local endpoint.
    pub fn authorize(
        &mut self,
        now: Duration,
        active: &Handle,
        peer: Host,
    ) -> Result<Purpose, Error> {
        let slot = self.current(now, active, Phase::Active)?;
        if slot.host != peer {
            self.disconnect();
            return Err(Error::Peer);
        }
        Ok(slot.purpose)
    }

    /// Only a network interruption can enter recovery. Pairing is never resumed.
    pub fn interrupted(&mut self, now: Duration, active: &Handle) -> Result<Option<Handle>, Error> {
        let grace = self.limits.grace;
        let slot = self.current(now, active, Phase::Active)?;
        if slot.purpose == Purpose::Pair || grace.is_zero() {
            self.disconnect();
            return Ok(None);
        }
        slot.phase = Phase::Recovering;
        slot.deadline = now.saturating_add(grace).min(slot.session_end);
        slot.handle = Handle::fresh();
        Ok(Some(slot.handle.clone()))
    }

    /// Only after fresh peer authentication and local endpoint revalidation.
    pub fn resume(&mut self, now: Duration, attempt: &Handle, peer: Host) -> Result<Handle, Error> {
        let slot = self.current(now, attempt, Phase::Recovering)?;
        if slot.host != peer {
            self.disconnect();
            return Err(Error::Peer);
        }
        slot.phase = Phase::Active;
        slot.deadline = slot.session_end;
        slot.handle = Handle::fresh();
        Ok(slot.handle.clone())
    }

    /// Phone-local cancellation of the current slot, including pending recovery.
    pub fn disconnect(&mut self) {
        self.slot = None;
    }

    pub fn revoke(&mut self, host: Host) {
        self.trusted.remove(&host);
        if self.slot.as_ref().is_some_and(|s| s.host == host) {
            self.disconnect();
        }
    }

    pub fn stop(&mut self) {
        self.disconnect();
        self.stopped = true;
    }
}
