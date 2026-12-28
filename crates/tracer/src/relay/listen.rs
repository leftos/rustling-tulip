//! The loopback listener and the connections it accepts.

use super::request::{self, Refusal};
use super::{Shared, Want};
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};
use tokio::time::timeout;

/// How many connections are served at once; the rest wait in the listener's
/// queue.
pub(super) const CONNECTION_LIMIT: u32 = 256;

/// How long to wait after an accept failed for want of handles or memory,
/// which lasts until something is closed, so that it does not spin.
const ACCEPT_PAUSE: Duration = Duration::from_millis(100);

/// The longest queue of waiting connections the system gives.
#[cfg(windows)]
const BACKLOG: u32 = i32::MAX.unsigned_abs();
#[cfg(unix)]
const BACKLOG: u32 = libc::SOMAXCONN.unsigned_abs();

/// Opens the listener on `port` of 127.0.0.1. Every later holder of the socket
/// shares what is set here: nothing else can bind the port beside it, child
/// processes do not inherit it, and it does not block.
pub(super) fn bind(port: u16) -> io::Result<TcpListener> {
    let socket = TcpSocket::new_v4()?;
    #[cfg(windows)]
    super::transfer::claim_port_exclusively(&socket)?;
    // On Unix this only lets the port be bound again while old connections to
    // it linger, never while another socket listens on it.
    #[cfg(unix)]
    socket.set_reuseaddr(true)?;
    socket.bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))?;
    socket.listen(BACKLOG)
}

/// Whether `err`, from [`bind`], means the port is not to be had. Windows
/// reports a port someone holds exclusively, or the system reserves, as access
/// denied.
pub(super) fn is_port_held(err: &io::Error) -> bool {
    err.kind() == io::ErrorKind::AddrInUse
        || (cfg!(windows) && err.kind() == io::ErrorKind::PermissionDenied)
}

/// Accepts and serves connections for as long as `want` says so. No connection
/// is accepted once this has returned, and it may be called again.
pub(super) async fn accept_while_wanted(
    listener: &TcpListener,
    shared: &Arc<Shared>,
    want: &mut watch::Receiver<Want>,
) {
    tokio::select! {
        biased;
        () = no_longer_wanted(want) => {}
        () = accept_all(listener, shared) => {}
    }
}

async fn no_longer_wanted(want: &mut watch::Receiver<Want>) {
    // An error means that nobody is left to want anything.
    let _ = want.wait_for(|want| *want != Want::Accept).await;
}

/// Accepts and serves connections until dropped. A connection is never lost by
/// that: between its accept and its own task nothing is awaited.
async fn accept_all(listener: &TcpListener, shared: &Arc<Shared>) {
    loop {
        match next_connection(listener, &shared.connections).await {
            Ok((stream, permit)) => {
                let shared = Arc::clone(shared);
                tokio::spawn(async move {
                    serve_connection(stream, &shared).await;
                    drop(permit);
                });
            }
            Err(err) => {
                shared.note_accept_failure(&err);
                if is_out_of_resources(&err) {
                    tokio::time::sleep(ACCEPT_PAUSE).await;
                }
            }
        }
        // What is wanted is looked at before the next accept, also when
        // connections or errors keep coming.
        tokio::task::yield_now().await;
    }
}

/// Whether `err`, from an accept, means this process or the system is out of
/// handles or memory. Any other error is about the one connection that was
/// next, and must not hold up those behind it.
fn is_out_of_resources(err: &io::Error) -> bool {
    #[cfg(windows)]
    let lasting = {
        use windows::Win32::Networking::WinSock::{WSAEMFILE, WSAENOBUFS};
        [WSAEMFILE.0, WSAENOBUFS.0]
    };
    #[cfg(unix)]
    let lasting = [libc::EMFILE, libc::ENFILE, libc::ENOBUFS, libc::ENOMEM];
    err.raw_os_error()
        .is_some_and(|code| lasting.contains(&code))
}

/// The next connection, once there is room to serve it.
async fn next_connection(
    listener: &TcpListener,
    connections: &Arc<Semaphore>,
) -> io::Result<(TcpStream, OwnedSemaphorePermit)> {
    let permit = Arc::clone(connections).acquire_owned().await;
    let permit = permit.map_err(io::Error::other)?;
    let (stream, _) = listener.accept().await?;
    Ok((stream, permit))
}

/// Reads one request, queues its event, answers and closes.
async fn serve_connection(mut stream: TcpStream, shared: &Arc<Shared>) {
    let mut reader = BufReader::new(&mut stream);
    let request = request::read(&mut reader, shared.config.port);
    let status = match timeout(shared.timing.request, request).await {
        Ok(Ok(request)) => {
            shared.take_in(request);
            "200 OK"
        }
        Ok(Err(refusal)) => match status_of(refusal) {
            Some(status) => status,
            None => return,
        },
        Err(_) => "400 Bad Request",
    };
    // A failure here is the peer's: it left, or it never closed its side.
    let _ = timeout(shared.timing.linger, answer(&mut stream, status)).await;
}

/// The status a refused request is answered with; `None` when there is nobody
/// to answer.
fn status_of(refusal: Refusal) -> Option<&'static str> {
    match refusal {
        Refusal::Gone => None,
        Refusal::Unreadable => Some("400 Bad Request"),
        Refusal::NotFound => Some("404 Not Found"),
        Refusal::WrongMethod => Some("405 Method Not Allowed"),
        Refusal::Forbidden => Some("403 Forbidden"),
    }
}

/// Answers with `status` and no body, closes the sending side and reads to the
/// peer's end: closing with something unread would reset the connection and
/// could take the answer with it.
async fn answer(stream: &mut TcpStream, status: &str) -> io::Result<()> {
    let head = format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    stream.write_all(head.as_bytes()).await?;
    stream.shutdown().await?;
    let mut sink = [0u8; 4096];
    while stream.read(&mut sink).await? > 0 {}
    Ok(())
}

#[cfg(test)]
#[expect(clippy::expect_used, reason = "tests fail loudly on setup errors")]
pub(super) mod tests {
    use super::*;

    /// Asserts what every holder of the listener must find on it: 127.0.0.1
    /// only, the port not to be shared, closed in child programs, and an accept
    /// that does not block. No connection may be waiting. Must run inside a
    /// tokio runtime.
    pub(crate) fn assert_options(listener: &std::net::TcpListener) {
        let address = listener.local_addr().expect("the listener's address");
        assert_eq!(address.ip(), Ipv4Addr::LOCALHOST);
        assert_system_options(listener);
        let second = TcpSocket::new_v4().expect("a second socket");
        second.set_reuseaddr(true).expect("ask for address reuse");
        let bound = second.bind(address).and_then(|()| second.listen(1));
        let refusal = bound.expect_err("the port must not be shared");
        assert!(is_port_held(&refusal), "{refusal:?}");
        let accepted = listener.accept().expect_err("nothing is waiting");
        assert_eq!(accepted.kind(), io::ErrorKind::WouldBlock);
    }

    #[cfg(windows)]
    fn assert_system_options(listener: &std::net::TcpListener) {
        use std::os::windows::io::AsRawSocket as _;
        use windows::Win32::Foundation::{GetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT};
        use windows::Win32::Networking::WinSock::{
            SO_EXCLUSIVEADDRUSE, SOCKET, SOL_SOCKET, getsockopt,
        };
        let raw = usize::try_from(listener.as_raw_socket()).expect("a socket handle");
        let mut exclusive = [0u8; 4];
        let mut size = 4;
        // SAFETY: the socket is open for as long as `listener` is borrowed, and
        // `exclusive` is writable for the `size` bytes the call is told.
        let got = unsafe {
            let value = windows::core::PSTR(exclusive.as_mut_ptr());
            getsockopt(
                SOCKET(raw),
                SOL_SOCKET,
                SO_EXCLUSIVEADDRUSE,
                value,
                &raw mut size,
            )
        };
        assert_eq!(
            (got, u32::from_ne_bytes(exclusive)),
            (0, 1),
            "exclusive use"
        );
        let mut flags = 0;
        // SAFETY: as above, and `flags` is writable.
        unsafe { GetHandleInformation(HANDLE(raw as *mut _), &raw mut flags) }
            .expect("the handle's flags");
        assert_eq!(flags & HANDLE_FLAG_INHERIT.0, 0, "not inheritable");
    }

    #[cfg(unix)]
    fn assert_system_options(listener: &std::net::TcpListener) {
        use std::os::fd::AsRawFd as _;
        let raw = listener.as_raw_fd();
        let mut reuse: libc::c_int = 0;
        let mut size: libc::socklen_t = 4;
        // SAFETY: the descriptor is open for as long as `listener` is borrowed,
        // and `reuse` is writable for the `size` bytes the call is told.
        let got = unsafe {
            let value = (&raw mut reuse).cast();
            libc::getsockopt(
                raw,
                libc::SOL_SOCKET,
                libc::SO_REUSEADDR,
                value,
                &raw mut size,
            )
        };
        assert_eq!(got, 0);
        assert_ne!(reuse, 0, "address reuse");
        // SAFETY: as above; the call only reads the descriptor's flags.
        let flags = unsafe { libc::fcntl(raw, libc::F_GETFD) };
        assert_ne!(flags & libc::FD_CLOEXEC, 0, "close on exec");
    }

    #[tokio::test]
    async fn the_first_bind_sets_what_every_holder_shares() {
        let listener = bind(0).expect("bind a free port");
        assert_options(&listener.into_std().expect("take it from the runtime"));
    }

    #[test]
    fn only_a_lack_of_resources_pauses_accepting() {
        #[cfg(windows)]
        let (lasting, passing) = ([10024, 10055], [10054, 10053, 10038]);
        #[cfg(unix)]
        let (lasting, passing) = (
            [libc::EMFILE, libc::ENFILE, libc::ENOBUFS, libc::ENOMEM],
            [libc::ECONNABORTED, libc::EINVAL, libc::EPERM],
        );
        for code in lasting {
            assert!(
                is_out_of_resources(&io::Error::from_raw_os_error(code)),
                "{code}"
            );
        }
        for code in passing {
            assert!(
                !is_out_of_resources(&io::Error::from_raw_os_error(code)),
                "{code}"
            );
        }
        assert!(!is_out_of_resources(&io::ErrorKind::InvalidInput.into()));
    }
}
