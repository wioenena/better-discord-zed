//! Discord IPC through a Windows helper process, for servers running inside WSL.
//!
//! Inside WSL the server is a Linux process, but Discord runs on Windows and only listens on the
//! named pipe `\\.\pipe\discord-ipc-N`, which Linux processes cannot open. Through WSL interop
//! the Linux server can start a Windows `.exe`, though: [`RelayClient`] starts the Windows build of
//! this server with [`RELAY_ARG`], which pumps bytes between its stdin/stdout and the pipe
//! ([`run_relay`]). The Discord protocol itself still runs on the Linux side.

use discord_rich_presence::error::Error;
use discord_rich_presence::DiscordIpc;
use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, TrySendError};
use std::time::Duration;
use tracing::warn;

/// Command-line flag that runs the server as a Discord pipe relay.
pub const RELAY_ARG: &str = "--discord-relay";
/// Absolute path of the Windows `better-discord-server.exe`; set by the extension inside WSL.
pub const RELAY_ENV: &str = "BETTER_DISCORD_WSL_RELAY";

/// How long a read waits for the relay. Bounds the handshake if Discord never answers.
const READ_TIMEOUT: Duration = Duration::from_secs(5);
/// Chunks kept while nobody reads. Only the handshake reads; later replies are dropped.
const MAX_QUEUED_CHUNKS: usize = 64;

/// The relay executable from [`RELAY_ENV`], if set.
pub fn relay_exe() -> Option<PathBuf> {
    relay_exe_from(|k| std::env::var(k).ok())
}

fn relay_exe_from(get: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    get(RELAY_ENV).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Byte stream fed by a reader thread, read with a timeout.
struct ChunkReader {
    rx: Receiver<Vec<u8>>,
    pending: VecDeque<u8>,
    timeout: Duration,
}

impl ChunkReader {
    fn spawn(mut source: impl Read + Send + 'static, timeout: Duration) -> Self {
        let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(MAX_QUEUED_CHUNKS);
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                match source.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => match tx.try_send(buf[..n].to_vec()) {
                        Ok(()) | Err(TrySendError::Full(_)) => {}
                        Err(TrySendError::Disconnected(_)) => break,
                    },
                }
            }
        });
        Self {
            rx,
            pending: VecDeque::new(),
            timeout,
        }
    }

    fn read_exact(&mut self, buf: &mut [u8]) -> io::Result<()> {
        while self.pending.len() < buf.len() {
            match self.rx.recv_timeout(self.timeout) {
                Ok(chunk) => self.pending.extend(chunk),
                Err(RecvTimeoutError::Timeout) => {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "discord relay did not answer",
                    ))
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "discord relay exited",
                    ))
                }
            }
        }
        let len = buf.len();
        for (dst, src) in buf.iter_mut().zip(self.pending.drain(..len)) {
            *dst = src;
        }
        Ok(())
    }
}

struct Connection {
    child: Child,
    stdin: ChildStdin,
    stdout: ChunkReader,
}

/// Discord IPC client that talks to Discord through a relay process's stdin/stdout.
pub struct RelayClient {
    client_id: String,
    program: PathBuf,
    args: Vec<String>,
    conn: Option<Connection>,
}

impl RelayClient {
    /// Client that starts `exe` with [`RELAY_ARG`].
    pub fn new(client_id: impl Into<String>, exe: PathBuf) -> Self {
        Self::with_command(client_id, exe, vec![RELAY_ARG.to_string()])
    }

    fn with_command(client_id: impl Into<String>, program: PathBuf, args: Vec<String>) -> Self {
        Self {
            client_id: client_id.into(),
            program,
            args,
            conn: None,
        }
    }

    fn conn(&mut self) -> Result<&mut Connection, Error> {
        self.conn.as_mut().ok_or(Error::NotConnected)
    }

    fn kill(&mut self) {
        if let Some(mut conn) = self.conn.take() {
            drop(conn.stdin);
            let _ = conn.child.kill();
            let _ = conn.child.wait();
        }
    }
}

impl DiscordIpc for RelayClient {
    fn connect_ipc(&mut self) -> Result<(), Error> {
        self.kill();
        let mut child = Command::new(&self.program)
            .args(&self.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| {
                warn!(program = %self.program.display(), "cannot start discord relay: {e}");
                Error::IPCConnectionFailed
            })?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Error::IPCConnectionFailed);
        };
        self.conn = Some(Connection {
            child,
            stdin,
            stdout: ChunkReader::spawn(stdout, READ_TIMEOUT),
        });
        Ok(())
    }

    fn write(&mut self, data: &[u8]) -> Result<(), Error> {
        let conn = self.conn()?;
        conn.stdin.write_all(data).map_err(Error::WriteError)?;
        conn.stdin.flush().map_err(Error::WriteError)
    }

    fn read(&mut self, buffer: &mut [u8]) -> Result<(), Error> {
        self.conn()?
            .stdout
            .read_exact(buffer)
            .map_err(Error::ReadError)
    }

    fn close(&mut self) -> Result<(), Error> {
        if self.conn.is_none() {
            return Err(Error::NotConnected);
        }
        let _ = self.send(serde_json::json!({}), 2);
        self.kill();
        Ok(())
    }

    fn get_client_id(&self) -> &str {
        &self.client_id
    }
}

impl Drop for RelayClient {
    fn drop(&mut self) {
        self.kill();
    }
}

/// Runs the relay: connects to Discord's pipe and pumps stdio both ways until either side closes.
/// Returns the process exit code.
pub async fn run_relay() -> i32 {
    #[cfg(windows)]
    {
        match windows::relay("discord-ipc", tokio::io::stdin(), tokio::io::stdout()).await {
            Ok(()) => 0,
            Err(e) => {
                tracing::error!("discord relay: {e}");
                1
            }
        }
    }
    #[cfg(not(windows))]
    {
        tracing::error!("{RELAY_ARG} is only supported on Windows");
        2
    }
}

#[cfg(windows)]
mod windows {
    use std::io;
    use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
    use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};

    fn open_pipe(prefix: &str) -> io::Result<NamedPipeClient> {
        let mut last = io::Error::new(io::ErrorKind::NotFound, "Discord is not running");
        for i in 0..10 {
            match ClientOptions::new().open(format!(r"\\.\pipe\{prefix}-{i}")) {
                Ok(pipe) => return Ok(pipe),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    /// Copies until EOF, flushing after every chunk: stdout is line-buffered.
    async fn pump(
        mut from: impl AsyncRead + Unpin,
        mut to: impl AsyncWrite + Unpin,
    ) -> io::Result<()> {
        let mut buf = [0u8; 4096];
        loop {
            let n = from.read(&mut buf).await?;
            if n == 0 {
                return Ok(());
            }
            to.write_all(&buf[..n]).await?;
            to.flush().await?;
        }
    }

    pub(super) async fn relay(
        prefix: &str,
        input: impl AsyncRead + Unpin,
        output: impl AsyncWrite + Unpin,
    ) -> io::Result<()> {
        let pipe = open_pipe(prefix)?;
        let (pipe_read, pipe_write) = tokio::io::split(pipe);
        tokio::select! {
            r = pump(input, pipe_write) => r,
            r = pump(pipe_read, output) => r,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use tokio::net::windows::named_pipe::ServerOptions;

        #[tokio::test]
        async fn relays_both_ways_until_input_closes() {
            let prefix = format!("better-discord-test-{}", uuid::Uuid::new_v4());
            let mut server = ServerOptions::new()
                .first_pipe_instance(true)
                .create(format!(r"\\.\pipe\{prefix}-0"))
                .unwrap();
            let (mut stdin_w, stdin_r) = tokio::io::duplex(64);
            let (stdout_w, mut stdout_r) = tokio::io::duplex(64);
            let task = tokio::spawn(async move { relay(&prefix, stdin_r, stdout_w).await });

            server.connect().await.unwrap();
            stdin_w.write_all(b"ping").await.unwrap();
            let mut got = [0u8; 4];
            server.read_exact(&mut got).await.unwrap();
            assert_eq!(&got, b"ping");

            server.write_all(b"pong").await.unwrap();
            stdout_r.read_exact(&mut got).await.unwrap();
            assert_eq!(&got, b"pong");

            drop(stdin_w);
            task.await.unwrap().unwrap();
        }

        #[tokio::test]
        async fn missing_pipe_is_an_error() {
            let prefix = format!("better-discord-test-{}", uuid::Uuid::new_v4());
            let err = relay(&prefix, tokio::io::empty(), tokio::io::sink())
                .await
                .unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::NotFound);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relay_exe_requires_a_non_empty_value() {
        assert_eq!(relay_exe_from(|_| None), None);
        assert_eq!(relay_exe_from(|_| Some(String::new())), None);
        assert_eq!(
            relay_exe_from(|k| (k == RELAY_ENV).then(|| "/x/server.exe".to_string())),
            Some(PathBuf::from("/x/server.exe"))
        );
    }

    #[test]
    fn chunk_reader_joins_and_splits_chunks() {
        let mut r = ChunkReader::spawn(io::Cursor::new(b"abcdef".to_vec()), READ_TIMEOUT);
        let mut a = [0u8; 2];
        let mut b = [0u8; 4];
        r.read_exact(&mut a).unwrap();
        r.read_exact(&mut b).unwrap();
        assert_eq!((&a, &b), (b"ab", b"cdef"));
    }

    #[test]
    fn chunk_reader_reports_eof() {
        let mut r = ChunkReader::spawn(io::Cursor::new(b"ab".to_vec()), READ_TIMEOUT);
        let err = r.read_exact(&mut [0u8; 3]).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
    }

    #[test]
    fn chunk_reader_times_out() {
        struct Silent;
        impl Read for Silent {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                std::thread::sleep(Duration::from_secs(5));
                Ok(0)
            }
        }
        let mut r = ChunkReader::spawn(Silent, Duration::from_millis(50));
        let err = r.read_exact(&mut [0u8; 1]).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
    }

    #[test]
    fn missing_program_fails_to_connect() {
        let mut c =
            RelayClient::with_command("1", PathBuf::from("better-discord-no-such-program"), vec![]);
        assert!(matches!(c.connect_ipc(), Err(Error::IPCConnectionFailed)));
    }

    /// `cat` echoes frames back, standing in for Discord.
    #[cfg(unix)]
    #[test]
    fn frames_round_trip_through_the_process() {
        let mut c = RelayClient::with_command("1", PathBuf::from("cat"), vec![]);
        c.connect_ipc().unwrap();
        c.send(serde_json::json!({ "evt": "READY" }), 1).unwrap();
        let (op, reply) = c.recv().unwrap();
        assert_eq!(op, 1);
        assert_eq!(reply["evt"], "READY");
        c.close().unwrap();
        assert!(matches!(c.write(b"x"), Err(Error::NotConnected)));
    }
}
