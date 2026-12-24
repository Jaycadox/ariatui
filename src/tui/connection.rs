//! The TUI's link to the daemon: connecting, live, or disconnected and
//! retrying with backoff. Rendered as a header indicator, never a modal.

use std::time::{Duration, Instant};

const FIRST_RETRY: Duration = Duration::from_millis(500);
const MAX_RETRY: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Connecting,
    Live,
    Disconnected { since: Instant, error: String },
}

#[derive(Debug, Clone)]
pub struct Connection {
    status: Status,
    failures: u32,
    /// When to try again; `None` while connected or while an attempt is in flight.
    next_attempt: Option<Instant>,
}

impl Connection {
    pub fn new(now: Instant) -> Self {
        Self {
            status: Status::Connecting,
            failures: 0,
            next_attempt: Some(now),
        }
    }

    pub fn status(&self) -> &Status {
        &self.status
    }

    pub fn next_attempt(&self) -> Option<Instant> {
        self.next_attempt
    }

    pub fn attempt_due(&self, now: Instant) -> bool {
        self.next_attempt.is_some_and(|at| now >= at)
    }

    pub fn attempt_started(&mut self) {
        self.next_attempt = None;
    }

    pub fn connected(&mut self) {
        self.status = Status::Live;
        self.failures = 0;
        self.next_attempt = None;
    }

    pub fn failed(&mut self, now: Instant, error: impl Into<String>) {
        let since = match self.status {
            Status::Disconnected { since, .. } => since,
            Status::Connecting | Status::Live => now,
        };
        self.status = Status::Disconnected {
            since,
            error: error.into(),
        };
        let backoff = FIRST_RETRY.saturating_mul(1 << self.failures.min(4));
        self.next_attempt = Some(now + backoff.min(MAX_RETRY));
        self.failures += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backs_off_and_keeps_the_original_outage_time() {
        let start = Instant::now();
        let mut conn = Connection::new(start);
        assert!(conn.attempt_due(start));
        conn.attempt_started();
        assert!(!conn.attempt_due(start + MAX_RETRY));

        conn.failed(start, "refused");
        assert_eq!(conn.next_attempt(), Some(start + FIRST_RETRY));
        conn.attempt_started();
        let later = start + Duration::from_secs(1);
        conn.failed(later, "refused again");
        assert_eq!(conn.next_attempt(), Some(later + FIRST_RETRY * 2));
        assert!(matches!(conn.status(), Status::Disconnected { since, .. } if *since == start));

        for _ in 0..10 {
            conn.failed(later, "still down");
        }
        assert_eq!(conn.next_attempt(), Some(later + MAX_RETRY));

        conn.connected();
        assert_eq!(conn.status(), &Status::Live);
        assert_eq!(conn.next_attempt(), None);
    }
}
