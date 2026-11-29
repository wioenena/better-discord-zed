//! Cancels a token when the parent (Zed) process disappears.

use std::time::Duration;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
use tokio_util::sync::CancellationToken;

const INTERVAL: Duration = Duration::from_secs(5);

fn process_alive(sys: &mut System, pid: Pid) -> bool {
    sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, ProcessRefreshKind::nothing());
    sys.process(pid).is_some()
}

pub fn spawn_parent_watchdog(pid: u32, token: CancellationToken) {
    spawn_with_interval(pid, token, INTERVAL);
}

fn spawn_with_interval(pid: u32, token: CancellationToken, interval: Duration) {
    tokio::spawn(async move {
        let pid = Pid::from_u32(pid);
        let Ok(mut sys) = System::new() else {
            tracing::warn!("parent watchdog unavailable");
            return;
        };
        loop {
            tokio::select! {
                _ = token.cancelled() => return,
                _ = tokio::time::sleep(interval) => {}
            }
            if !process_alive(&mut sys, pid) {
                tracing::info!(pid = pid.as_u32(), "parent process gone, shutting down");
                token.cancel();
                return;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dead_pid() -> u32 {
        #[cfg(windows)]
        let mut child = std::process::Command::new("cmd").args(["/C", "exit"]).spawn().unwrap();
        #[cfg(not(windows))]
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let pid = child.id();
        child.wait().unwrap();
        pid
    }

    #[tokio::test]
    async fn watchdog_fires_for_dead_pid() {
        let token = CancellationToken::new();
        spawn_with_interval(dead_pid(), token.clone(), Duration::from_millis(100));
        tokio::time::timeout(Duration::from_secs(1), token.cancelled())
            .await
            .expect("token should be cancelled");
    }

    #[tokio::test]
    async fn watchdog_keeps_alive_for_self() {
        let token = CancellationToken::new();
        spawn_with_interval(std::process::id(), token.clone(), Duration::from_millis(100));
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!token.is_cancelled());
    }
}
