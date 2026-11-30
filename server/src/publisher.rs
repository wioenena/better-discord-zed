//! Throttled, auto-reconnecting presence publisher (synchronous, clock injected).

use crate::presence::Presence;
use std::collections::VecDeque;
use std::time::{Duration, Instant};
use tracing::{debug, warn};

const MIN_SEND_INTERVAL: Duration = Duration::from_secs(2);
const WINDOW: Duration = Duration::from_secs(20);
const MAX_SENDS_PER_WINDOW: usize = 5;
const INITIAL_BACKOFF: Duration = Duration::from_secs(1);
const MAX_BACKOFF: Duration = Duration::from_secs(30);

pub trait PresenceSink: Send {
    fn connect(&mut self) -> anyhow::Result<()>;
    fn set(&mut self, p: &Presence) -> anyhow::Result<()>;
    fn clear(&mut self) -> anyhow::Result<()>;
    fn close(&mut self);
}

pub struct Publisher<S: PresenceSink> {
    sink: S,
    connected: bool,
    /// Outer `None` = nothing sent on this connection yet.
    last_sent: Option<Option<Presence>>,
    last_send_at: Option<Instant>,
    next_retry_at: Option<Instant>,
    backoff: Duration,
    /// Send attempts within the sliding window; survives reconnects.
    sends: VecDeque<Instant>,
    /// True after a failure until the next successful send (limits log noise).
    failing: bool,
}

impl<S: PresenceSink> Publisher<S> {
    pub fn new(sink: S) -> Self {
        Self {
            sink,
            connected: false,
            last_sent: None,
            last_send_at: None,
            next_retry_at: None,
            backoff: INITIAL_BACKOFF,
            sends: VecDeque::new(),
            failing: false,
        }
    }

    pub fn is_connected(&self) -> bool {
        self.connected
    }

    /// `desired == None` means "clear the activity".
    pub fn tick(&mut self, desired: Option<Presence>, now: Instant) {
        if !self.connected {
            if self.next_retry_at.is_some_and(|t| now < t) {
                return;
            }
            match self.sink.connect() {
                Ok(()) => {
                    self.connected = true;
                    self.next_retry_at = None;
                    // A fresh connection starts clean: resend immediately.
                    self.last_sent = None;
                    self.last_send_at = None;
                }
                Err(e) => {
                    self.note_failure("connect", &e);
                    self.schedule_retry(now);
                    return;
                }
            }
        }

        if self.last_sent.as_ref() == Some(&desired) {
            return;
        }
        if desired.is_none() && self.last_sent.is_none() {
            // Nothing was ever shown on this connection; nothing to clear.
            self.last_sent = Some(None);
            return;
        }
        if self
            .last_send_at
            .is_some_and(|t| now.saturating_duration_since(t) < MIN_SEND_INTERVAL)
        {
            return;
        }

        while self
            .sends
            .front()
            .is_some_and(|t| now.saturating_duration_since(*t) >= WINDOW)
        {
            self.sends.pop_front();
        }
        if self.sends.len() >= MAX_SENDS_PER_WINDOW {
            return;
        }

        let result = match &desired {
            Some(p) => self.sink.set(p),
            None => self.sink.clear(),
        };
        self.last_send_at = Some(now);
        self.sends.push_back(now);
        match result {
            Ok(()) => {
                self.last_sent = Some(desired);
                self.failing = false;
                self.backoff = INITIAL_BACKOFF;
            }
            Err(e) => {
                self.note_failure("send", &e);
                self.connected = false;
                self.sink.close();
                self.schedule_retry(now);
            }
        }
    }

    fn schedule_retry(&mut self, now: Instant) {
        self.next_retry_at = Some(now + self.backoff);
        self.backoff = (self.backoff * 2).min(MAX_BACKOFF);
    }

    fn note_failure(&mut self, what: &str, e: &anyhow::Error) {
        if self.failing {
            debug!("discord {what} failed: {e}");
        } else {
            warn!("discord {what} failed: {e}");
            self.failing = true;
        }
    }

    /// Best-effort clear, then close.
    pub fn shutdown(&mut self) {
        if self.connected {
            let _ = self.sink.clear();
            self.sink.close();
            self.connected = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct FakeSink {
        fail_connects: u32,
        fail_next_set: bool,
        fail_all_sets: bool,
        log: Arc<Mutex<Vec<String>>>,
    }

    impl FakeSink {
        fn log(&self) -> Vec<String> {
            self.log.lock().unwrap().clone()
        }
    }

    impl PresenceSink for FakeSink {
        fn connect(&mut self) -> anyhow::Result<()> {
            self.log.lock().unwrap().push("connect".into());
            if self.fail_connects > 0 {
                self.fail_connects -= 1;
                anyhow::bail!("no discord");
            }
            Ok(())
        }
        fn set(&mut self, p: &Presence) -> anyhow::Result<()> {
            if self.fail_all_sets || self.fail_next_set {
                self.fail_next_set = false;
                anyhow::bail!("broken pipe");
            }
            self.log.lock().unwrap().push(format!("set:{}", p.details.as_deref().unwrap_or("")));
            Ok(())
        }
        fn clear(&mut self) -> anyhow::Result<()> {
            self.log.lock().unwrap().push("clear".into());
            Ok(())
        }
        fn close(&mut self) {
            self.log.lock().unwrap().push("close".into());
        }
    }

    fn p(d: &str) -> Presence {
        Presence {
            details: Some(d.into()),
            state: Some("s".into()),
            large_image: None,
            large_text: None,
            small_image: None,
            small_text: None,
            start_unix_ms: Some(1),
            buttons: vec![],
        }
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn sends_on_first_tick_after_connect() {
        let sink = FakeSink::default();
        let mut pb = Publisher::new(sink.clone());
        pb.tick(Some(p("a")), Instant::now());
        assert!(pb.is_connected());
        assert_eq!(sink.log(), ["connect", "set:a"]);
    }

    #[test]
    fn does_not_resend_identical() {
        let sink = FakeSink::default();
        let mut pb = Publisher::new(sink.clone());
        let t0 = Instant::now();
        pb.tick(Some(p("a")), t0);
        pb.tick(Some(p("a")), t0 + ms(5000));
        assert_eq!(sink.log(), ["connect", "set:a"]);
    }

    #[test]
    fn throttles_to_one_send_per_2s() {
        let sink = FakeSink::default();
        let mut pb = Publisher::new(sink.clone());
        let t0 = Instant::now();
        pb.tick(Some(p("a")), t0);
        pb.tick(Some(p("b")), t0 + ms(500));
        pb.tick(Some(p("c")), t0 + ms(1000));
        assert_eq!(sink.log(), ["connect", "set:a"]);
        pb.tick(Some(p("c")), t0 + ms(2000));
        assert_eq!(sink.log(), ["connect", "set:a", "set:c"]);
    }

    #[test]
    fn publisher_connects_after_discord_appears() {
        let sink = FakeSink {
            fail_connects: 3,
            ..Default::default()
        };
        let mut pb = Publisher::new(sink.clone());
        let t0 = Instant::now();
        let n = |s: &FakeSink| s.log().iter().filter(|e| *e == "connect").count();
        pb.tick(Some(p("a")), t0);
        assert_eq!(n(&sink), 1);
        pb.tick(Some(p("a")), t0 + ms(500));
        assert_eq!(n(&sink), 1);
        pb.tick(Some(p("a")), t0 + ms(1000));
        assert_eq!(n(&sink), 2);
        pb.tick(Some(p("a")), t0 + ms(2999));
        assert_eq!(n(&sink), 2);
        pb.tick(Some(p("a")), t0 + ms(3000));
        assert_eq!(n(&sink), 3);
        pb.tick(Some(p("a")), t0 + ms(6999));
        assert_eq!(n(&sink), 3);
        assert!(!pb.is_connected());
        pb.tick(Some(p("a")), t0 + ms(7000));
        assert_eq!(n(&sink), 4);
        assert!(pb.is_connected());
        assert_eq!(sink.log().last().unwrap(), "set:a");
    }

    #[test]
    fn backoff_caps_at_30s() {
        let sink = FakeSink {
            fail_connects: u32::MAX,
            ..Default::default()
        };
        let mut pb = Publisher::new(sink.clone());
        let mut t = Instant::now();
        // delays: 1,2,4,8,16,30,30
        for d in [1u64, 2, 4, 8, 16, 30, 30] {
            pb.tick(None, t);
            let before = sink.log().len();
            pb.tick(None, t + Duration::from_secs(d) - ms(1));
            assert_eq!(sink.log().len(), before, "retried too early for delay {d}");
            t += Duration::from_secs(d);
        }
        let before = sink.log().len();
        pb.tick(None, t);
        assert_eq!(sink.log().len(), before + 1);
    }

    #[test]
    fn set_error_triggers_reconnect_and_resend() {
        let sink = FakeSink {
            fail_next_set: true,
            ..Default::default()
        };
        let mut pb = Publisher::new(sink.clone());
        let t0 = Instant::now();
        pb.tick(Some(p("a")), t0);
        assert!(!pb.is_connected());
        assert_eq!(sink.log(), ["connect", "close"]);
        pb.tick(Some(p("a")), t0 + ms(1000));
        assert!(pb.is_connected());
        assert_eq!(sink.log(), ["connect", "close", "connect", "set:a"]);
    }

    #[test]
    fn none_clears() {
        let sink = FakeSink::default();
        let mut pb = Publisher::new(sink.clone());
        let t0 = Instant::now();
        pb.tick(Some(p("a")), t0);
        pb.tick(None, t0 + ms(2000));
        assert_eq!(sink.log(), ["connect", "set:a", "clear"]);
    }

    #[test]
    fn shutdown_clears_and_closes() {
        let sink = FakeSink::default();
        let mut pb = Publisher::new(sink.clone());
        pb.tick(Some(p("a")), Instant::now());
        pb.shutdown();
        assert_eq!(sink.log(), ["connect", "set:a", "clear", "close"]);
    }

    #[test]
    fn send_failures_back_off_exponentially() {
        let sink = FakeSink {
            fail_all_sets: true,
            ..Default::default()
        };
        let mut pb = Publisher::new(sink.clone());
        let n = |s: &FakeSink| s.log().iter().filter(|e| *e == "connect").count();
        let mut t = Instant::now();
        pb.tick(Some(p("a")), t);
        assert_eq!(n(&sink), 1);
        for (i, d) in [1u64, 2, 4, 8, 16].into_iter().enumerate() {
            pb.tick(Some(p("a")), t + Duration::from_secs(d) - ms(1));
            assert_eq!(n(&sink), i + 1, "retried too early for delay {d}");
            t += Duration::from_secs(d);
            pb.tick(Some(p("a")), t);
            assert_eq!(n(&sink), i + 2, "no retry at delay {d}");
        }
    }

    #[test]
    fn at_most_5_sends_per_20s() {
        let sink = FakeSink::default();
        let mut pb = Publisher::new(sink.clone());
        let t0 = Instant::now();
        for i in 0..=30u64 {
            pb.tick(Some(p(&format!("p{i}"))), t0 + Duration::from_secs(i));
            if i == 19 {
                let sets: Vec<_> = sink.log().into_iter().filter(|e| e.starts_with("set:")).collect();
                assert_eq!(sets, ["set:p0", "set:p2", "set:p4", "set:p6", "set:p8"]);
            }
        }
        let sets: Vec<_> = sink.log().into_iter().filter(|e| e.starts_with("set:")).collect();
        assert_eq!(sets[5], "set:p20");
    }
}
