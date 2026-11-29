//! Throttled, auto-reconnecting presence publisher (synchronous, clock injected).

use crate::presence::Presence;
use std::time::{Duration, Instant};

const MIN_SEND_INTERVAL: Duration = Duration::from_secs(2);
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
                    self.backoff = INITIAL_BACKOFF;
                    self.next_retry_at = None;
                    // A fresh connection starts clean: resend immediately.
                    self.last_sent = None;
                    self.last_send_at = None;
                }
                Err(e) => {
                    eprintln!("better-discord: discord connect failed: {e}");
                    self.next_retry_at = Some(now + self.backoff);
                    self.backoff = (self.backoff * 2).min(MAX_BACKOFF);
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

        let result = match &desired {
            Some(p) => self.sink.set(p),
            None => self.sink.clear(),
        };
        self.last_send_at = Some(now);
        match result {
            Ok(()) => self.last_sent = Some(desired),
            Err(e) => {
                eprintln!("better-discord: discord send failed: {e}");
                self.connected = false;
                self.sink.close();
                self.next_retry_at = Some(now + self.backoff);
            }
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
            if self.fail_next_set {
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
            start_unix_ms: 1,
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
}
