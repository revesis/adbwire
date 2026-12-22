use adbwire_protocol::session::{Error, Gate, Handle, Host, Limits, Phase, Purpose};
use std::time::Duration as D;

const A: Host = Host([1; 32]);
const B: Host = Host([2; 32]);
const fn t(seconds: u64) -> D {
    D::from_secs(seconds)
}

fn limits() -> Limits {
    Limits {
        prompt: t(5),
        session: t(30),
        grace: t(6),
    }
}
fn gate() -> Gate {
    Gate::new([A, B], limits()).unwrap()
}
fn start(g: &mut Gate, purpose: Purpose) -> Handle {
    let prompt = g.request(t(0), A, purpose).unwrap();
    g.decide(t(1), &prompt, true).unwrap().unwrap()
}

#[test]
fn trust_is_not_approval_and_slot_is_exclusive() {
    let mut g = gate();
    assert!(matches!(
        g.request(t(0), Host([3; 32]), Purpose::Debug),
        Err(Error::Untrusted)
    ));
    let pending = g.request(t(1), A, Purpose::Debug).unwrap();
    assert_eq!(g.authorize(t(1), &pending, A), Err(Error::Phase));
    assert!(matches!(
        g.request(t(1), B, Purpose::Debug),
        Err(Error::Busy)
    ));
    assert!(g.decide(t(2), &pending, false).unwrap().is_none());
    let newer = g.request(t(2), B, Purpose::Pair).unwrap();
    assert!(matches!(g.decide(t(3), &pending, true), Err(Error::Stale)));
    let active = g.decide(t(3), &newer, true).unwrap().unwrap();
    assert!(matches!(
        g.request(t(3), A, Purpose::Debug),
        Err(Error::Busy)
    ));
    assert_eq!(g.authorize(t(3), &active, B), Ok(Purpose::Pair));
    assert!(g.interrupted(t(4), &active).unwrap().is_none());
    assert!(g.snapshot(t(4)).unwrap().is_none());
}

#[test]
fn expired_prompt_and_old_run_cannot_approve_a_new_request() {
    let mut first = gate();
    let old = first.request(t(0), A, Purpose::Debug).unwrap();
    assert!(matches!(first.decide(t(5), &old, true), Err(Error::Stale)));
    let pending = first.request(t(6), A, Purpose::Debug).unwrap();
    first.stop();
    assert!(matches!(
        first.decide(t(6), &pending, true),
        Err(Error::Stopped)
    ));
    assert!(matches!(
        first.request(t(7), A, Purpose::Debug),
        Err(Error::Stopped)
    ));
    let mut next = gate();
    let new = next.request(t(0), A, Purpose::Debug).unwrap();
    assert!(matches!(
        next.decide(t(1), &pending, true),
        Err(Error::Stale)
    ));
    assert!(next.decide(t(1), &new, true).unwrap().is_some());
}

#[test]
fn recovery_rotates_handles_and_preserves_the_original_deadline() {
    let mut g = gate();
    let active = start(&mut g, Purpose::Debug);
    let attempt = g.interrupted(t(10), &active).unwrap().unwrap();
    let status = g.snapshot(t(10)).unwrap().unwrap();
    assert_eq!(status.phase, Phase::Recovering);
    assert_eq!(status.deadline, t(16));
    assert!(matches!(
        g.request(t(10), B, Purpose::Debug),
        Err(Error::Busy)
    ));
    assert_eq!(g.authorize(t(11), &attempt, A), Err(Error::Phase));
    let fresh = g.resume(t(12), &attempt, A).unwrap();
    assert!(matches!(g.interrupted(t(12), &active), Err(Error::Stale)));
    assert_eq!(g.authorize(t(13), &fresh, A), Ok(Purpose::Debug));
    let retry = g.interrupted(t(29), &fresh).unwrap().unwrap();
    assert!(matches!(g.resume(t(30), &attempt, A), Err(Error::Stale)));
    assert_eq!(g.snapshot(t(30)).unwrap().unwrap().deadline, t(31));
    assert!(matches!(g.resume(t(31), &retry, A), Err(Error::Stale)));
    assert!(g.snapshot(t(31)).unwrap().is_none());
}

#[test]
fn disconnect_stop_and_revoke_cancel_recovery() {
    for reason in ["disconnect", "stop", "revoke", "timeout", "wrong peer"] {
        let mut g = gate();
        let active = start(&mut g, Purpose::Debug);
        let recovery = g.interrupted(t(2), &active).unwrap().unwrap();
        match reason {
            "disconnect" => g.disconnect(),
            "stop" => g.stop(),
            "revoke" => g.revoke(A),
            "timeout" => assert!(g.snapshot(t(8)).unwrap().is_none()),
            _ => assert!(matches!(g.resume(t(3), &recovery, B), Err(Error::Peer))),
        }
        assert!(matches!(
            g.resume(if reason == "timeout" { t(8) } else { t(3) }, &recovery, A),
            Err(Error::Stopped | Error::Stale)
        ));
        if reason == "revoke" {
            assert!(matches!(
                g.request(t(8), A, Purpose::Debug),
                Err(Error::Untrusted)
            ));
        }
    }
}

#[test]
fn revoke_applies_to_pending_and_active_grants_only_for_that_host() {
    let mut g = gate();
    let pending = g.request(t(0), B, Purpose::Debug).unwrap();
    g.revoke(B);
    assert!(matches!(g.decide(t(0), &pending, true), Err(Error::Stale)));
    let active = start(&mut g, Purpose::Debug);
    g.revoke(B);
    assert_eq!(g.authorize(t(2), &active, A), Ok(Purpose::Debug));
    g.revoke(A);
    assert_eq!(g.authorize(t(2), &active, A), Err(Error::Stale));
}

#[test]
fn wrong_peer_or_expired_grant_ends_access_without_a_timer_tick() {
    let mut g = gate();
    let active = start(&mut g, Purpose::Debug);
    assert_eq!(g.authorize(t(2), &active, B), Err(Error::Peer));
    assert_eq!(g.authorize(t(2), &active, A), Err(Error::Stale));
    let mut g = gate();
    let active = start(&mut g, Purpose::Debug);
    assert_eq!(g.authorize(t(31), &active, A), Err(Error::Stale));
}

#[test]
fn a_delayed_callback_cannot_change_a_replacement_grant() {
    let mut g = gate();
    let old = start(&mut g, Purpose::Debug);
    let retry = g.interrupted(t(2), &old).unwrap().unwrap();
    g.disconnect();
    let prompt = g.request(t(2), B, Purpose::Pair).unwrap();
    let active = g.decide(t(3), &prompt, true).unwrap().unwrap();
    assert!(matches!(g.resume(t(3), &retry, A), Err(Error::Stale)));
    assert_eq!(g.authorize(t(3), &old, A), Err(Error::Stale));
    assert!(matches!(g.decide(t(3), &prompt, false), Err(Error::Stale)));
    assert_eq!(g.authorize(t(3), &active, B), Ok(Purpose::Pair));
}

#[test]
fn invalid_limits_and_clock_rollback_fail_closed() {
    assert!(matches!(
        Gate::new(
            [A],
            Limits {
                session: D::ZERO,
                ..limits()
            }
        ),
        Err(Error::Limit)
    ));
    let mut g = gate();
    assert!(matches!(
        g.request(D::MAX, A, Purpose::Debug),
        Err(Error::Limit)
    ));
    let mut g = gate();
    let active = start(&mut g, Purpose::Debug);
    assert_eq!(g.authorize(t(0), &active, A), Err(Error::Clock));
    assert_eq!(g.authorize(t(2), &active, A), Err(Error::Stopped));
    let mut g = Gate::new(
        [A],
        Limits {
            grace: D::ZERO,
            ..limits()
        },
    )
    .unwrap();
    let active = start(&mut g, Purpose::Debug);
    assert!(g.interrupted(t(1), &active).unwrap().is_none());
}
