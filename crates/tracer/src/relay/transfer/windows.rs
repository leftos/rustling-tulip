//! The Windows way: `WSADuplicateSocketW` writes a description of the socket
//! that only the named process can open.

use std::io;
use std::net::TcpListener;
use std::os::windows::io::{AsRawSocket, FromRawSocket as _};
use windows::Win32::Foundation::{HANDLE, HANDLE_FLAG_INHERIT, HANDLE_FLAGS, SetHandleInformation};
use windows::Win32::Networking::WinSock::{
    FROM_PROTOCOL_INFO, SO_ACCEPTCONN, SO_EXCLUSIVEADDRUSE, SOCKET, SOL_SOCKET,
    WSA_FLAG_NO_HANDLE_INHERIT, WSA_FLAG_OVERLAPPED, WSADATA, WSADuplicateSocketW,
    WSAPROTOCOL_INFOW, WSASocketW, WSAStartup, getsockopt, setsockopt,
};
use windows::core::PSTR;

/// Winsock 2.2, as `WSAStartup` takes it.
const WINSOCK_VERSION: u16 = 0x0202;

/// The size of the description `share_listener` writes.
const INFO_SIZE: usize = size_of::<WSAPROTOCOL_INFOW>();

/// Makes `socket`, not yet bound, refuse to share its port: without it another
/// process could bind the same port beside this one and take its connections.
pub(crate) fn claim_port_exclusively(socket: &impl AsRawSocket) -> io::Result<()> {
    let raw = SOCKET(usize::try_from(socket.as_raw_socket()).map_err(io::Error::other)?);
    let on = 1i32.to_ne_bytes();
    // SAFETY: `raw` is open for as long as `socket` is borrowed, and `on` is
    // the 32-bit boolean the option takes.
    if unsafe { setsockopt(raw, SOL_SOCKET, SO_EXCLUSIVEADDRUSE, Some(&on)) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Whether `socket` refuses to share its port.
pub(super) fn is_exclusive(socket: &impl AsRawSocket) -> io::Result<bool> {
    is_set(socket, SO_EXCLUSIVEADDRUSE)
}

/// Whether `socket` listens.
pub(super) fn is_listening(socket: &impl AsRawSocket) -> io::Result<bool> {
    is_set(socket, SO_ACCEPTCONN)
}

/// Whether the boolean `option` of `socket` is on.
fn is_set(socket: &impl AsRawSocket, option: i32) -> io::Result<bool> {
    let raw = SOCKET(usize::try_from(socket.as_raw_socket()).map_err(io::Error::other)?);
    let mut value = [0u8; 4];
    let mut size = 4;
    // SAFETY: `raw` is open for as long as `socket` is borrowed, and `value` is
    // writable for the `size` bytes the call is told.
    let got = unsafe {
        let value = PSTR(value.as_mut_ptr());
        getsockopt(raw, SOL_SOCKET, option, value, &raw mut size)
    };
    if got != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(value != [0; 4])
}

/// Shares `listener` with the process `pid` and returns the bytes that
/// process passes to [`adopt_listener`], once. No other process can use them.
pub(crate) fn share_listener(listener: &impl AsRawSocket, pid: u32) -> io::Result<Vec<u8>> {
    let socket = SOCKET(usize::try_from(listener.as_raw_socket()).map_err(io::Error::other)?);
    let mut info = WSAPROTOCOL_INFOW::default();
    // SAFETY: `socket` is open for as long as `listener` is borrowed, and
    // `info` is a writable structure of the type the call fills.
    if unsafe { WSADuplicateSocketW(socket, pid, &raw mut info) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `info` is initialised plain data of exactly `INFO_SIZE` bytes
    // with no padding (32-bit fields, a GUID and UTF-16 units), and outlives
    // the copy.
    let bytes = unsafe { std::slice::from_raw_parts((&raw const info).cast::<u8>(), INFO_SIZE) };
    Ok(bytes.to_vec())
}

/// Opens the listener another process shared with this one. The handle is not
/// inherited by child processes, and the listener is non-blocking.
pub(crate) fn adopt_listener(bytes: &[u8]) -> io::Result<TcpListener> {
    if bytes.len() != INFO_SIZE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "a shared listener is {INFO_SIZE} bytes, not {}",
                bytes.len()
            ),
        ));
    }
    start_winsock()?;
    // SAFETY: `bytes` holds exactly one structure, every bit pattern of which
    // is valid, and the read does not need it aligned.
    let info = unsafe { bytes.as_ptr().cast::<WSAPROTOCOL_INFOW>().read_unaligned() };
    let flags = WSA_FLAG_OVERLAPPED | WSA_FLAG_NO_HANDLE_INHERIT;
    // SAFETY: `info` outlives the call, which only reads it, and Winsock is
    // started.
    let socket = unsafe {
        WSASocketW(
            FROM_PROTOCOL_INFO,
            FROM_PROTOCOL_INFO,
            FROM_PROTOCOL_INFO,
            Some(&raw const info),
            0,
            flags,
        )
    }?;
    let raw = u64::try_from(socket.0).map_err(io::Error::other)?;
    // SAFETY: the call above returned this socket to us alone, so the listener
    // is its only owner here.
    let listener = unsafe { TcpListener::from_raw_socket(raw) };
    // The flag above has no effect on a socket opened from a description.
    // SAFETY: `listener` keeps the handle open for the call.
    unsafe {
        SetHandleInformation(
            HANDLE(socket.0 as *mut _),
            HANDLE_FLAG_INHERIT.0,
            HANDLE_FLAGS(0),
        )
    }?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

/// Starts Winsock for this process, which the standard library does only once
/// it opens a socket of its own. Starts are counted, so one more is harmless.
fn start_winsock() -> io::Result<()> {
    let mut data = WSADATA::default();
    // SAFETY: `data` is a writable structure of the type the call fills.
    match unsafe { WSAStartup(WINSOCK_VERSION, &raw mut data) } {
        0 => Ok(()),
        code => Err(io::Error::from_raw_os_error(code)),
    }
}
