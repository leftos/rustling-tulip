//! Reading one hook request: which requests the relay takes, and the event in
//! those it does.

use crate::hook::{self, Source};
use tokio::io::{AsyncBufRead, AsyncBufReadExt as _, AsyncReadExt as _};

/// The most bytes of a request's head, its blank line included.
const HEAD_LIMIT: usize = 16 * 1024;
/// The largest body that is passed on, the most the daemon takes.
const BODY_LIMIT: usize = 1024 * 1024;
/// The longest session id that is passed on. The app's own are far shorter, and
/// every waiting event keeps its id.
const SESSION_ID_LIMIT: usize = 128;
/// The longest line in a chunked body's framing.
const CHUNK_LINE_LIMIT: usize = 1024;
/// The most trailer lines after a chunked body.
const TRAILER_LIMIT: usize = 64;

/// The app session a request names.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Session {
    /// None: the agent runs outside the app.
    Outside,
    /// One that cannot be a session's id.
    Unsafe,
    Named(String),
}

/// A request the relay answers with 200.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Request {
    pub(super) session: Session,
    pub(super) source: Source,
    /// `None` when it was over [`BODY_LIMIT`]: it was read and discarded.
    pub(super) body: Option<Vec<u8>>,
}

/// Why a request is not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Refusal {
    /// The peer went away without a request: there is nobody to answer.
    Gone,
    /// It is not a complete, well-formed HTTP request.
    Unreadable,
    NotFound,
    WrongMethod,
    /// The host, the marker or the version is wrong, or a web page sent it.
    Forbidden,
}

/// How the body is delimited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Framing {
    Length(u64),
    Chunked,
}

struct Head<'a> {
    method: &'a str,
    path: &'a str,
    version: &'a str,
    headers: Vec<(&'a str, &'a str)>,
}

/// Reads one request sent to the relay on `port`, through the end of its body
/// and no further.
pub(super) async fn read(
    reader: &mut (impl AsyncBufRead + Unpin),
    port: u16,
) -> Result<Request, Refusal> {
    let bytes = read_head(reader).await?;
    let text = std::str::from_utf8(&bytes).map_err(|_| Refusal::Unreadable)?;
    let head = Head::parse(text).ok_or(Refusal::Unreadable)?;
    let framing = head.framing().ok_or(Refusal::Unreadable)?;
    head.check(port)?;
    let body = match framing {
        Framing::Length(length) => {
            let mut body = Body::default();
            read_part(reader, length, &mut body).await?;
            body
        }
        Framing::Chunked => read_chunked(reader).await?,
    };
    Ok(Request {
        session: head.session(),
        source: head.source(),
        body: body.whole,
    })
}

impl<'a> Head<'a> {
    fn parse(text: &'a str) -> Option<Self> {
        let mut lines = text.split("\r\n");
        let mut words = lines.next()?.split(' ');
        let (method, path, version) = (words.next()?, words.next()?, words.next()?);
        let is_request = !method.is_empty() && !path.is_empty() && version.starts_with("HTTP/");
        if !is_request || words.next().is_some() {
            return None;
        }
        let headers = lines.map(parse_header).collect::<Option<Vec<_>>>()?;
        Some(Self {
            method,
            path,
            version,
            headers,
        })
    }

    /// Every value of the header `name`, given in lower case.
    fn values(&self, name: &str) -> Vec<&'a str> {
        let mut values = Vec::new();
        for (header, value) in &self.headers {
            if header.eq_ignore_ascii_case(name) {
                values.push(*value);
            }
        }
        values
    }

    /// How the body ends; `None` when the headers contradict each other.
    fn framing(&self) -> Option<Framing> {
        let lengths = self.values("content-length");
        let encodings = self.values("transfer-encoding");
        match (lengths.as_slice(), encodings.as_slice()) {
            ([], []) => Some(Framing::Length(0)),
            ([length], []) if length.bytes().all(|byte| byte.is_ascii_digit()) => {
                length.parse().ok().map(Framing::Length)
            }
            ([], [encoding]) if encoding.eq_ignore_ascii_case("chunked") => Some(Framing::Chunked),
            _ => None,
        }
    }

    /// Whether this is a hook's request to the relay on `port`. The host check
    /// stops a name rebound to loopback, and a page cannot send the marker
    /// without a preflight, which gets a 405.
    fn check(&self, port: u16) -> Result<(), Refusal> {
        if self.path != "/hook" {
            return Err(Refusal::NotFound);
        }
        if self.method != "POST" {
            return Err(Refusal::WrongMethod);
        }
        let is_hook = self.version == "HTTP/1.1"
            && self.values("host") == [format!("127.0.0.1:{port}")]
            && self.values("x-rt-hook") == ["1"]
            && self.values("origin").is_empty();
        if is_hook {
            Ok(())
        } else {
            Err(Refusal::Forbidden)
        }
    }

    fn session(&self) -> Session {
        match self.values("x-rt-hook-session").as_slice() {
            [] | [""] => Session::Outside,
            [id] if id.len() <= SESSION_ID_LIMIT && hook::is_safe_session_id(id) => {
                Session::Named((*id).to_owned())
            }
            _ => Session::Unsafe,
        }
    }

    fn source(&self) -> Source {
        if self.values("x-rt-hook-source") == ["user"] {
            Source::User
        } else {
            Source::Injected
        }
    }
}

/// One header line as its name and trimmed value.
fn parse_header(line: &str) -> Option<(&str, &str)> {
    let (name, value) = line.split_once(':')?;
    let is_name = !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_graphic());
    let is_value = !value.bytes().any(|byte| matches!(byte, b'\r' | b'\n' | 0));
    (is_name && is_value).then(|| (name, value.trim_matches([' ', '\t'])))
}

/// Reads through the head's blank line and returns the head without it.
async fn read_head(reader: &mut (impl AsyncBufRead + Unpin)) -> Result<Vec<u8>, Refusal> {
    let mut head = Vec::new();
    loop {
        let chunk = reader.fill_buf().await.map_err(|_| Refusal::Gone)?;
        if chunk.is_empty() {
            let refusal = if head.is_empty() {
                Refusal::Gone
            } else {
                Refusal::Unreadable
            };
            return Err(refusal);
        }
        let before = head.len();
        let scan_from = before.saturating_sub(3);
        head.extend_from_slice(chunk);
        let blank = head[scan_from..]
            .windows(4)
            .position(|four| four == b"\r\n\r\n");
        let end = blank.map(|at| scan_from + at);
        if end.map_or(head.len(), |end| end + 4) > HEAD_LIMIT {
            return Err(Refusal::Unreadable);
        }
        if let Some(end) = end {
            reader.consume(end + 4 - before);
            head.truncate(end);
            return Ok(head);
        }
        let used = head.len() - before;
        reader.consume(used);
    }
}

/// A body as it is read; `None` once it passed [`BODY_LIMIT`].
struct Body {
    whole: Option<Vec<u8>>,
}

impl Default for Body {
    fn default() -> Self {
        Self {
            whole: Some(Vec::new()),
        }
    }
}

impl Body {
    fn add(&mut self, part: &[u8]) {
        if let Some(whole) = &mut self.whole {
            if whole.len() + part.len() > BODY_LIMIT {
                self.whole = None;
            } else {
                whole.extend_from_slice(part);
            }
        }
    }
}

/// Reads exactly `left` bytes into `body`.
async fn read_part(
    reader: &mut (impl AsyncBufRead + Unpin),
    mut left: u64,
    body: &mut Body,
) -> Result<(), Refusal> {
    while left > 0 {
        let chunk = reader.fill_buf().await.map_err(|_| Refusal::Gone)?;
        if chunk.is_empty() {
            return Err(Refusal::Unreadable);
        }
        let used = usize::try_from(left).map_or(chunk.len(), |left| left.min(chunk.len()));
        body.add(&chunk[..used]);
        reader.consume(used);
        left -= used as u64;
    }
    Ok(())
}

/// Reads a chunked body through its last trailer line.
async fn read_chunked(reader: &mut (impl AsyncBufRead + Unpin)) -> Result<Body, Refusal> {
    let mut body = Body::default();
    loop {
        let line = read_line(reader).await?;
        let size = chunk_size(&line).ok_or(Refusal::Unreadable)?;
        if size == 0 {
            break;
        }
        read_part(reader, size, &mut body).await?;
        if !read_line(reader).await?.is_empty() {
            return Err(Refusal::Unreadable);
        }
    }
    for _ in 0..TRAILER_LIMIT {
        if read_line(reader).await?.is_empty() {
            return Ok(body);
        }
    }
    Err(Refusal::Unreadable)
}

/// The size a chunk's first line gives, any extension left out.
fn chunk_size(line: &[u8]) -> Option<u64> {
    let digits = line.split(|byte| *byte == b';').next()?.trim_ascii();
    let is_hex = !digits.is_empty() && digits.iter().all(u8::is_ascii_hexdigit);
    let digits = std::str::from_utf8(digits).ok()?;
    is_hex.then(|| u64::from_str_radix(digits, 16).ok())?
}

/// Reads one line of chunk framing, without its line end.
async fn read_line(reader: &mut (impl AsyncBufRead + Unpin)) -> Result<Vec<u8>, Refusal> {
    let mut line = Vec::new();
    while !line.ends_with(b"\r\n") {
        if line.len() == CHUNK_LINE_LIMIT {
            return Err(Refusal::Unreadable);
        }
        line.push(reader.read_u8().await.map_err(|_| Refusal::Unreadable)?);
    }
    line.truncate(line.len() - 2);
    Ok(line)
}

#[cfg(test)]
#[expect(clippy::expect_used, reason = "tests fail loudly on setup errors")]
mod tests {
    use super::*;

    const PORT: u16 = 4711;
    const HEADERS: &str = "Host: 127.0.0.1:4711\r\nX-RT-Hook: 1\r\nX-RT-Hook-Session: s-1\r\n";

    async fn read_all(request: &str) -> Result<Request, Refusal> {
        read(&mut request.as_bytes(), PORT).await
    }

    fn taken(body: &str) -> Request {
        Request {
            session: Session::Named("s-1".to_owned()),
            source: Source::Injected,
            body: Some(body.as_bytes().to_vec()),
        }
    }

    #[tokio::test]
    async fn a_hook_request_gives_its_session_source_and_body() {
        let request = format!("POST /hook HTTP/1.1\r\n{HEADERS}Content-Length: 2\r\n\r\n{{}}");
        assert_eq!(read_all(&request).await, Ok(taken("{}")));

        for (value, source) in [
            ("user", Source::User),
            ("User", Source::Injected),
            ("user, user", Source::Injected),
        ] {
            let request =
                format!("POST /hook HTTP/1.1\r\n{HEADERS}x-rt-hook-source: {value}\r\n\r\n");
            let read = read_all(&request).await.expect("a hook request");
            assert_eq!(read.source, source, "{value}");
        }
    }

    #[tokio::test]
    async fn only_a_hook_post_to_this_relay_is_taken() {
        let host = "Host: 127.0.0.1:4711\r\n";
        let marker = "X-RT-Hook: 1\r\n";
        for (line, headers, refusal) in [
            (
                "GET /hook HTTP/1.1",
                format!("{host}{marker}"),
                Refusal::WrongMethod,
            ),
            (
                "OPTIONS /hook HTTP/1.1",
                host.to_owned(),
                Refusal::WrongMethod,
            ),
            (
                "POST / HTTP/1.1",
                format!("{host}{marker}"),
                Refusal::NotFound,
            ),
            (
                "POST /hook/s-1 HTTP/1.1",
                format!("{host}{marker}"),
                Refusal::NotFound,
            ),
            (
                "POST /hook HTTP/1.0",
                format!("{host}{marker}"),
                Refusal::Forbidden,
            ),
            ("POST /hook HTTP/1.1", marker.to_owned(), Refusal::Forbidden),
            (
                "POST /hook HTTP/1.1",
                format!("Host: localhost:4711\r\n{marker}"),
                Refusal::Forbidden,
            ),
            (
                "POST /hook HTTP/1.1",
                format!("Host: 127.0.0.1\r\n{marker}"),
                Refusal::Forbidden,
            ),
            (
                "POST /hook HTTP/1.1",
                format!("{host}{host}{marker}"),
                Refusal::Forbidden,
            ),
            ("POST /hook HTTP/1.1", host.to_owned(), Refusal::Forbidden),
            (
                "POST /hook HTTP/1.1",
                format!("{host}X-RT-Hook: 2\r\n"),
                Refusal::Forbidden,
            ),
            (
                "POST /hook HTTP/1.1",
                format!("{host}{marker}Origin: null\r\n"),
                Refusal::Forbidden,
            ),
        ] {
            let request = format!("{line}\r\n{headers}\r\n");
            assert_eq!(read_all(&request).await, Err(refusal), "{request}");
        }
    }

    #[tokio::test]
    async fn a_request_that_cannot_be_read_is_unreadable() {
        let long = "x".repeat(HEAD_LIMIT);
        for request in [
            "nonsense\r\n\r\n".to_owned(),
            "POST /hook HTTP/1.1".to_owned(),
            format!("POST /hook HTTP/1.1\r\n{HEADERS}no colon\r\n\r\n"),
            format!("POST /hook HTTP/1.1\r\n{HEADERS}Long: {long}\r\n\r\n"),
            format!("POST /hook HTTP/1.1\r\n{HEADERS}Content-Length: 3\r\n\r\n{{}}"),
            format!("POST /hook HTTP/1.1\r\n{HEADERS}Content-Length: +2\r\n\r\n{{}}"),
            format!("POST /hook HTTP/1.1\r\n{HEADERS}Content-Length: \r\n\r\n"),
            format!(
                "POST /hook HTTP/1.1\r\n{HEADERS}Content-Length: 2\r\nContent-Length: 2\r\n\r\n{{}}"
            ),
            format!("POST /hook HTTP/1.1\r\n{HEADERS}Transfer-Encoding: gzip\r\n\r\n"),
            format!("POST /hook HTTP/1.1\r\n{HEADERS}Transfer-Encoding: chunked\r\n\r\nzz\r\n"),
            format!(
                "POST /hook HTTP/1.1\r\n{HEADERS}Transfer-Encoding: chunked\r\n\r\n2\r\n{{}}x\r\n0\r\n\r\n"
            ),
        ] {
            assert_eq!(
                read_all(&request).await,
                Err(Refusal::Unreadable),
                "{request:.200}"
            );
        }
        assert_eq!(read_all("").await, Err(Refusal::Gone));
    }

    #[tokio::test]
    async fn a_session_is_missing_unsafe_or_named() {
        let longest = format!("X-RT-Hook-Session: {}\r\n", "x".repeat(128));
        let too_long = format!("X-RT-Hook-Session: {}\r\n", "x".repeat(129));
        for (header, session) in [
            ("", Session::Outside),
            ("X-RT-Hook-Session:\r\n", Session::Outside),
            ("X-RT-Hook-Session: a/../b\r\n", Session::Unsafe),
            (
                "X-RT-Hook-Session: a\r\nX-RT-Hook-Session: b\r\n",
                Session::Unsafe,
            ),
            (
                "X-RT-Hook-Session: a_B-9\r\n",
                Session::Named("a_B-9".to_owned()),
            ),
            (&longest, Session::Named("x".repeat(128))),
            (&too_long, Session::Unsafe),
        ] {
            let head = "POST /hook HTTP/1.1\r\nHost: 127.0.0.1:4711\r\nX-RT-Hook: 1\r\n";
            let read = read_all(&format!("{head}{header}\r\n")).await;
            assert_eq!(read.expect("a hook request").session, session, "{header}");
        }
    }

    #[tokio::test]
    async fn a_chunked_body_is_joined() {
        let head = format!("POST /hook HTTP/1.1\r\n{HEADERS}Transfer-Encoding: Chunked\r\n\r\n");
        let request =
            format!("{head}5\r\n{{\"a\":\r\nA;x=y\r\n\"123456\"}} \r\n0\r\nTrailer: t\r\n\r\n");
        assert_eq!(read_all(&request).await, Ok(taken("{\"a\":\"123456\"} ")));
    }

    #[tokio::test]
    async fn a_body_over_1_mib_is_read_to_its_end_and_discarded() {
        let body = "x".repeat(BODY_LIMIT + 1);
        let whole = &body[1..];
        let sized = |body: &str| {
            let length = body.len();
            format!("POST /hook HTTP/1.1\r\n{HEADERS}Content-Length: {length}\r\n\r\n{body}")
        };
        assert_eq!(read_all(&sized(whole)).await, Ok(taken(whole)));

        let request = sized(&body) + "next";
        let mut reader = request.as_bytes();
        let over = read(&mut reader, PORT).await.expect("a hook request");
        assert_eq!(over.body, None);
        assert_eq!(reader, b"next");

        let half = BODY_LIMIT / 2 + 1;
        let part = format!("{half:x}\r\n{}\r\n", &body[..half]);
        let chunked = format!("POST /hook HTTP/1.1\r\n{HEADERS}Transfer-Encoding: chunked\r\n\r\n");
        let over = read_all(&format!("{chunked}{part}{part}0\r\n\r\n")).await;
        assert_eq!(over.expect("a hook request").body, None);
    }
}
