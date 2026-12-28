//! The relay's private control channel, `rt-relay-<port>`: a named pipe on
//! Windows, a Unix socket elsewhere, open to the relay's own user only.
//!
//! A client sends one JSON object a line, tagged by `type`, and gets one back
//! for each. Fields it adds are ignored and a type the relay does not know is
//! answered as unsupported, so later versions can only add. A `take` starts a
//! handover (see `give`), which the rest of that connection belongs to. Nothing
//! here is reachable over HTTP.

use super::give::{self, After, PROTOCOL, Refusal};
use super::{Args, Shared};
use serde::Serialize;
use serde_json::Value;
use std::io;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::TcpListener;
use tokio::time::timeout;
use tracing::{info, warn};

/// The longest message a client may send.
const LINE_LIMIT: u64 = 64 * 1024;

/// How long to wait after a failed accept, so that a lasting failure does not
/// spin.
const ACCEPT_RETRY: Duration = Duration::from_millis(100);

/// What the relay answers.
#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum Answer<'a> {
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
    Refused {
        reason: Refusal,
    },
    /// The listener, or the message that carries it.
    Offer {
        /// The shared listener's description in hex; on Unix the descriptor
        /// travels beside the line instead.
        #[serde(skip_serializing_if = "Option::is_none")]
        socket: Option<String>,
    },
    /// The new relay may accept, and stamps above `last_stamp`.
    Yours {
        last_stamp: u128,
    },
    Drained,
}

impl Answer<'_> {
    /// The offer of `listener` to the process `pid`, which alone can use it.
    #[cfg(windows)]
    pub(super) fn offer(listener: &TcpListener, pid: u32) -> io::Result<Self> {
        let description = super::transfer::share_listener(listener, pid)?;
        Ok(Self::Offer {
            socket: Some(to_hex(&description)),
        })
    }

    /// The offer of a listener, which [`Link::send_offer`] sends along.
    #[cfg(unix)]
    #[expect(
        clippy::unnecessary_wraps,
        reason = "sharing the listener can fail on Windows"
    )]
    pub(super) fn offer(_: &TcpListener, _: u32) -> io::Result<Self> {
        Ok(Self::Offer { socket: None })
    }

    fn line(&self) -> io::Result<Vec<u8>> {
        let mut line = serde_json::to_vec(self)?;
        line.push(b'\n');
        Ok(line)
    }
}

#[cfg(windows)]
fn to_hex(bytes: &[u8]) -> String {
    let digit = |nibble: u8| char::from(b"0123456789abcdef"[usize::from(nibble)]);
    let digits = bytes.iter().flat_map(|byte| [byte >> 4, byte & 15]);
    digits.map(digit).collect()
}

/// The bytes `text` spells in hex, two digits each.
#[cfg(windows)]
fn from_hex(text: &str) -> Option<Vec<u8>> {
    let digit = |byte: u8| char::from(byte).to_digit(16);
    let (pairs, []) = text.as_bytes().as_chunks::<2>() else {
        return None;
    };
    let byte = |&[high, low]: &[u8; 2]| u8::try_from(digit(high)? << 4 | digit(low)?).ok();
    pairs.iter().map(byte).collect()
}

/// The channel's name for the relay on `port`.
pub(super) fn channel_name(port: u16) -> String {
    tracer_protocol::socket_name_with_prefix("rt-relay", &port.to_string())
}

#[cfg(windows)]
mod channel {
    use anyhow::Context as _;
    pub(in crate::relay) use interprocess::local_socket::tokio::Stream;
    use interprocess::local_socket::tokio::{Listener, prelude::*};
    use interprocess::local_socket::{GenericNamespaced, ListenerOptions};
    use interprocess::os::windows::local_socket::ListenerOptionsExt as _;
    use interprocess::os::windows::named_pipe::{pipe_mode::Bytes, tokio::DuplexPipeStream};
    use std::io;
    use std::os::windows::io::{AsHandle as _, AsRawHandle as _};
    use std::time::Duration;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Pipes::PeekNamedPipe;

    /// Connects to the pipe `name`, waiting up to `wait` for its owner to be
    /// ready for another client. That wait blocks a thread of the runtime, which
    /// no timeout around it could cut short.
    pub(super) async fn connect(name: &str, wait: Duration) -> io::Result<Stream> {
        let path = format!(r"\\.\pipe\{name}");
        let wait = interprocess::ConnectWaitMode::Timeout(wait);
        let pipe = DuplexPipeStream::<Bytes>::connect_by_path_with_wait_mode(path.as_str(), wait);
        Ok(Stream::NamedPipe(pipe.await?.into()))
    }

    /// The process at the other end of `stream`, as the system names it.
    pub(super) fn peer_pid(stream: &Stream) -> io::Result<Option<u32>> {
        Ok(stream.peer_creds()?.pid())
    }

    /// Whether the other side still has its end of `stream` open and has sent
    /// nothing that is still unread: the pipe tells of a closed end only once it
    /// is empty.
    pub(super) fn is_waiting(stream: &Stream) -> io::Result<bool> {
        let Stream::NamedPipe(pipe) = stream;
        let pipe = HANDLE(pipe.as_handle().as_raw_handle());
        let mut unread = 0;
        // SAFETY: `pipe` is open for as long as `stream` is borrowed, no buffer
        // is passed, and `unread` is writable for the call.
        unsafe { PeekNamedPipe(pipe, None, 0, None, Some(&raw mut unread), None) }?;
        Ok(unread == 0)
    }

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
    use std::os::fd::AsRawFd as _;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::PathBuf;
    use std::time::Duration;
    use tokio::net::{UnixListener, UnixStream};

    pub(in crate::relay) type Stream = UnixStream;

    /// Connects to the socket `name`, whose owner must be this user. It either
    /// connects or fails at once, so there is nothing to wait for.
    pub(super) async fn connect(name: &str, _: Duration) -> io::Result<Stream> {
        let stream = UnixStream::connect(name).await?;
        if stream.peer_cred()?.uid() != super::super::effective_user() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(stream)
    }

    /// The process at the other end of `stream`, as the system names it.
    pub(super) fn peer_pid(stream: &UnixStream) -> io::Result<Option<u32>> {
        let pid = stream.peer_cred()?.pid();
        Ok(pid.and_then(|pid| u32::try_from(pid).ok()))
    }

    /// Whether the other side still has its end of `stream` open. The system tells
    /// of a closed end beside whatever is still unread.
    pub(super) fn is_waiting(stream: &UnixStream) -> io::Result<bool> {
        let mut look = libc::pollfd {
            fd: stream.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: `look` is the one entry the call is told of, writable for it,
        // and a zero timeout does not wait.
        if unsafe { libc::poll(&raw mut look, 1, 0) } == -1 {
            return Err(io::Error::last_os_error());
        }
        Ok(look.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) == 0)
    }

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
    /// user's, which this one may not try or may not remove.
    fn remove_dead_socket(path: &std::path::Path) -> anyhow::Result<()> {
        let taken = |err| Err(io::Error::new(io::ErrorKind::AddrInUse, err).into());
        match std::os::unix::net::UnixStream::connect(path) {
            Ok(_) => Err(io::Error::from(io::ErrorKind::AddrInUse).into()),
            Err(err) if err.kind() == io::ErrorKind::PermissionDenied => taken(err),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(err) if err.kind() == io::ErrorKind::ConnectionRefused => {
                match std::fs::remove_file(path) {
                    Err(err) if err.kind() == io::ErrorKind::PermissionDenied => taken(err),
                    removed => removed.context("remove a dead relay's socket"),
                }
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

/// Who has the control channel of a port.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Holder {
    Nobody,
    /// A relay, of this build, and the process it says it is.
    Relay {
        build: String,
        pid: Option<u32>,
    },
    /// Something that takes connections and does not answer.
    Silent,
    /// Another user's process, or something that is not a relay.
    Other,
}

/// Asks the channel of the relay on `port` who has it. The connection and the
/// answer have `wait` together.
pub(super) async fn find(port: u16, wait: Duration) -> io::Result<Holder> {
    match timeout(wait, ask_status(port, wait)).await {
        Err(_) => Ok(Holder::Silent),
        Ok(Ok(answer)) => Ok(answer),
        Ok(Err(err)) => holder_behind(err),
    }
}

/// Connects to the channel of the relay on `port`, within `wait`.
pub(super) async fn dial(port: u16, wait: Duration) -> io::Result<Link> {
    let stream = timeout(wait, channel::connect(&channel_name(port), wait)).await;
    Ok(Link::new(stream.map_err(|_| io::ErrorKind::TimedOut)??))
}

/// Who has the channel when connecting to it failed with `err`.
fn holder_behind(err: io::Error) -> io::Result<Holder> {
    match err.kind() {
        io::ErrorKind::TimedOut => Ok(Holder::Silent),
        io::ErrorKind::PermissionDenied => Ok(Holder::Other),
        // The last one is macOS's answer when the relay ends between the
        // connection and the look at its user.
        io::ErrorKind::NotFound
        | io::ErrorKind::ConnectionRefused
        | io::ErrorKind::NotConnected => Ok(Holder::Nobody),
        _ => Err(err),
    }
}

/// Fails only when no connection was made: a link that breaks after that was
/// closed without an answer, by a relay that has just ended.
async fn ask_status(port: u16, wait: Duration) -> io::Result<Holder> {
    let mut stream = BufReader::new(channel::connect(&channel_name(port), wait).await?);
    let mut line = Vec::new();
    let asked = stream.get_mut().write_all(b"{\"type\":\"status\"}\n").await;
    if asked.is_err() || read_line(&mut stream, &mut line).await.is_none() {
        return Ok(Holder::Nobody);
    }
    let answer = parse(&line);
    let text = |field: &str| answer.get(field).and_then(Value::as_str);
    Ok(match (text("type"), text("build")) {
        (Some("status"), Some(build)) => Holder::Relay {
            build: build.to_owned(),
            pid: answer
                .get("pid")
                .and_then(Value::as_u64)
                .and_then(|pid| u32::try_from(pid).ok()),
        },
        _ => Holder::Other,
    })
}

/// Serves every client of `channel`, each on a task of its own, until aborted.
pub(super) async fn serve(channel: Channel, shared: Arc<Shared>) {
    loop {
        match channel.accept().await {
            Ok(stream) => {
                let shared = Arc::clone(&shared);
                let link = Link::new(stream);
                tokio::spawn(async move { converse(link, &shared).await });
            }
            Err(err) => {
                shared.note_control_accept_failure(&err);
                tokio::time::sleep(ACCEPT_RETRY).await;
            }
        }
    }
}

/// A relay's end of a control connection, one it took or one it dialled.
pub(super) struct Link {
    peer_pid: Option<u32>,
    stream: BufReader<channel::Stream>,
    /// What has arrived of the next line.
    line: Vec<u8>,
    /// The descriptors that came with an offer.
    #[cfg(unix)]
    descriptors: Vec<std::os::fd::OwnedFd>,
}

impl Link {
    fn new(stream: channel::Stream) -> Self {
        let peer_pid = channel::peer_pid(&stream).unwrap_or_else(|err| {
            // Only a handover needs it, and fails without it.
            warn!(?err, "relay: a control connection's process is unknown");
            None
        });
        Self {
            peer_pid,
            stream: BufReader::new(stream),
            line: Vec::new(),
            #[cfg(unix)]
            descriptors: Vec::new(),
        }
    }

    /// The process at the other end, as the system names it.
    pub(super) fn peer_pid(&self) -> Option<u32> {
        self.peer_pid
    }

    /// The next message, or `None` when the client left or sent one that is too
    /// long. Nothing is lost when this is dropped before it is done.
    pub(super) async fn next_line(&mut self) -> Option<Vec<u8>> {
        read_line(&mut self.stream, &mut self.line).await?;
        Some(std::mem::take(&mut self.line))
    }

    pub(super) async fn send(&mut self, answer: &Answer<'_>) -> io::Result<()> {
        self.send_line(&answer.line()?).await
    }

    /// Sends `line`, its end included.
    pub(super) async fn send_line(&mut self, line: &[u8]) -> io::Result<()> {
        self.stream.get_mut().write_all(line).await
    }

    /// [`Link::next_line`] for a line that may bring a listener, which
    /// [`Link::adopt`] opens.
    #[cfg(windows)]
    pub(super) async fn next_offer(&mut self) -> Option<Vec<u8>> {
        self.next_line().await
    }

    /// [`Link::next_line`] for a line that may bring a listener, which
    /// [`Link::adopt`] opens. Nothing on the link may have been read otherwise.
    #[cfg(unix)]
    pub(super) async fn next_offer(&mut self) -> Option<Vec<u8>> {
        let link = self.stream.get_ref();
        while !self.line.ends_with(b"\n") {
            let receive = || super::transfer::receive_byte(link);
            let received = link.async_io(tokio::io::Interest::READABLE, receive).await;
            let (byte, descriptors) = received
                .inspect_err(|err| warn!(?err, "relay: could not read an offer"))
                .ok()?;
            self.descriptors.extend(descriptors);
            self.line.push(byte?);
            if self.line.len() as u64 > LINE_LIMIT {
                return None;
            }
        }
        Some(std::mem::take(&mut self.line))
    }

    /// Opens the listener that `offer` brought.
    #[cfg(windows)]
    #[expect(clippy::unused_self, reason = "on Unix the link holds the listener")]
    pub(super) fn adopt(&mut self, offer: &Value) -> io::Result<std::net::TcpListener> {
        let description = offer.get("socket").and_then(Value::as_str);
        let description = description.and_then(from_hex);
        super::transfer::adopt_listener(&description.ok_or(io::ErrorKind::InvalidData)?)
    }

    /// Opens the listener that the offer brought.
    #[cfg(unix)]
    pub(super) fn adopt(&mut self, _: &Value) -> io::Result<std::net::TcpListener> {
        super::transfer::into_listener(std::mem::take(&mut self.descriptors))
    }

    /// Whether the other side is still connected and waits for an answer to all
    /// it sent.
    pub(super) fn is_waiting(&self) -> io::Result<bool> {
        Ok(self.stream.buffer().is_empty() && channel::is_waiting(self.stream.get_ref())?)
    }

    /// Sends `offer`, which names `listener` by itself.
    #[cfg(windows)]
    pub(super) async fn send_offer(
        &mut self,
        offer: &Answer<'_>,
        _: &TcpListener,
    ) -> io::Result<()> {
        self.send(offer).await
    }

    /// Sends `offer` with the descriptor of `listener` on its first bytes.
    #[cfg(unix)]
    pub(super) async fn send_offer(
        &mut self,
        offer: &Answer<'_>,
        listener: &TcpListener,
    ) -> io::Result<()> {
        let line = offer.line()?;
        let link = self.stream.get_mut();
        let sent = super::transfer::send_listener(link, &line, listener).await?;
        link.write_all(line.get(sent..).unwrap_or_default()).await
    }
}

/// Reads to the end of a line, behind what `line` has of it already; `None`
/// when the other side left or the line is too long.
async fn read_line(
    reader: &mut (impl tokio::io::AsyncBufRead + Unpin),
    line: &mut Vec<u8>,
) -> Option<()> {
    let room = LINE_LIMIT.saturating_sub(line.len() as u64);
    reader.take(room).read_until(b'\n', line).await.ok()?;
    line.ends_with(b"\n").then_some(())
}

/// The message in `line`; null when it is not JSON.
pub(super) fn parse(line: &[u8]) -> Value {
    serde_json::from_slice(line).unwrap_or_default()
}

/// Answers one client's messages until it leaves.
async fn converse(mut link: Link, shared: &Arc<Shared>) {
    while let Some(line) = link.next_line().await {
        let message = parse(&line);
        let kind = message.get("type").and_then(Value::as_str);
        if kind == Some("take") {
            match Box::pin(give::give(&mut link, &message, shared)).await {
                After::Listen => continue,
                After::HangUp => return,
            }
        }
        let answer = answer_to(kind, shared);
        let sent = link.send(&answer).await;
        // The answer goes out first, but a client that left without reading it
        // still asked.
        if let Answer::Quitting = answer {
            info!("relay: asked to quit");
            shared.quit();
        }
        if let Err(err) = sent {
            warn!(?err, "relay: a control client left before its answer");
            return;
        }
    }
}

fn answer_to<'a>(kind: Option<&str>, shared: &'a Shared) -> Answer<'a> {
    match kind {
        Some("status") => status(&shared.config),
        Some("quit") => match shared.begin_quit() {
            Ok(()) => Answer::Quitting,
            Err(reason) => Answer::Refused { reason },
        },
        _ => Answer::Unsupported,
    }
}

fn status(config: &Args) -> Answer<'_> {
    Answer::Status {
        protocol: PROTOCOL,
        build: &config.build,
        version: env!("CARGO_PKG_VERSION"),
        config_dir: config.config_dir.to_string_lossy().into_owned(),
        port: config.port,
        pid: std::process::id(),
    }
}

/// A control client, as the tests use one.
#[cfg(test)]
#[expect(clippy::expect_used, reason = "tests fail loudly on setup errors")]
pub(super) mod client {
    use super::channel::{self, Stream};
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

    /// A hang guard, never a must-beat bound.
    const GUARD: std::time::Duration = std::time::Duration::from_secs(600);

    /// Takes one client of `channel`.
    pub(in crate::relay) async fn accept(channel: &super::Channel) -> super::Link {
        super::Link::new(channel.accept().await.expect("a client"))
    }

    #[test]
    fn a_failed_connection_tells_who_has_the_channel() {
        use super::{Holder, holder_behind};
        use std::io::ErrorKind;
        for (kind, holder) in [
            (ErrorKind::NotFound, Holder::Nobody),
            (ErrorKind::ConnectionRefused, Holder::Nobody),
            // The relay ended between the connection and the look at its user.
            (ErrorKind::NotConnected, Holder::Nobody),
            (ErrorKind::PermissionDenied, Holder::Other),
            (ErrorKind::TimedOut, Holder::Silent),
        ] {
            let found = holder_behind(kind.into());
            assert_eq!(found.expect("a holder"), holder, "{kind:?}");
        }
        assert!(holder_behind(ErrorKind::InvalidInput.into()).is_err());
    }

    /// Takes one client of `channel`, reads its message, sends it `answer` and
    /// hangs up.
    pub(crate) async fn answer_once(channel: super::Channel, answer: &str) -> super::Channel {
        let mut link = accept(&channel).await;
        link.next_line().await.expect("a message");
        let sent = link.stream.get_mut().write_all(answer.as_bytes()).await;
        sent.expect("send the answer");
        drop(link);
        channel
    }

    pub(crate) struct Client(BufReader<Stream>);

    impl Client {
        pub(crate) async fn connect(port: u16) -> Self {
            Self::try_connect(port)
                .await
                .expect("reach the control channel")
        }

        pub(crate) async fn try_connect(port: u16) -> std::io::Result<Self> {
            let stream = channel::connect(&super::channel_name(port), GUARD).await?;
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

    #[test]
    fn hex_is_read_back_and_anything_else_refused() {
        let bytes = [0u8, 9, 0x5a, 0xff];
        assert_eq!(from_hex(&to_hex(&bytes)).as_deref(), Some(&bytes[..]));
        for text in ["0", "0g", "+1", "\u{e9}"] {
            assert_eq!(from_hex(text), None, "{text}");
        }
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
    async fn a_dead_socket_that_may_not_be_removed_counts_as_a_taken_name() {
        let dir = std::env::temp_dir().join(format!("rt-dead-{}", std::process::id()));
        std::fs::create_dir(&dir).expect("create a folder");
        let path = dir.join("s");
        drop(std::os::unix::net::UnixListener::bind(&path).expect("leave a dead socket"));
        let set_mode = |mode| {
            let mode = std::fs::Permissions::from_mode(mode);
            std::fs::set_permissions(&dir, mode).expect("set the folder's mode");
        };
        set_mode(0o500);

        let name = path.to_str().expect("a UTF-8 temp folder");
        let opened = Channel::open(name, super::super::effective_user());

        set_mode(0o700);
        let _ = std::fs::remove_dir_all(&dir);
        let refusal = opened.err().expect("the name is not to be had");
        assert!(is_taken(&refusal), "{refusal:?}");
    }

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
            replace: false,
        };
        let deliver: super::super::Deliver = Arc::new(|_, _| Outcome::Posted);
        let timing = super::super::Timing::STANDARD;
        let shared = Shared::new(config, timing, deliver, std::sync::Weak::new());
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
