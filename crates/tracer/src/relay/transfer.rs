//! Moving a listening socket to another process.
//!
//! The receiving process gets its own handle to the same listener: the port,
//! the options set before the bind and the queue of waiting connections are
//! shared, and the listener stays open until its last holder closes it or
//! exits. The sender keeps its copy, and must keep it at least until the
//! receiver says it holds the listener: on macOS a descriptor whose sender
//! closed it while it was still in flight has been seen to arrive broken.

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

use std::io;
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
#[cfg(all(test, unix))]
pub(crate) use unix::receive_listener;
#[cfg(unix)]
pub(crate) use unix::{into_listener, receive_byte, send_listener};
#[cfg(windows)]
pub(crate) use windows::{adopt_listener, claim_port_exclusively, share_listener};

/// Checks that `listener`, which another process passed on, listens on `port`
/// of 127.0.0.1 as this program's own bind has it.
pub(super) fn check_listener(listener: &TcpListener, port: u16) -> io::Result<()> {
    let wrong = |what: String| Err(io::Error::new(io::ErrorKind::InvalidData, what));
    let expected = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let address = listener.local_addr()?;
    if address != expected {
        return wrong(format!("the socket is on {address}, not on {expected}"));
    }
    #[cfg(windows)]
    if !windows::is_exclusive(listener)? {
        return wrong("the socket would share its port".to_owned());
    }
    #[cfg(windows)]
    let listens = windows::is_listening(listener)?;
    #[cfg(unix)]
    let listens = unix::is_listening(listener)?;
    if !listens {
        return wrong("the socket does not listen".to_owned());
    }
    Ok(())
}

#[cfg(test)]
#[expect(clippy::expect_used, reason = "tests fail loudly on setup errors")]
pub(super) mod tests {
    use super::super::listen;
    use std::io::{BufRead as _, BufReader, Read as _, Write as _};
    use std::process::{Child, Command, Stdio};
    use std::task::Poll;
    use std::time::Duration;
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpListener;

    /// Names the driver's port to a test binary run as one of the processes.
    const DRIVER_ENV: &str = "RT_RELAY_TRANSFER_TEST_PORT";
    /// A hang guard, never a must-beat bound.
    const GUARD: Duration = Duration::from_secs(240);
    /// How many connections wait in the queue at each step.
    const WAITING: usize = 20;

    /// How a listener travels between two test processes.
    #[cfg(windows)]
    mod route {
        use super::super::{adopt_listener, share_listener};
        use tokio::net::TcpListener;

        #[derive(Default)]
        pub(super) struct Route;

        #[expect(
            clippy::unused_self,
            reason = "the Unix route keeps its sockets in itself"
        )]
        impl Route {
            pub(super) fn address(&mut self) -> String {
                std::process::id().to_string()
            }

            pub(super) fn give(&mut self, listener: &TcpListener, address: &str) -> String {
                let pid = address.parse().expect("a process id");
                let bytes = share_listener(listener, pid).expect("share the listener");
                serde_json::to_string(&bytes).expect("encode the shared listener")
            }

            pub(super) fn take(&mut self, parcel: &str) -> std::net::TcpListener {
                let bytes: Vec<u8> = serde_json::from_str(parcel).expect("a parcel");
                adopt_listener(&bytes).expect("adopt the listener")
            }
        }
    }

    /// How a listener travels between two test processes.
    #[cfg(unix)]
    mod route {
        use super::super::receive_listener;
        use super::super::unix::send_descriptors;
        use std::os::fd::AsRawFd as _;
        use std::os::unix::net::{UnixListener, UnixStream};
        use tokio::net::TcpListener;

        #[derive(Default)]
        pub(super) struct Route {
            inbox: Option<UnixListener>,
            links: Vec<UnixStream>,
        }

        impl Route {
            pub(super) fn address(&mut self) -> String {
                let path = std::env::temp_dir().join(format!("rt-mv-{}.sock", std::process::id()));
                let _ = std::fs::remove_file(&path);
                self.inbox = Some(UnixListener::bind(&path).expect("bind the inbox"));
                path.to_str().expect("a UTF-8 temp folder").to_owned()
            }

            pub(super) fn give(&mut self, listener: &TcpListener, address: &str) -> String {
                let link = UnixStream::connect(address).expect("reach the inbox");
                send_descriptors(&link, b"x", &[listener.as_raw_fd()]).expect("send the listener");
                self.links.push(link);
                "sent".to_owned()
            }

            pub(super) fn take(&mut self, _parcel: &str) -> std::net::TcpListener {
                let inbox = self.inbox.take().expect("an inbox");
                let (link, address) = inbox.accept().expect("a sender");
                if let Some(path) = address.as_pathname() {
                    let _ = std::fs::remove_file(path);
                }
                let listener = receive_listener(&link).expect("receive the listener");
                self.links.push(link);
                listener
            }
        }
    }

    /// A test binary run as another process, as its driver sees it. Killed when
    /// dropped.
    pub(crate) struct Remote {
        child: Child,
        link: BufReader<std::net::TcpStream>,
    }

    impl Remote {
        /// Starts the process whose side `test` is, an ignored test that calls
        /// [`obey_driver`].
        pub(crate) fn start(test: &str) -> Self {
            let driver = std::net::TcpListener::bind("127.0.0.1:0").expect("bind the driver");
            let port = driver.local_addr().expect("the driver's address").port();
            let child = Command::new(std::env::current_exe().expect("the test binary"))
                .args([test, "--exact", "--ignored", "--nocapture"])
                .env(DRIVER_ENV, port.to_string())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .spawn()
                .expect("start a holder process");
            let (link, _) = driver.accept().expect("the holder's connection");
            link.set_read_timeout(Some(GUARD))
                .expect("set the hang guard");
            Self {
                child,
                link: BufReader::new(link),
            }
        }

        /// Sends one command, to a process that may not live to answer it.
        pub(crate) fn tell(&mut self, command: &str) {
            writeln!(self.link.get_mut(), "{command}").expect("send a command");
        }

        /// Waits until the process has ended by itself or was ended.
        pub(crate) fn ended(&mut self) {
            self.child.wait().expect("wait for the process");
        }

        /// Sends one command and returns the process's answer to it.
        pub(crate) fn ask(&mut self, command: &str) -> String {
            self.tell(command);
            let mut answer = String::new();
            let read = self.link.read_line(&mut answer).expect("hung: no answer");
            assert_ne!(read, 0, "the holder process ended on {command:.20?}");
            answer.trim_end().to_owned()
        }

        fn kill(&mut self) {
            self.child.kill().expect("kill the holder process");
            self.child.wait().expect("wait for the holder process");
        }
    }

    impl Drop for Remote {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    /// The process side: it holds at most one listener and obeys one command
    /// a line until the driver hangs up.
    #[derive(Default)]
    struct Holder {
        route: route::Route,
        listener: Option<TcpListener>,
    }

    impl Holder {
        /// Keeps `listener` with an accept pending on it, so the runtime polls
        /// it in this process from here on.
        async fn hold(&mut self, listener: TcpListener) {
            let waiting =
                std::future::poll_fn(|cx| Poll::Ready(listener.poll_accept(cx).is_pending()));
            assert!(waiting.await, "no connection is queued yet");
            self.listener = Some(listener);
        }

        async fn obey(&mut self, line: &str) -> String {
            let (verb, rest) = line.split_once(' ').unwrap_or((line, ""));
            match verb {
                "bind" => {
                    let listener = listen::bind(0).expect("bind a free port");
                    let port = listener.local_addr().expect("the address").port();
                    self.hold(listener).await;
                    port.to_string()
                }
                "address" => self.route.address(),
                "give" => {
                    let listener = self.listener.as_ref().expect("a listener");
                    self.route.give(listener, rest)
                }
                "take" => {
                    let listener = self.route.take(rest);
                    listen::tests::assert_options(&listener);
                    let listener = TcpListener::from_std(listener).expect("register the listener");
                    self.hold(listener).await;
                    "taken".to_owned()
                }
                "serve" => {
                    let listener = self.listener.as_ref().expect("a listener");
                    for _ in 0..WAITING {
                        let (mut stream, _) = listener.accept().await.expect("accept");
                        stream.write_all(rest.as_bytes()).await.expect("answer");
                    }
                    "served".to_owned()
                }
                other => unreachable!("no command {other:?}"),
            }
        }
    }

    #[test]
    #[ignore = "a_listener_moves_twice_and_loses_no_waiting_connection runs it as its processes"]
    fn holder_process() {
        let mut holder = Holder::default();
        obey_driver(async |line: String| holder.obey(&line).await);
    }

    /// The process side of [`Remote`]: answers each command with what `obey`
    /// makes of it until the driver hangs up. Does nothing without a driver.
    pub(crate) fn obey_driver(mut obey: impl AsyncFnMut(String) -> String) {
        let Ok(port) = std::env::var(DRIVER_ENV) else {
            return;
        };
        let port: u16 = port.parse().expect("the driver's port");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build the runtime");
        runtime.block_on(async {
            let link = tokio::net::TcpStream::connect(("127.0.0.1", port)).await;
            let (read, mut write) = link.expect("reach the driver").into_split();
            let mut lines = tokio::io::BufReader::new(read).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let answer = obey(line).await + "\n";
                write
                    .write_all(answer.as_bytes())
                    .await
                    .expect("answer the driver");
            }
        });
    }

    fn connect(port: u16) -> Vec<std::net::TcpStream> {
        let dial = |_| {
            let stream = std::net::TcpStream::connect(("127.0.0.1", port)).expect("connect");
            stream
                .set_read_timeout(Some(GUARD))
                .expect("set the hang guard");
            stream
        };
        (0..WAITING).map(dial).collect()
    }

    fn assert_answered(waiting: Vec<std::net::TcpStream>, by: &str) {
        for mut stream in waiting {
            let mut answer = String::new();
            stream.read_to_string(&mut answer).expect("hung: no answer");
            assert_eq!(answer, by);
        }
    }

    #[tokio::test]
    async fn only_a_listener_on_the_right_port_passes_the_check() {
        let listener = listen::bind(0).expect("bind a free port");
        let listener = listener.into_std().expect("take it from the runtime");
        let port = listener.local_addr().expect("its address").port();
        super::check_listener(&listener, port).expect("it is as it should be");
        assert!(super::check_listener(&listener, port ^ 1).is_err(), "port");

        let everywhere = std::net::TcpListener::bind("0.0.0.0:0").expect("bind");
        let port = everywhere.local_addr().expect("its address").port();
        assert!(super::check_listener(&everywhere, port).is_err(), "address");

        let socket = tokio::net::TcpSocket::new_v4().expect("a socket");
        #[cfg(windows)]
        super::claim_port_exclusively(&socket).expect("claim the port");
        let any = std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, 0));
        socket.bind(any).expect("bind a free port");
        let port = socket.local_addr().expect("its address").port();
        let deaf = unlistening(socket);
        assert!(super::check_listener(&deaf, port).is_err(), "deaf");
    }

    /// `socket`, which does not listen, as a listener.
    #[cfg(windows)]
    fn unlistening(socket: tokio::net::TcpSocket) -> std::net::TcpListener {
        use std::os::windows::io::{FromRawSocket as _, IntoRawSocket as _};
        // SAFETY: the socket is given up here, so the listener alone owns it.
        unsafe { std::net::TcpListener::from_raw_socket(socket.into_raw_socket()) }
    }

    /// `socket`, which does not listen, as a listener.
    #[cfg(unix)]
    fn unlistening(socket: tokio::net::TcpSocket) -> std::net::TcpListener {
        use std::os::fd::{FromRawFd as _, IntoRawFd as _};
        // SAFETY: the socket is given up here, so the listener alone owns it.
        unsafe { std::net::TcpListener::from_raw_fd(socket.into_raw_fd()) }
    }

    #[test]
    fn a_listener_moves_twice_and_loses_no_waiting_connection() {
        let start = || Remote::start("relay::transfer::tests::holder_process");
        let (mut first, mut second, mut third) = (start(), start(), start());
        let port: u16 = first.ask("bind").parse().expect("the port");

        let address = second.ask("address");
        let parcel = first.ask(&format!("give {address}"));
        assert_eq!(second.ask(&format!("take {parcel}")), "taken");
        let waiting = connect(port);
        first.kill();
        assert_eq!(second.ask("serve second"), "served");
        assert_answered(waiting, "second");
        let later = connect(port);
        assert_eq!(second.ask("serve second"), "served");
        assert_answered(later, "second");

        let address = third.ask("address");
        let parcel = second.ask(&format!("give {address}"));
        assert_eq!(third.ask(&format!("take {parcel}")), "taken");
        let waiting = connect(port);
        second.kill();
        assert_eq!(third.ask("serve third"), "served");
        assert_answered(waiting, "third");
    }
}
