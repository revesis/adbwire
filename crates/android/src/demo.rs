//! Process-local rehearsal only. No enrolled keys, transport or real grants.
use adbwire_protocol::session::{Gate, Handle, Host, Limits, Phase, Purpose};
use jni::{
    JNIEnv,
    objects::JObject,
    sys::{jint, jlong, jlongArray},
};
use std::{
    sync::{LazyLock, Mutex},
    time::Duration,
};

const EXAMPLE: Host = Host([0xa5; 32]);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(i64)]
enum Status {
    Idle = 0,
    Pending,
    Active,
    Denied,
    Disconnected,
    Revoked,
    Expired,
    Cancelled,
}

struct Demo {
    gate: Gate,
    revision: i64,
    status: Status,
    prompt: Option<Handle>,
}

impl Demo {
    fn new() -> Self {
        Self {
            gate: Gate::new(
                [EXAMPLE],
                Limits {
                    prompt: Duration::from_secs(20),
                    session: Duration::from_secs(60),
                    grace: Duration::ZERO,
                },
            )
            .expect("positive demo limits"),
            revision: 1,
            status: Status::Idle,
            prompt: None,
        }
    }

    fn transition(&mut self, next: Status) {
        self.status = next;
        self.revision += 1;
        if next != Status::Pending {
            self.prompt = None;
        }
    }

    fn snapshot(&mut self, now: Duration) -> Option<[i64; 3]> {
        let slot = self.gate.snapshot(now).ok()?;
        let remaining = match slot {
            None => {
                if matches!(self.status, Status::Pending | Status::Active) {
                    self.transition(Status::Expired);
                }
                0
            }
            Some(s) => {
                if !matches!(
                    (self.status, s.phase),
                    (Status::Pending, Phase::Pending) | (Status::Active, Phase::Active)
                ) {
                    return None;
                }
                (s.deadline - now).as_millis().div_ceil(1000) as i64
            }
        };
        Some([self.status as i64, self.revision, remaining])
    }

    fn apply(&mut self, action: i32, revision: i64, now: Duration) -> Option<[i64; 3]> {
        let current = self.snapshot(now)?;
        // 0 reads state; 7 ends the rehearsal on navigation or pause. Old UI decisions
        // cannot act on a replacement request or revive an expired one.
        if action == 0 || (action != 7 && revision != self.revision) {
            return Some(current);
        }
        use Status::*;
        match action {
            1 if matches!(
                self.status,
                Idle | Denied | Disconnected | Expired | Cancelled
            ) =>
            {
                self.prompt = Some(self.gate.request(now, EXAMPLE, Purpose::Debug).ok()?);
                self.transition(Pending);
            }
            2 | 3 if self.status == Pending => {
                let grant = self
                    .gate
                    .decide(now, self.prompt.as_ref()?, action == 2)
                    .ok()?;
                // Never export the rehearsal grant to any application component.
                self.transition(if grant.is_some() { Active } else { Denied });
            }
            4 if self.status == Active => {
                self.gate.disconnect();
                self.transition(Disconnected);
            }
            5 if self.status != Revoked => {
                self.gate.revoke(EXAMPLE);
                self.transition(Revoked);
            }
            6 if self.status == Revoked => {
                self.gate = Self::new().gate;
                self.transition(Idle);
            }
            7 if matches!(self.status, Pending | Active) => {
                self.gate.disconnect();
                self.transition(Cancelled);
            }
            7 => (),
            _ => return None,
        }
        self.snapshot(now)
    }
}

static DEMO: LazyLock<Mutex<Demo>> = LazyLock::new(|| Mutex::new(Demo::new()));

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_adbwire_adbwire_NativeCore_demo(
    env: JNIEnv,
    _: JObject,
    action: jint,
    revision: jlong,
    elapsed_ms: jlong,
) -> jlongArray {
    let output = (|| {
        let now = Duration::from_millis(elapsed_ms.try_into().ok()?);
        let values = DEMO.lock().ok()?.apply(action, revision, now)?;
        let array = env.new_long_array(3).ok()?;
        env.set_long_array_region(&array, 0, &values).ok()?;
        Some(array.into_raw())
    })();
    output.unwrap_or(std::ptr::null_mut())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn t(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    #[test]
    fn stale_decision_cannot_approve_replacement_or_extend_deadline() {
        let mut d = Demo::new();
        assert_eq!(d.apply(1, 1, t(0)), Some([1, 2, 20]));
        assert_eq!(d.apply(2, 2, t(20)), Some([6, 3, 0]));
        assert_eq!(d.apply(1, 3, t(21)), Some([1, 4, 20]));
        assert_eq!(d.apply(2, 2, t(22)), Some([1, 4, 19]));
        assert_eq!(d.apply(2, 4, t(23)), Some([2, 5, 60]));
        assert_eq!(d.apply(2, 4, t(24)), Some([2, 5, 59]));
        assert_eq!(d.apply(0, 0, t(83)), Some([6, 6, 0]));
    }

    #[test]
    fn deny_disconnect_revoke_and_explicit_reset() {
        let mut d = Demo::new();
        for (action, status) in [
            (1, 1),
            (3, 3),
            (1, 1),
            (2, 2),
            (4, 4),
            (1, 1),
            (2, 2),
            (5, 5),
        ] {
            assert_eq!(d.apply(action, d.revision, t(0)).unwrap()[0], status);
        }
        assert!(d.apply(1, d.revision, t(1)).is_none());
        assert_eq!(d.apply(6, d.revision, t(2)).unwrap()[0], 0);
        assert!(d.apply(2, d.revision, t(3)).is_none());
    }

    #[test]
    fn pause_cancels_prompt_and_grant_without_resetting_revocation() {
        let mut d = Demo::new();
        for action in [1, 7, 1, 2, 7, 5, 7] {
            d.apply(action, d.revision, t(1)).unwrap();
            if action == 7 {
                assert!(matches!(d.status, Status::Cancelled | Status::Revoked));
            }
        }
        assert_eq!(d.status, Status::Revoked);
        assert!(d.apply(1, d.revision, t(0)).is_none());
    }
}
