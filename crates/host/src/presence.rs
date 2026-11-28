//! Whether you are at a desktop app right now.
//!
//! A desktop app says so (`client.presence`) while its window is focused and
//! has had input in the last few minutes, again every minute, and says when
//! that stops. While any connection is present, phones are not notified:
//! what a notification would say is already in front of you.
//!
//! It never outlives what backs it: a connection that closes is forgotten,
//! and one that goes silent (a frozen app, a sleeping laptop on a relay
//! tunnel that hasn't dropped yet) counts for [`TTL`] and no longer.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long one "present" lasts without being said again.
pub const TTL: Duration = Duration::from_secs(150);

#[derive(Default)]
pub struct Presence {
    next: AtomicU64,
    /// When each present connection last said so.
    present: Mutex<HashMap<u64, Instant>>,
}

impl Presence {
    /// An id for a new connection.
    pub fn connection(&self) -> u64 {
        self.next.fetch_add(1, Ordering::Relaxed)
    }

    pub fn set(&self, conn: u64, active: bool) {
        self.set_at(conn, active, Instant::now())
    }

    fn set_at(&self, conn: u64, active: bool, now: Instant) {
        let mut p = self.present.lock().unwrap();
        if active {
            p.insert(conn, now);
        } else {
            p.remove(&conn);
        }
    }

    /// The connection closed.
    pub fn gone(&self, conn: u64) {
        self.present.lock().unwrap().remove(&conn);
    }

    /// Someone is at a desktop app.
    pub fn anyone(&self) -> bool {
        self.anyone_at(Instant::now())
    }

    fn anyone_at(&self, now: Instant) -> bool {
        let mut p = self.present.lock().unwrap();
        p.retain(|_, at| now.saturating_duration_since(*at) < TTL);
        !p.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn present_until_told_otherwise_closed_or_silent_too_long() {
        let p = Presence::default();
        let (a, b) = (p.connection(), p.connection());
        assert_ne!(a, b);
        let t0 = Instant::now();
        assert!(!p.anyone_at(t0));
        p.set_at(a, true, t0);
        p.set_at(b, true, t0);
        assert!(p.anyone_at(t0));
        p.set_at(a, false, t0);
        assert!(p.anyone_at(t0), "the other desktop is still in use");
        p.gone(b);
        assert!(!p.anyone_at(t0));
        // Said once and never again: it lapses.
        p.set_at(a, true, t0);
        assert!(p.anyone_at(t0 + TTL - Duration::from_secs(1)));
        assert!(!p.anyone_at(t0 + TTL));
        // Said again in time: it holds.
        p.set_at(a, true, t0);
        p.set_at(a, true, t0 + Duration::from_secs(60));
        assert!(p.anyone_at(t0 + TTL + Duration::from_secs(30)));
    }
}
