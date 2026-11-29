//! Leader election over a local socket: whoever binds the name first is the leader,
//! everyone else connects to it as a follower.

use interprocess::local_socket::{
    tokio::{prelude::*, Listener, Stream},
    ListenerOptions, Name,
};
use std::io;

pub enum Role {
    Leader(Listener),
    Follower(Stream),
}

fn sanitize(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
        .collect()
}

fn socket_name_from(get: impl Fn(&str) -> Option<String>) -> String {
    if let Some(n) = get("BETTER_DISCORD_SOCKET").filter(|n| !n.is_empty()) {
        return n;
    }
    let user = get("USERNAME")
        .or_else(|| get("USER"))
        .filter(|u| !u.is_empty())
        .unwrap_or_else(|| "user".to_string());
    format!("better-discord-{}", sanitize(&user))
}

/// `BETTER_DISCORD_SOCKET` if set, else `better-discord-<username>`.
pub fn socket_name() -> String {
    socket_name_from(|k| std::env::var(k).ok())
}

#[cfg(unix)]
fn socket_path(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("{name}.sock"))
}

/// Windows: namespaced name (named pipe). Unix: socket file under the temp dir.
pub fn to_name(name: &str) -> io::Result<Name<'static>> {
    #[cfg(unix)]
    {
        use interprocess::local_socket::GenericFilePath;
        socket_path(name).to_string_lossy().into_owned().to_fs_name::<GenericFilePath>()
    }
    #[cfg(not(unix))]
    {
        use interprocess::local_socket::GenericNamespaced;
        name.to_string().to_ns_name::<GenericNamespaced>()
    }
}

fn bind(name: &str) -> io::Result<Listener> {
    ListenerOptions::new().name(to_name(name)?).create_tokio()
}

/// Try to become leader; otherwise connect to the existing leader.
///
/// A failed bind is not required to be `AddrInUse` (on Windows an occupied pipe name
/// may report access denied), so any bind failure falls through to a connect attempt.
pub async fn elect(name: &str) -> io::Result<Role> {
    let bind_err = match bind(name) {
        Ok(l) => return Ok(Role::Leader(l)),
        Err(e) => e,
    };
    match Stream::connect(to_name(name)?).await {
        Ok(s) => Ok(Role::Follower(s)),
        #[cfg(unix)]
        Err(e) if matches!(e.kind(), io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound) => {
            // Stale socket file left by a dead leader: remove it and bind again.
            let _ = std::fs::remove_file(socket_path(name));
            bind(name).map(Role::Leader).map_err(|_| bind_err)
        }
        Err(_) => Err(bind_err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn env(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        let m: HashMap<&str, &str> = pairs.iter().copied().collect();
        move |k: &str| m.get(k).map(|v| v.to_string())
    }

    #[test]
    fn socket_name_respects_env() {
        assert_eq!(socket_name_from(env(&[("BETTER_DISCORD_SOCKET", "custom")])), "custom");
        assert_eq!(socket_name_from(env(&[("USERNAME", "Wi Oen/x")])), "better-discord-Wi_Oen_x");
        assert_eq!(socket_name_from(env(&[("USER", "bob")])), "better-discord-bob");
        assert_eq!(socket_name_from(env(&[])), "better-discord-user");

        // The real-env wrapper honours the override too.
        std::env::set_var("BETTER_DISCORD_SOCKET", "from-real-env");
        assert_eq!(socket_name(), "from-real-env");
        std::env::remove_var("BETTER_DISCORD_SOCKET");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stale_socket_is_reclaimed() {
        let name = format!("bd-stale-{}", uuid::Uuid::new_v4());
        let path = socket_path(&name);
        drop(std::os::unix::net::UnixListener::bind(&path).unwrap());
        assert!(path.exists());
        assert!(matches!(elect(&name).await.unwrap(), Role::Leader(_)));
    }
}
