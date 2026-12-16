//! A local stand-in for Linear's GraphQL endpoint, for the live Plan specs: a
//! daemon built with `e2e-loopback-peers` and given its origin in
//! `RUSTLING_TULIP_LINEAR_BASE_URL` reads its issues here instead of at
//! Linear. It answers from a [`Script`] the spec may change between asks, and
//! logs every request.
//!
//! The answers have the shapes the daemon's own fakes use
//! (`crates/daemon/src/linear.rs` and
//! `crates/daemon/src/plan_hub/test_support.rs`).

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use serde_json::{Map, Value, json};

/// The API key the server accepts, which a spec hands its daemon in
/// `LINEAR_API_KEY`. It opens nothing at Linear.
pub const FAKE_KEY: &str = "lin_api_e2e_fake";

/// The request line of every ask the daemon makes.
const ASK_LINE: &str = "POST /graphql HTTP/1.1";

/// How long one connection may stall a read or a write before the server
/// gives up on it.
const STREAM_TIMEOUT: Duration = Duration::from_secs(10);

/// One scripted issue. Its team is its identifier's prefix.
#[derive(Debug, Clone)]
pub struct ScriptedIssue {
    pub identifier: &'static str,
    /// The workflow state's name, such as `Blocked`.
    pub state: &'static str,
    /// The workflow state's type, such as `started`, which decides the read
    /// the issue is answered in.
    pub kind: &'static str,
    /// The scripted issue that blocks it.
    pub blocked_by: Option<&'static str>,
    pub description: &'static str,
    /// Each comment's author and body, oldest first.
    pub comments: Vec<(&'static str, &'static str)>,
}

impl ScriptedIssue {
    /// An issue in the state `state` of type `kind`, with no blocker, no
    /// description and no comment.
    pub fn new(identifier: &'static str, state: &'static str, kind: &'static str) -> Self {
        Self {
            identifier,
            state,
            kind,
            blocked_by: None,
            description: "",
            comments: Vec::new(),
        }
    }

    fn state_json(&self) -> Value {
        json!({ "name": self.state, "type": self.kind, "color": "#8b9cb3" })
    }

    /// What every issue answer holds.
    fn summary_json(&self) -> Value {
        let completed_at = (self.kind == "completed").then(|| chrono::Utc::now().to_rfc3339());
        json!({
            "id": format!("id-{}", self.identifier),
            "identifier": self.identifier,
            "url": url_of(self.identifier),
            "title": title_of(self.identifier),
            "team": { "key": team_of(self.identifier) },
            "state": self.state_json(),
            "priority": 2,
            "priorityLabel": "High",
            "completedAt": completed_at,
            "project": {
                "id": "project-e2e",
                "name": "Project e2e",
                "url": "https://linear.app/acme/project/e2e",
                "sortOrder": 1.0
            },
            "releases": { "nodes": [] }
        })
    }
}

/// The title the server gives the issue `identifier`.
pub fn title_of(identifier: &str) -> String {
    format!("Title of {identifier}")
}

fn url_of(identifier: &str) -> String {
    format!("https://linear.app/acme/issue/{identifier}")
}

fn team_of(identifier: &str) -> &str {
    identifier
        .split_once('-')
        .map_or(identifier, |(team, _)| team)
}

/// What the server answers from.
#[derive(Debug, Clone, Default)]
pub struct Script {
    /// The workspace's team keys.
    pub team_keys: Vec<&'static str>,
    pub issues: Vec<ScriptedIssue>,
}

impl Script {
    fn issue(&self, identifier: &str) -> Option<&ScriptedIssue> {
        self.issues
            .iter()
            .find(|issue| issue.identifier == identifier)
    }

    /// The team list and the workspace.
    fn context(&self) -> Value {
        let teams: Vec<Value> = self
            .team_keys
            .iter()
            .map(|key| json!({ "key": key }))
            .collect();
        json!({ "data": {
            "teams": { "nodes": teams },
            "organization": { "name": "acme workspace", "urlKey": "acme" }
        } })
    }

    /// The only page of the issues in a state of one of `kinds`, of the teams
    /// the filter in `variables` names.
    fn page(&self, variables: &Value, kinds: &[&str]) -> Value {
        let teams = &variables["filter"]["team"]["key"]["in"];
        let asked = |issue: &ScriptedIssue| {
            let team = team_of(issue.identifier);
            teams
                .as_array()
                .is_some_and(|teams| teams.iter().any(|key| key == team))
        };
        let nodes: Vec<Value> = self
            .issues
            .iter()
            .filter(|issue| kinds.contains(&issue.kind) && asked(issue))
            .map(|issue| self.board_issue(issue))
            .collect();
        json!({ "data": { "issues": {
            "nodes": nodes,
            "pageInfo": { "hasNextPage": false, "endCursor": null }
        } } })
    }

    fn board_issue(&self, issue: &ScriptedIssue) -> Value {
        let mut node = issue.summary_json();
        node["inverseRelations"] = self.blockers(issue);
        node["comments"] = json!({ "nodes": [] });
        node
    }

    fn blockers(&self, issue: &ScriptedIssue) -> Value {
        let nodes: Vec<Value> = issue
            .blocked_by
            .and_then(|blocker| self.issue(blocker))
            .map(|blocker| json!({ "type": "blocks", "issue": blocker.summary_json() }))
            .into_iter()
            .collect();
        json!({ "nodes": nodes })
    }

    /// One issue's whole detail, or Linear's answer for one it does not know.
    fn detail(&self, variables: &Value) -> Value {
        let asked = variables["id"].as_str().unwrap_or_default();
        let Some(issue) = self.issue(asked) else {
            return json!({ "data": null, "errors": [not_found()] });
        };
        let comments: Vec<Value> = issue
            .comments
            .iter()
            .map(|(author, body)| {
                json!({
                    "body": body,
                    "createdAt": "2026-11-17T10:30:00.000Z",
                    "user": { "name": author }
                })
            })
            .collect();
        let mut node = issue.summary_json();
        node["description"] = json!(issue.description);
        node["inverseRelations"] = self.blockers(issue);
        node["comments"] = json!({ "nodes": comments });
        node["children"] = json!({ "nodes": [] });
        json!({ "data": { "issue": node } })
    }

    /// The issue each alias asks for. Linear fails the whole query on one it
    /// does not know, with an error whose path is the alias.
    fn aliased_issues(&self, variables: &Value) -> Value {
        let mut data = Map::new();
        let mut errors = Vec::new();
        for (alias, identifier) in variables.as_object().into_iter().flatten() {
            if let Some(issue) = self.issue(identifier.as_str().unwrap_or_default()) {
                data.insert(alias.clone(), issue.summary_json());
            } else {
                let mut error = not_found();
                error["path"] = json!([alias]);
                errors.push(error);
            }
        }
        if errors.is_empty() {
            json!({ "data": data })
        } else {
            json!({ "data": null, "errors": errors })
        }
    }
}

fn not_found() -> Value {
    json!({
        "message": "Entity not found: Issue",
        "extensions": { "code": "INPUT_ERROR" }
    })
}

/// What a request asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Query {
    /// The team list and the workspace.
    Context,
    /// The Plan board's issues to do and in progress.
    Open,
    /// The Plan board's finished issues.
    Done,
    /// The Plan board's backlog.
    Backlog,
    /// One issue's detail.
    Issue,
    /// The issues of the title chips, one alias each.
    Issues,
    ReleaseCounts,
    /// Settings' Test button.
    Test,
    /// Anything else: the query's first line, or the request line of a
    /// request that is no ask at all.
    Unknown(String),
}

impl Query {
    fn of(request_line: &str, body: &Value) -> Self {
        if request_line != ASK_LINE {
            return Self::Unknown(request_line.to_owned());
        }
        let query = body["query"].as_str().unwrap_or_default();
        let name = query
            .strip_prefix("query ")
            .and_then(|rest| rest.split([' ', '(']).next());
        match name {
            Some("Context") => Self::Context,
            Some("PlanBoard") => Self::board_read(&body["variables"]["filter"]["state"]["type"]),
            Some("PlanIssue") => Self::Issue,
            Some("Issues") => Self::Issues,
            Some("ReleaseCounts") => Self::ReleaseCounts,
            Some("Test") => Self::Test,
            _ => Self::Unknown(query.lines().next().unwrap_or_default().to_owned()),
        }
    }

    /// The read whose filter on the state's type is `kinds`.
    fn board_read(kinds: &Value) -> Self {
        if kinds["eq"] == json!("completed") {
            Self::Done
        } else if kinds["in"] == json!(["backlog", "triage"]) {
            Self::Backlog
        } else if kinds["in"] == json!(["unstarted", "started"]) {
            Self::Open
        } else {
            Self::Unknown(format!("query PlanBoard over {kinds}"))
        }
    }
}

/// One request as the server saw it.
#[derive(Debug, Clone)]
pub struct Request {
    pub query: Query,
    pub variables: Value,
    /// Whether its `Authorization` header was exactly [`FAKE_KEY`]. Any
    /// other value is kept nowhere.
    pub keyed: bool,
}

/// A server on `127.0.0.1` answering Linear's queries from a [`Script`], on a
/// thread of its own until it is dropped.
pub struct LinearServer {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    script: Arc<Mutex<Script>>,
    requests: Arc<Mutex<Vec<Request>>>,
    thread: Option<JoinHandle<()>>,
}

impl LinearServer {
    /// Starts a server answering from `script`.
    pub fn start(script: Script) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port can be bound");
        let addr = listener.local_addr().expect("the listener has an address");
        let stop = Arc::new(AtomicBool::new(false));
        let script = Arc::new(Mutex::new(script));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let thread = {
            let stop = Arc::clone(&stop);
            let script = Arc::clone(&script);
            let requests = Arc::clone(&requests);
            std::thread::spawn(move || serve(&listener, &stop, &script, &requests))
        };
        Self {
            addr,
            stop,
            script,
            requests,
            thread: Some(thread),
        }
    }

    /// `http://127.0.0.1:<port>`, the value for
    /// `RUSTLING_TULIP_LINEAR_BASE_URL`.
    pub fn origin(&self) -> String {
        format!("http://127.0.0.1:{}", self.addr.port())
    }

    /// Changes what the next answers hold.
    pub fn change(&self, change: impl FnOnce(&mut Script)) {
        change(&mut self.script.lock().expect("script lock"));
    }

    /// Every request served so far, oldest first.
    pub fn requests(&self) -> Vec<Request> {
        self.requests.lock().expect("request log lock").clone()
    }
}

impl Drop for LinearServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wakes the blocked `accept`, which then sees the flag.
        let _ = TcpStream::connect(self.addr);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Answers each connection in turn until `stop` is set.
fn serve(
    listener: &TcpListener,
    stop: &AtomicBool,
    script: &Mutex<Script>,
    requests: &Mutex<Vec<Request>>,
) {
    for stream in listener.incoming() {
        if stop.load(Ordering::SeqCst) {
            return;
        }
        let Ok(mut stream) = stream else { continue };
        // A client that connects and stalls ends its own connection with a
        // read error, so the thread keeps accepting and `Drop` is answered.
        let _ = stream.set_read_timeout(Some(STREAM_TIMEOUT));
        let _ = stream.set_write_timeout(Some(STREAM_TIMEOUT));
        let request = parse(&read_request(&mut stream));
        let reply = {
            let script = script.lock().expect("script lock");
            answer(&request, &script)
        };
        requests.lock().expect("request log lock").push(request);
        let _ = stream.write_all(&reply);
        let _ = stream.flush();
    }
}

/// The request whose head and body are `text`.
fn parse(text: &str) -> Request {
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((text, ""));
    let keyed = head.lines().skip(1).any(|header| {
        header.split_once(':').is_some_and(|(name, value)| {
            name.trim().eq_ignore_ascii_case("authorization") && value.trim() == FAKE_KEY
        })
    });
    let mut body: Value = serde_json::from_str(body).unwrap_or_default();
    Request {
        query: Query::of(head.lines().next().unwrap_or_default(), &body),
        variables: body["variables"].take(),
        keyed,
    }
}

/// The bytes that answer `request`.
fn answer(request: &Request, script: &Script) -> Vec<u8> {
    if !request.keyed {
        let error = json!({
            "message": "Authentication required, not authenticated",
            "extensions": { "code": "AUTHENTICATION_ERROR" }
        });
        return http("401 Unauthorized", &json!({ "errors": [error] }));
    }
    let variables = &request.variables;
    let body = match &request.query {
        Query::Context | Query::Test => script.context(),
        Query::Open => script.page(variables, &["unstarted", "started"]),
        Query::Done => script.page(variables, &["completed"]),
        Query::Backlog => script.page(variables, &["backlog", "triage"]),
        Query::Issue => script.detail(variables),
        Query::Issues => script.aliased_issues(variables),
        // No scripted issue is in a release.
        Query::ReleaseCounts => json!({ "data": {} }),
        Query::Unknown(_) => {
            let error = json!({ "message": "the scripted server knows no such query" });
            return http("400 Bad Request", &json!({ "errors": [error] }));
        }
    };
    http("200 OK", &body)
}

/// An HTTP/1.1 answer with `status` and the JSON `body`.
fn http(status: &str, body: &Value) -> Vec<u8> {
    let body = body.to_string();
    let length = body.len();
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}"
    )
    .into_bytes()
}

/// One request's head and body as text, the body read to its
/// `Content-Length`.
fn read_request(stream: &mut TcpStream) -> String {
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let head_end = bytes.windows(4).position(|w| w == b"\r\n\r\n");
        if let Some(end) = head_end {
            let head = String::from_utf8_lossy(&bytes[..end]).to_ascii_lowercase();
            let length = head
                .lines()
                .find_map(|line| line.strip_prefix("content-length:"))
                .and_then(|value| value.trim().parse::<usize>().ok())
                .unwrap_or(0);
            if bytes.len() >= end + 4 + length {
                break;
            }
        }
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(count) => bytes.extend_from_slice(&chunk[..count]),
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}
