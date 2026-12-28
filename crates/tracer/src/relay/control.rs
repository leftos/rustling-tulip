//! The relay's private control channel, `rt-relay-<port>`: a named pipe on
//! Windows, a Unix socket elsewhere, open to the relay's own user only.
//!
//! A client sends one JSON object a line, tagged by `type`, and gets one back
//! for each. Fields it adds are ignored and a type the relay does not know is
//! answered as unsupported, so later versions can only add. Nothing here is
//! reachable over HTTP.

use super::{Args, Shared};
use serde::Serialize;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{
    AsyncBufRead, AsyncBufReadExt as _, AsyncRead, AsyncReadExt as _, AsyncWrite,
    AsyncWriteExt as _, BufReader,
};
use tracing::{info, warn};

/// The version of the messages, for a client to check before it asks for more
/// than `status` and `quit`.
const PROTOCOL: u32 = 1;

/// The longest message a client may send.
const LINE_LIMIT: u64 = 64 * 1024;

/// How long to wait after a failed accept, so that a lasting failure does not
/// spin.
const ACCEPT_RETRY: Duration = Duration::from_millis(100);

/// What the relay answers.
#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Answer<'a> {
    Status {
        protocol: u32,
        build: &'a str,
        version: &'static str,
        config_dir: String,
        port: u16,
        pid: u32,
    },
    Quitting,
    Unsupported,
}

/// The channel's name for the relay on `port`.
fn channel_name(port: u16) -> String {
    tracer_protocol::socket_name_with_prefix("rt-relay", &port.to_string())
}

#[cfg(windows)]
mod channel {
    use anyhow::Context as _;
    use interprocess::local_socket::tokio::{Listener, Stream, prelude::*};
    use interprocess::local_socket::{GenericNamespaced, ListenerOptions};
    use interprocess::os::windows::local_socket::ListenerOptionsExt as _;
    use std::io;

    /// The pipe. Its descriptor admits only this user, and creating it fails
    /// when the name is taken.
    pub(crate) struct Channel(Listener);

    impl Channel {
        pub(super) fn open(name: &str) -> anyhow::Result<Self> {
            let security = crate::pipe_security::own_pipe_security_descriptor()?;
            let name = name.to_ns_name::<GenericNamespaced>()?;
            let options = ListenerOptions::new()
                .name(name)
                .security_descriptor(security);
            let listener = options.create_tokio().context("create the pipe")?;
            Ok(Self(listener))
        }

        pub(super) async fn accept(&self) -> io::Result<Stream> {
            self.0.accept().await
        }
    }

    /// Whether `err`, from [`Channel::open`], means another process has the
    /// name.
    pub(super) fn is_taken(err: &anyhow::Error) -> bool {
        err.downcast_ref::<io::Error>().is_some_and(|err| {
            matches!(
                err.kind(),
                io::ErrorKind::AddrInUse | io::ErrorKind::PermissionDenied
            )
        })
    }
}

#[cfg(unix)]
mod channel {
    use anyhow::Context as _;
    use std::io;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::PathBuf;
    use tokio::net::{UnixListener, UnixStream};

    /// The socket, whose file is removed when this is dropped.
    pub(crate) struct Channel {
        listener: UnixListener,
        path: PathBuf,
        /// The one user whose connections are served.
        user: u32,
    }

    impl Channel {
        pub(super) fn open(name: &str, user: u32) -> anyhow::Result<Self> {
            let path = PathBuf::from(name);
            remove_dead_socket(&path)?;
            let listener = UnixListener::bind(&path).context("bind the socket")?;
            let channel = Self {
                listener,
                path,
                user,
            };
            // Whoever connects before the mode is set is still refused by the
            // peer check in `accept`.
            std::fs::set_permissions(&channel.path, std::fs::Permissions::from_mode(0o600))
                .context("restrict the socket")?;
            Ok(channel)
        }

        pub(super) async fn accept(&self) -> io::Result<UnixStream> {
            loop {
                let (stream, _) = self.listener.accept().await?;
                let peer = stream.peer_cred()?.uid();
                if peer == self.user {
                    return Ok(stream);
                }
                tracing::warn!(peer, "relay: refused another user's control connection");
            }
        }
    }

    impl Drop for Channel {
        fn drop(&mut self) {
            if let Err(err) = std::fs::remove_file(&self.path) {
                tracing::warn!(?err, "relay: could not remove the control socket");
            }
        }
    }

    /// Removes the socket file a crashed relay left at `path`. One that still
    /// answers belongs to a living process and stays, and so does another
    /// user's, which this one may not even try.
    fn remove_dead_socket(path: &std::path::Path) -> anyhow::Result<()> {
        match std::os::unix::net::UnixStream::connect(path) {
            Ok(_) => Err(io::Error::from(io::ErrorKind::AddrInUse).into()),
            Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {
                Err(io::Error::new(io::ErrorKind::AddrInUse, err).into())
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(err) if err.kind() == io::ErrorKind::ConnectionRefused => {
                std::fs::remove_file(path).context("remove a dead relay's socket")
            }
            Err(err) => Err(err).context("check for another relay's socket"),
        }
    }

    /// Whether `err`, from [`Channel::open`], means another process has the
    /// name.
    pub(super) fn is_taken(err: &anyhow::Error) -> bool {
        err.downcast_ref::<io::Error>()
            .is_some_and(|err| err.kind() == io::ErrorKind::AddrInUse)
    }
}

pub(super) use channel::Channel;

/// Creates the control channel for the relay on `port`.
pub(super) fn open(port: u16) -> anyhow::Result<Channel> {
    let name = channel_name(port);
    #[cfg(windows)]
    return Channel::open(&name);
    #[cfg(unix)]
    return Channel::open(&name, super::effective_user());
}

/// Whether `err`, from [`open`], means the channel's name is taken.
pub(super) fn is_taken(err: &anyhow::Error) -> bool {
    channel::is_taken(err)
}

/// Serves every client of `channel`, each on a task of its own, until aborted.
pub(super) async fn serve(channel: Channel, shared: Arc<Shared>) {
    loop {
        match channel.accept().await {
            Ok(stream) => {
                let shared = Arc::clone(&shared);
                tokio::spawn(async move { converse(stream, &shared).await });
            }
            Err(err) => {
                warn!(?err, "relay: control accept failed; retrying");
                tokio::time::sleep(ACCEPT_RETRY).await;
            }
        }
    }
}

/// Answers one client's messages until it leaves.
async fn converse(stream: impl AsyncRead + AsyncWrite, shared: &Shared) {
    let (read, write) = tokio::io::split(stream);
    let mut read = std::pin::pin!(BufReader::new(read));
    let mut write = std::pin::pin!(write);
    while let Some(line) = next_line(&mut read).await {
        let answer = answer_to(&line, &shared.config);
        let sent = match serde_json::to_string(&answer) {
            Ok(text) => write.write_all((text + "\n").as_bytes()).await,
            Err(err) => Err(err.into()),
        };
        // The answer goes out first, but a client that left without reading it
        // still asked.
        if let Answer::Quitting = answer {
            info!("relay: asked to quit");
            shared.quit.notify_one();
        }
        if let Err(err) = sent {
            warn!(?err, "relay: a control client left before its answer");
            return;
        }
    }
}

/// The next message, or `None` when the client left or sent one that is too
/// long.
async fn next_line(reader: &mut (impl AsyncBufRead + Unpin)) -> Option<Vec<u8>> {
    let mut line = Vec::new();
    let mut limited = reader.take(LINE_LIMIT);
    limited.read_until(b'\n', &mut line).await.ok()?;
    line.ends_with(b"\n").then_some(line)
}

fn answer_to<'a>(line: &[u8], config: &'a Args) -> Answer<'a> {
    let message = serde_json::from_slice::<serde_json::Value>(line).unwrap_or_default();
    match message.get("type").and_then(serde_json::Value::as_str) {
        Some("status") => Answer::Status {
            protocol: PROTOCOL,
            build: &config.build,
            version: env!("CARGO_PKG_VERSION"),
            config_dir: config.config_dir.to_string_lossy().into_owned(),
            port: config.port,
            pid: std::process::id(),
        },
        Some("quit") => Answer::Quitting,
        _ => Answer::Unsupported,
    }
}

/// A control client, as the tests use one.
#[cfg(test)]
#[expect(clippy::expect_used, reason = "tests fail loudly on setup errors")]
pub(super) mod client {
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

    #[cfg(windows)]
    pub(crate) type Stream = interprocess::local_socket::tokio::Stream;
    #[cfg(unix)]
    pub(crate) type Stream = tokio::net::UnixStream;

    #[cfg(windows)]
    async fn connect(name: &str) -> std::io::Result<Stream> {
        use interprocess::local_socket::GenericNamespaced;
        use interprocess::local_socket::tokio::prelude::*;
        Stream::connect(name.to_ns_name::<GenericNamespaced>()?).await
    }

    #[cfg(unix)]
    async fn connect(name: &str) -> std::io::Result<Stream> {
        Stream::connect(name).await
    }

    pub(crate) struct Client(BufReader<Stream>);

    impl Client {
        pub(crate) async fn connect(port: u16) -> Self {
            Self::try_connect(port)
                .await
                .expect("reach the control channel")
        }

        pub(crate) async fn try_connect(port: u16) -> std::io::Result<Self> {
            let stream = connect(&super::channel_name(port)).await?;
            Ok(Self(BufReader::new(stream)))
        }

        /// Waits until the relay's side of the connection is gone.
        pub(crate) async fn closed(mut self) {
            let mut rest = String::new();
            // Windows may report the closed pipe as broken.
            let read = self.0.read_line(&mut rest).await.unwrap_or(0);
            assert_eq!(read, 0, "{rest}");
        }

        /// Sends one message and returns the answer to it.
        pub(crate) async fn ask(&mut self, message: &str) -> serde_json::Value {
            let line = format!("{message}\n");
            let sent = self.0.get_mut().write_all(line.as_bytes()).await;
            sent.expect("send the message");
            let mut answer = String::new();
            self.0.read_line(&mut answer).await.expect("an answer");
            serde_json::from_str(&answer).expect("the answer is JSON")
        }
    }
}

#[cfg(all(test, windows))]
#[expect(clippy::expect_used, reason = "tests fail loudly on setup errors")]
mod tests {
    use super::*;
    use crate::pipe_security::{pipe_sddl, read_own_token};
    use std::os::windows::io::AsRawHandle as _;
    use tokio::net::windows::named_pipe::ClientOptions;
    use widestring::U16CStr;
    use windows::Win32::Foundation::{HANDLE, HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::{
        ConvertSecurityDescriptorToStringSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1,
        SE_KERNEL_OBJECT,
    };
    use windows::Win32::Security::{
        DACL_SECURITY_INFORMATION, LABEL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
    };
    use windows::core::PWSTR;

    /// The access list and label of the pipe a client opened, as a string.
    fn read_descriptor(pipe: HANDLE) -> String {
        let parts = DACL_SECURITY_INFORMATION | LABEL_SECURITY_INFORMATION;
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        let out = Some(&raw mut descriptor);
        // SAFETY: `pipe` is open for the call; `descriptor` receives an
        // allocation freed below.
        let err =
            unsafe { GetSecurityInfo(pipe, SE_KERNEL_OBJECT, parts, None, None, None, None, out) };
        assert_eq!(err.0, 0, "read the pipe's descriptor");
        let mut wide = PWSTR::null();
        // SAFETY: `descriptor` is the valid descriptor read above; `wide`
        // receives an allocation freed below.
        unsafe {
            ConvertSecurityDescriptorToStringSecurityDescriptorW(
                descriptor,
                SDDL_REVISION_1,
                parts,
                &raw mut wide,
                None,
            )
        }
        .expect("convert the descriptor");
        // SAFETY: the conversion wrote a NUL-terminated string at `wide`.
        let text = unsafe { U16CStr::from_ptr_str(wide.0.cast_const()) }.to_string();
        // SAFETY: both were allocated by the calls above and are freed once.
        unsafe {
            LocalFree(Some(HLOCAL(wide.0.cast())));
            LocalFree(Some(HLOCAL(descriptor.0)));
        }
        text.expect("a readable descriptor")
    }

    #[tokio::test]
    async fn the_pipe_admits_only_the_system_and_its_own_user() {
        let name = format!("rt-relay-test-{}", std::process::id());
        let _channel = Channel::open(&name).expect("open the channel");
        let client = ClientOptions::new().open(format!(r"\\.\pipe\{name}"));
        let client = client.expect("open the pipe as a client");

        let descriptor = read_descriptor(HANDLE(client.as_raw_handle()));

        // The pipe turns "all access" into the rights a file has.
        let token = read_own_token().expect("this process's token");
        let asked = pipe_sddl(&token.user_sid, token.elevated).replace(";GA;", ";FA;");
        assert_eq!(descriptor, asked);
    }
}

#[cfg(all(test, unix))]
#[expect(clippy::expect_used, reason = "tests fail loudly on setup errors")]
mod tests {
    use super::*;
    use crate::hook::Outcome;
    use std::os::unix::fs::PermissionsExt as _;
    use tokio::net::UnixStream;

    #[tokio::test]
    async fn another_user_gets_no_answer_and_the_socket_is_private() {
        let path = std::env::temp_dir().join(format!("rt-relay-test-{}.sock", std::process::id()));
        let name = path.to_str().expect("a UTF-8 temp folder");
        let other_user = super::super::effective_user() + 1;
        let channel = Channel::open(name, other_user).expect("open the channel");
        let mode = std::fs::metadata(&path).expect("the socket").permissions();
        assert_eq!(mode.mode() & 0o777, 0o600);
        let config = Args {
            config_dir: std::env::temp_dir(),
            port: 1,
            build: "test-build".to_owned(),
        };
        let deliver: super::super::Deliver = Arc::new(|_, _| Outcome::Posted);
        let shared = Shared::new(config, super::super::Timing::STANDARD, deliver);
        let serving = tokio::spawn(serve(channel, Arc::new(shared)));

        let mut stream = UnixStream::connect(&path).await.expect("connect");
        // The relay may have hung up before this is written.
        let _ = stream.write_all(b"{\"type\":\"status\"}\n").await;
        let mut answer = Vec::new();
        stream
            .read_to_end(&mut answer)
            .await
            .expect("the end of file");

        assert_eq!(answer, b"");
        serving.abort();
        assert!(serving.await.is_err(), "it only ends by the abort");
    }
}
