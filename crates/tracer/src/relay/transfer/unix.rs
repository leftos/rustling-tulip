//! The Unix way: the descriptor travels as `SCM_RIGHTS` ancillary data over a
//! connected Unix socket.

use std::io;
use std::net::TcpListener;
use std::os::fd::{AsRawFd, FromRawFd as _, OwnedFd, RawFd};
#[cfg(test)]
use std::os::unix::net::UnixStream;
use tokio::io::Interest;

/// The size of one descriptor in a message. A descriptor is four bytes on
/// every supported platform.
const FD_SIZE: libc::c_uint = 4;

/// Room for the control messages of one message, aligned for their headers. It
/// is as large as the systems let a sender fill, so that whatever arrives can
/// be read, and closed.
type ControlBuffer = [u64; CONTROL_SIZE as usize / 8];
const CONTROL_SIZE: libc::c_uint = 2048;

/// Sends a duplicate of `listener` over `link` along with the first bytes of
/// `data`, and returns how many those are. The caller keeps its own copy.
pub(crate) async fn send_listener(
    link: &tokio::net::UnixStream,
    data: &[u8],
    listener: &impl AsRawFd,
) -> io::Result<usize> {
    let descriptors = [listener.as_raw_fd()];
    let send = || send_descriptors(link, data, &descriptors);
    link.async_io(Interest::WRITABLE, send).await
}

/// Sends the start of `data`, which must not be empty, with all of
/// `descriptors` in one message.
pub(super) fn send_descriptors(
    link: &impl AsRawFd,
    data: &[u8],
    descriptors: &[RawFd],
) -> io::Result<usize> {
    let size = libc::c_uint::try_from(size_of_val(descriptors)).map_err(io::Error::other)?;
    // SAFETY: a pure size computation.
    let space = unsafe { libc::CMSG_SPACE(size) };
    if space > CONTROL_SIZE {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut control: ControlBuffer = [0; CONTROL_SIZE as usize / 8];
    // `sendmsg` only reads what this points at.
    let mut data = libc::iovec {
        iov_base: data.as_ptr().cast_mut().cast(),
        iov_len: data.len(),
    };
    let mut message = message(&mut data, &mut control);
    message.msg_controllen = space as _;
    // SAFETY: `message` points at `control`, which is aligned for a header and
    // has room for one with all of `descriptors` behind it, as checked above;
    // the pointers to both come from `message`, and `control` outlives the
    // block.
    unsafe {
        let header = libc::CMSG_FIRSTHDR(&raw const message);
        (*header).cmsg_level = libc::SOL_SOCKET;
        (*header).cmsg_type = libc::SCM_RIGHTS;
        (*header).cmsg_len = libc::CMSG_LEN(size) as _;
        let mut slot = libc::CMSG_DATA(header).cast::<RawFd>();
        for descriptor in descriptors {
            slot.write_unaligned(*descriptor);
            slot = slot.add(1);
        }
    }
    // SAFETY: `message` and the buffers it points at outlive the call.
    let sent = retry(|| unsafe { libc::sendmsg(link.as_raw_fd(), &raw const message, 0) })?;
    usize::try_from(sent).map_err(io::Error::other)
}

/// Whether `socket` listens. macOS does not answer the portable question
/// (`SO_ACCEPTCONN`), but tells the state of a TCP socket.
#[cfg(target_os = "macos")]
pub(super) fn is_listening(socket: &impl AsRawFd) -> io::Result<bool> {
    /// From `netinet/tcp_fsm.h`.
    const TCPS_LISTEN: u8 = 1;
    // The first byte of the answer.
    let mut state = 0u8;
    let mut size: libc::socklen_t = 1;
    // SAFETY: the descriptor is open for as long as `socket` is borrowed, and
    // `state` is writable for the `size` bytes the call is told, which gets no
    // more of the answer than that.
    let got = unsafe {
        libc::getsockopt(
            socket.as_raw_fd(),
            libc::IPPROTO_TCP,
            libc::TCP_CONNECTION_INFO,
            (&raw mut state).cast(),
            &raw mut size,
        )
    };
    if got != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(state == TCPS_LISTEN)
}

/// Whether `socket` listens.
#[cfg(not(target_os = "macos"))]
pub(super) fn is_listening(socket: &impl AsRawFd) -> io::Result<bool> {
    let mut listens: libc::c_int = 0;
    let mut size: libc::socklen_t = 4;
    // SAFETY: the descriptor is open for as long as `socket` is borrowed, and
    // `listens` is writable for the `size` bytes the call is told.
    let got = unsafe {
        libc::getsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_ACCEPTCONN,
            (&raw mut listens).cast(),
            &raw mut size,
        )
    };
    if got != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(listens != 0)
}

/// Receives the listener [`send_listener`] sent over `link`. Only the first
/// byte of data is read.
#[cfg(test)]
pub(crate) fn receive_listener(link: &UnixStream) -> io::Result<TcpListener> {
    let (byte, descriptors) = receive_byte(link)?;
    if byte.is_none() {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    into_listener(descriptors)
}

/// Receives the next byte on `link`, `None` at its end, and the descriptors
/// that came with it. A plain read would lose those.
pub(crate) fn receive_byte(link: &impl AsRawFd) -> io::Result<(Option<u8>, Vec<OwnedFd>)> {
    let mut byte = [0u8; 1];
    let mut control: ControlBuffer = [0; CONTROL_SIZE as usize / 8];
    let mut data = one_byte(&mut byte);
    let mut message = message(&mut data, &mut control);
    // SAFETY: `message` and the writable buffers it points at outlive the call.
    let read = retry(|| unsafe { libc::recvmsg(link.as_raw_fd(), &raw mut message, 0) })?;
    // SAFETY: `recvmsg` filled `message`, and `control`, which it points at, is
    // alive and not otherwise used.
    let descriptors = unsafe { take_descriptors(&raw const message) };
    if message.msg_flags & libc::MSG_CTRUNC != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the message carried more than there is room for",
        ));
    }
    Ok(((read > 0).then_some(byte[0]), descriptors))
}

/// Makes the one descriptor in `descriptors` a listener that is non-blocking
/// and closed in child programs. Any other number is refused, and all are
/// closed.
pub(crate) fn into_listener(mut descriptors: Vec<OwnedFd>) -> io::Result<TcpListener> {
    let (Some(descriptor), true) = (descriptors.pop(), descriptors.is_empty()) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the message did not carry exactly one listener",
        ));
    };
    // SAFETY: the descriptor is open and owned by `descriptor`.
    let set = unsafe { libc::fcntl(descriptor.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) };
    if set == -1 {
        return Err(io::Error::last_os_error());
    }
    let listener = TcpListener::from(descriptor);
    listener.set_nonblocking(true)?;
    Ok(listener)
}

/// Takes ownership of every descriptor `message` carries.
///
/// # Safety
///
/// `message` must be as `recvmsg` filled it, its control buffer alive and
/// reachable through it, and this must be called once for it.
unsafe fn take_descriptors(message: *const libc::msghdr) -> Vec<OwnedFd> {
    let mut descriptors = Vec::new();
    // SAFETY: the caller vouches for `message`.
    let mut header = unsafe { libc::CMSG_FIRSTHDR(message) };
    while !header.is_null() {
        // SAFETY: a non-null header lies whole inside the control buffer. It is
        // read through the raw pointer, which covers the whole buffer.
        let (level, kind, length) = unsafe {
            (
                (*header).cmsg_level,
                (*header).cmsg_type,
                (*header).cmsg_len,
            )
        };
        if level == libc::SOL_SOCKET && kind == libc::SCM_RIGHTS {
            // SAFETY: a pure size computation.
            let head = unsafe { libc::CMSG_LEN(0) };
            let count = (length as usize).saturating_sub(head as usize) / FD_SIZE as usize;
            // SAFETY: `header` was not narrowed to a reference, so the pointer
            // to its data reaches all of the buffer behind it.
            let data = unsafe { libc::CMSG_DATA(header) }.cast::<RawFd>();
            for index in 0..count {
                // SAFETY: the kernel wrote `count` descriptors behind the header
                // and opened each for this process alone, and each is taken once.
                let descriptor = unsafe { OwnedFd::from_raw_fd(data.add(index).read_unaligned()) };
                descriptors.push(descriptor);
            }
        }
        // SAFETY: `header` is a header of `message`, for which the caller
        // vouches.
        header = unsafe { libc::CMSG_NXTHDR(message, header) };
    }
    descriptors
}

fn one_byte(byte: &mut [u8; 1]) -> libc::iovec {
    libc::iovec {
        iov_base: byte.as_mut_ptr().cast(),
        iov_len: 1,
    }
}

/// A message of `data` with all of `control` for its control messages.
fn message(data: &mut libc::iovec, control: &mut ControlBuffer) -> libc::msghdr {
    // SAFETY: `msghdr` is plain data for which all zeroes is a valid value.
    let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
    message.msg_iov = data;
    message.msg_iovlen = 1;
    message.msg_control = control.as_mut_ptr().cast();
    message.msg_controllen = CONTROL_SIZE as _;
    message
}

/// Runs `call` again for as long as a signal interrupts it.
fn retry(mut call: impl FnMut() -> isize) -> io::Result<isize> {
    loop {
        let result = call();
        if result >= 0 {
            return Ok(result);
        }
        let err = io::Error::last_os_error();
        if err.kind() != io::ErrorKind::Interrupted {
            return Err(err);
        }
    }
}

#[cfg(test)]
#[expect(clippy::expect_used, reason = "tests fail loudly on setup errors")]
mod tests {
    use super::*;
    use std::io::Read as _;

    #[test]
    fn a_message_with_two_descriptors_is_refused_and_leaks_neither() {
        let (sender, receiver) = UnixStream::pair().expect("a link");
        let (first, mut first_peer) = UnixStream::pair().expect("a pair");
        let (second, mut second_peer) = UnixStream::pair().expect("a pair");
        send_descriptors(&sender, b"x", &[first.as_raw_fd(), second.as_raw_fd()])
            .expect("send two descriptors");

        let refusal = receive_listener(&receiver).expect_err("two are one too many");

        assert_eq!(refusal.kind(), io::ErrorKind::InvalidData);
        drop((first, second));
        for peer in [&mut first_peer, &mut second_peer] {
            peer.set_nonblocking(true).expect("do not wait");
            // The end of file comes only once every copy of the other side is
            // closed; a leaked one leaves this read with nothing yet.
            let read = peer.read(&mut [0u8; 1]);
            assert_eq!(read.expect("a copy was leaked"), 0);
        }
    }
}
