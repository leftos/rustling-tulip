//! The Plan tab's board read: Linear's paged query, its mapping into the
//! board's wire types, the plan order, what a blocked issue waits on and the
//! wait after a rate limit.

use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::Duration;

use chrono::{DateTime, Utc};
use protocol::{
    LinearState, LinearStateKind, PlanColumn, PlanIssue, PlanIssueRef, PlanProject, PlanWait,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::linear::{
    LinearError, LinearReply, LinearTransport, RateHeaders, error_list, graphql_error,
    is_authentication_error, priority_level, state_kind, status_error, take_data,
};
use crate::user_env::Secret;

/// Issues per page.
const PAGE_SIZE: u32 = 100;
/// The most pages one read may fetch before it fails.
const MAX_PAGES: u32 = 20;
/// How long to wait between reads when the last reply did not limit them.
const POLL_INTERVAL: Duration = Duration::from_secs(60);
/// The longest wait after a rate limit or an exhausted limit.
const MAX_RATE_LIMIT_WAIT: Duration = Duration::from_secs(3600);
/// How far back the Done read looks: an ISO 8601 duration from now.
const RECENTLY_COMPLETED: &str = "-P7D";
/// The GraphQL error code Linear answers a rate limit with.
const RATE_LIMITED_ERROR: &str = "RATELIMITED";
/// The prefix of a blocked issue's note comment.
const WAITING_PREFIX: &str = "Waiting:";
/// The board's query: one page of issues with their project, parent, labels,
/// releases, blockers and newest `Waiting:` comment.
const PLAN_BOARD_QUERY: &str = r#"query PlanBoard($filter: IssueFilter, $first: Int, $after: String) {
  issues(filter: $filter, first: $first, after: $after) {
    nodes {
      id identifier url title sortOrder subIssueSortOrder priority priorityLabel updatedAt completedAt
      team { key }
      state { name type color }
      project { id name url sortOrder }
      parent { id identifier state { type } }
      assignee { name }
      labels(first: 10) { nodes { name } }
      releases(first: 5) { nodes { name } }
      inverseRelations(first: 10) { nodes { type issue { identifier title url state { name type } } } }
      comments(filter: {body: {startsWith: "Waiting:"}}, orderBy: createdAt, first: 1) { nodes { body createdAt } }
    }
    pageInfo { hasNextPage endCursor }
  }
}"#;

/// Which of a team's issues a read asks Linear for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scope {
    Open,
    Done,
    Backlog,
}

/// What one read used: the requests sent, what they cost together and what
/// the last reply said about the rate limit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Usage {
    pub(crate) requests: u32,
    pub(crate) complexity: u64,
    pub(crate) last_rate: RateHeaders,
    pub(crate) rate_limited: bool,
}

/// One scope's read: its issues in order, its projects in project order and
/// the project sort keys the join needs.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct BoardRead {
    pub(crate) issues: Vec<PlanIssue>,
    pub(crate) projects: Vec<PlanProject>,
    sort_orders: HashMap<String, f64>,
}

impl BoardRead {
    fn empty() -> Self {
        Self {
            issues: Vec::new(),
            projects: Vec::new(),
            sort_orders: HashMap::new(),
        }
    }
}

/// Read the open issues of `team_keys`' teams: their unstarted and started
/// states, in plan order.
///
/// # Errors
///
/// Any page failure fails the whole read; see [`LinearError`].
pub(crate) async fn read_open(
    transport: &dyn LinearTransport,
    key: &Secret,
    team_keys: &[String],
) -> (Result<BoardRead, LinearError>, Usage) {
    read_scope(transport, key, team_keys, Scope::Open).await
}

/// Read the issues of `team_keys`' teams completed in the last seven days,
/// newest first.
///
/// # Errors
///
/// Any page failure fails the whole read; see [`LinearError`].
pub(crate) async fn read_done(
    transport: &dyn LinearTransport,
    key: &Secret,
    team_keys: &[String],
) -> (Result<BoardRead, LinearError>, Usage) {
    read_scope(transport, key, team_keys, Scope::Done).await
}

/// Read the backlog and triage issues of `team_keys`' teams, in plan order.
///
/// # Errors
///
/// Any page failure fails the whole read; see [`LinearError`].
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "this host serves no Plan backlog, its one reader")
)]
pub(crate) async fn read_backlog(
    transport: &dyn LinearTransport,
    key: &Secret,
    team_keys: &[String],
) -> (Result<BoardRead, LinearError>, Usage) {
    read_scope(transport, key, team_keys, Scope::Backlog).await
}

/// Join an open and a done read into a board's issues and projects: the open
/// issues, then the done ones; an issue in both reads is listed once, keeping
/// the copy with the later `updated_at` (the open one on a tie or when either
/// has no time), in its own read's place. The projects of both are listed once
/// each, in project order.
pub(crate) fn join_board(open: &BoardRead, done: &BoardRead) -> (Vec<PlanIssue>, Vec<PlanProject>) {
    let done_by_identifier: HashMap<&str, &PlanIssue> = done
        .issues
        .iter()
        .map(|issue| (issue.identifier.as_str(), issue))
        .collect();
    let mut open_wins: HashSet<&str> = HashSet::new();
    let mut issues = Vec::with_capacity(open.issues.len() + done.issues.len());
    for issue in &open.issues {
        match done_by_identifier.get(issue.identifier.as_str()) {
            Some(done_copy) if done_wins(issue, done_copy) => {}
            Some(_) => {
                open_wins.insert(issue.identifier.as_str());
                issues.push(issue.clone());
            }
            None => issues.push(issue.clone()),
        }
    }
    for issue in &done.issues {
        if !open_wins.contains(issue.identifier.as_str()) {
            issues.push(issue.clone());
        }
    }
    let mut merged: HashMap<String, (PlanProject, f64)> = HashMap::new();
    for read in [open, done] {
        for project in &read.projects {
            let sort_order = read.sort_orders.get(&project.id).copied().unwrap_or(0.0);
            merged
                .entry(project.id.clone())
                .and_modify(|(existing, _)| {
                    let mut team_keys: BTreeSet<String> =
                        existing.team_keys.iter().cloned().collect();
                    team_keys.extend(project.team_keys.iter().cloned());
                    existing.team_keys = team_keys.into_iter().collect();
                })
                .or_insert_with(|| (project.clone(), sort_order));
        }
    }
    let mut ordered: Vec<(PlanProject, f64)> = merged.into_values().collect();
    ordered.sort_by(|(left, left_order), (right, right_order)| {
        left_order
            .total_cmp(right_order)
            .then_with(|| left.name.cmp(&right.name))
            .then_with(|| left.id.cmp(&right.id))
    });
    (
        issues,
        ordered.into_iter().map(|(project, _)| project).collect(),
    )
}

/// Whether the done copy of an identifier replaces the open copy: only when
/// both carry a time and the done copy's is later.
fn done_wins(open: &PlanIssue, done: &PlanIssue) -> bool {
    match (open.updated_at, done.updated_at) {
        (Some(open_at), Some(done_at)) => done_at > open_at,
        _ => false,
    }
}

/// The delay before the next read when `reply`, on its own, limits it; see
/// [`next_delay`].
pub(crate) fn reply_delay(reply: &LinearReply, now_ms: u64) -> Option<Duration> {
    let usage = Usage {
        last_rate: reply.rate,
        rate_limited: !is_refused(reply) && is_rate_limited(reply),
        ..Usage::default()
    };
    next_delay(&usage, now_ms)
}

/// Whether Linear refused the key.
fn is_refused(reply: &LinearReply) -> bool {
    reply.status == 401 || reply.status == 403 || is_authentication_error(error_list(&reply.body))
}

/// Whether Linear refused the request for its rate limit.
fn is_rate_limited(reply: &LinearReply) -> bool {
    reply.status == 429 || is_rate_limited_error(error_list(&reply.body))
}

/// The delay before the next read when the last reply limited it: until the
/// spent limit's reset, at least [`POLL_INTERVAL`] and at most
/// [`MAX_RATE_LIMIT_WAIT`]; `None` when the last reply was not limited.
pub(crate) fn next_delay(usage: &Usage, now_ms: u64) -> Option<Duration> {
    let rate = usage.last_rate;
    let requests_spent = rate.requests_remaining == Some(0);
    let complexity_spent = rate.complexity_remaining == Some(0);
    if !(requests_spent || complexity_spent || usage.rate_limited) {
        return None;
    }
    let mut reset_ms: Option<u64> = None;
    if requests_spent || (usage.rate_limited && !complexity_spent) {
        reset_ms = reset_ms.max(rate.requests_reset_ms);
    }
    if complexity_spent {
        reset_ms = reset_ms.max(rate.complexity_reset_ms);
    }
    let Some(reset_ms) = reset_ms else {
        return Some(POLL_INTERVAL);
    };
    Some(
        Duration::from_millis(reset_ms.saturating_sub(now_ms))
            .clamp(POLL_INTERVAL, MAX_RATE_LIMIT_WAIT),
    )
}

async fn read_scope(
    transport: &dyn LinearTransport,
    key: &Secret,
    team_keys: &[String],
    scope: Scope,
) -> (Result<BoardRead, LinearError>, Usage) {
    let mut usage = Usage::default();
    if team_keys.is_empty() {
        return (Ok(BoardRead::empty()), usage);
    }
    let result = fetch_nodes(transport, key, team_keys, scope, &mut usage)
        .await
        .map(|nodes| build_read(nodes, scope));
    (result, usage)
}

async fn fetch_nodes(
    transport: &dyn LinearTransport,
    key: &Secret,
    team_keys: &[String],
    scope: Scope,
    usage: &mut Usage,
) -> Result<Vec<RawIssue>, LinearError> {
    let mut nodes = Vec::new();
    let mut after: Option<String> = None;
    loop {
        if usage.requests >= MAX_PAGES {
            return Err(LinearError::Shape(format!(
                "the issues fill more than {MAX_PAGES} pages of {PAGE_SIZE}; the board stops there"
            )));
        }
        let body = request_body(team_keys, scope, after.as_deref());
        let reply = transport.post(key, body).await?;
        usage.requests += 1;
        usage.complexity += reply.rate.complexity.unwrap_or(0);
        usage.last_rate = reply.rate;
        let page = read_page(reply, usage)?;
        nodes.extend(page.nodes);
        if !page.page_info.has_next_page {
            return Ok(nodes);
        }
        let Some(cursor) = page.page_info.end_cursor else {
            return Err(LinearError::Shape(
                "Linear said another page of issues follows but gave no cursor to it".to_owned(),
            ));
        };
        after = Some(cursor);
    }
}

fn request_body(team_keys: &[String], scope: Scope, after: Option<&str>) -> Value {
    let filter = match scope {
        Scope::Open => json!({
            "team": { "key": { "in": team_keys } },
            "state": { "type": { "in": ["unstarted", "started"] } }
        }),
        Scope::Done => json!({
            "team": { "key": { "in": team_keys } },
            "state": { "type": { "eq": "completed" } },
            "completedAt": { "gt": RECENTLY_COMPLETED }
        }),
        Scope::Backlog => json!({
            "team": { "key": { "in": team_keys } },
            "state": { "type": { "in": ["backlog", "triage"] } }
        }),
    };
    json!({
        "query": PLAN_BOARD_QUERY,
        "variables": { "filter": filter, "first": PAGE_SIZE, "after": after }
    })
}

fn read_page(reply: LinearReply, usage: &mut Usage) -> Result<IssuePage, LinearError> {
    if is_refused(&reply) {
        return Err(LinearError::Rejected);
    }
    if is_rate_limited(&reply) {
        usage.rate_limited = true;
        return Err(LinearError::RateLimited);
    }
    let mut body = reply.body;
    let errors = error_list(&body);
    if !(200..=299).contains(&reply.status) {
        return Err(status_error(reply.status));
    }
    if !errors.is_empty() {
        return Err(graphql_error(errors));
    }
    parse_page(&mut body)
}

fn is_rate_limited_error(errors: &[Value]) -> bool {
    errors.iter().any(|error| {
        error.pointer("/extensions/code").and_then(Value::as_str) == Some(RATE_LIMITED_ERROR)
    })
}

fn parse_page(body: &mut Value) -> Result<IssuePage, LinearError> {
    let data = take_data(body);
    let data: PageData =
        serde_json::from_value(data).map_err(|err| LinearError::Shape(err.to_string()))?;
    Ok(data.issues)
}

#[derive(Deserialize)]
struct PageData {
    issues: IssuePage,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IssuePage {
    #[serde(default)]
    nodes: Vec<RawIssue>,
    page_info: PageInfo,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
    #[serde(default)]
    end_cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawIssue {
    id: String,
    identifier: String,
    url: String,
    title: String,
    team: TeamRef,
    #[serde(default)]
    sort_order: Option<f64>,
    #[serde(default)]
    sub_issue_sort_order: Option<f64>,
    #[serde(default)]
    priority: Option<f64>,
    #[serde(default)]
    priority_label: Option<String>,
    #[serde(default)]
    updated_at: Option<DateTime<Utc>>,
    #[serde(default)]
    completed_at: Option<DateTime<Utc>>,
    #[serde(default)]
    state: Option<RawState>,
    #[serde(default)]
    project: Option<RawProject>,
    #[serde(default)]
    parent: Option<RawParent>,
    #[serde(default)]
    assignee: Option<RawName>,
    #[serde(default)]
    labels: Option<RawNodes<RawName>>,
    #[serde(default)]
    releases: Option<RawNodes<RawName>>,
    #[serde(default)]
    inverse_relations: Option<RawNodes<RawRelation>>,
    #[serde(default)]
    comments: Option<RawNodes<RawComment>>,
}

#[derive(Deserialize)]
struct TeamRef {
    key: String,
}

#[derive(Deserialize)]
struct RawState {
    #[serde(default)]
    name: Option<String>,
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(default)]
    color: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawProject {
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    sort_order: Option<f64>,
}

#[derive(Deserialize)]
struct RawParent {
    id: String,
    identifier: String,
}

#[derive(Deserialize)]
struct RawName {
    #[serde(default)]
    name: Option<String>,
}

#[derive(Deserialize)]
struct RawRelation {
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(default)]
    issue: Option<RawRelatedIssue>,
}

#[derive(Deserialize)]
struct RawRelatedIssue {
    identifier: String,
    title: String,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    state: Option<RawState>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawComment {
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    created_at: Option<DateTime<Utc>>,
}

#[derive(Deserialize)]
struct RawNodes<T> {
    nodes: Option<Vec<T>>,
}

#[derive(Debug, Clone)]
struct ProjectInfo {
    id: String,
    name: String,
    url: String,
    sort_order: f64,
}

#[derive(Debug, Clone)]
struct ParentRef {
    id: String,
    identifier: String,
}

struct Node {
    id: String,
    identifier: String,
    number: u64,
    title: String,
    url: String,
    team_key: String,
    column: PlanColumn,
    state: LinearState,
    priority: u8,
    priority_label: String,
    project: Option<ProjectInfo>,
    parent: Option<ParentRef>,
    labels: Vec<String>,
    releases: Vec<String>,
    assignee: Option<String>,
    updated_at: Option<DateTime<Utc>>,
    completed_at: Option<DateTime<Utc>>,
    sort_order: f64,
    sub_issue_sort_order: f64,
    inverse_relations: Vec<RawRelation>,
    comments: Vec<RawComment>,
}

impl Node {
    fn into_plan_issue(self, parent: Option<String>) -> PlanIssue {
        let waits_on = if self.column == PlanColumn::Blocked {
            waits_of(&self.inverse_relations, &self.comments)
        } else {
            None
        };
        PlanIssue {
            identifier: self.identifier,
            title: self.title,
            url: self.url,
            team_key: self.team_key,
            column: self.column,
            state: Some(self.state),
            priority: self.priority,
            priority_label: self.priority_label,
            project_id: self.project.as_ref().map(|project| project.id.clone()),
            parent,
            labels: self.labels,
            releases: self.releases,
            assignee: self.assignee,
            updated_at: self.updated_at,
            completed_at: self.completed_at,
            waits_on,
            session_ids: Vec::new(),
        }
    }
}

fn build_read(raw_nodes: Vec<RawIssue>, scope: Scope) -> BoardRead {
    let mapped: Vec<Node> = raw_nodes.into_iter().filter_map(node_of).collect();
    let (projects, project_order, sort_orders) = projects_of(&mapped);
    let issues = match scope {
        Scope::Done => done_order(mapped),
        Scope::Open | Scope::Backlog => plan_order(mapped, &project_order),
    };
    BoardRead {
        issues,
        projects,
        sort_orders,
    }
}

fn node_of(raw: RawIssue) -> Option<Node> {
    let raw_state = raw.state.as_ref()?;
    let column = column_of(raw_state)?;
    let state = state_of(raw_state);
    let parent = raw.parent.map(|parent| ParentRef {
        id: parent.id,
        identifier: parent.identifier,
    });
    let project = raw.project.map(|project| ProjectInfo {
        id: project.id,
        name: project.name.unwrap_or_default(),
        url: project.url.unwrap_or_default(),
        sort_order: project.sort_order.unwrap_or(0.0),
    });
    Some(Node {
        number: identifier_number(&raw.identifier),
        id: raw.id,
        identifier: raw.identifier,
        title: raw.title,
        url: raw.url,
        team_key: raw.team.key,
        column,
        state,
        priority: priority_level(raw.priority.unwrap_or(0.0)),
        priority_label: raw.priority_label.unwrap_or_default(),
        project,
        parent,
        labels: names(raw.labels),
        releases: names(raw.releases),
        assignee: raw.assignee.and_then(|assignee| assignee.name),
        updated_at: raw.updated_at,
        completed_at: raw.completed_at,
        sort_order: raw.sort_order.unwrap_or(0.0),
        sub_issue_sort_order: raw.sub_issue_sort_order.unwrap_or(0.0),
        inverse_relations: list_of(raw.inverse_relations),
        comments: list_of(raw.comments),
    })
}

fn state_of(raw: &RawState) -> LinearState {
    LinearState {
        name: raw.name.clone().unwrap_or_default(),
        kind: state_kind(raw.kind.as_deref().unwrap_or_default()),
        color: raw.color.clone().unwrap_or_default(),
    }
}

fn column_of(state: &RawState) -> Option<PlanColumn> {
    let name = state.name.as_deref().unwrap_or_default();
    match state_kind(state.kind.as_deref().unwrap_or_default()) {
        LinearStateKind::Completed => Some(PlanColumn::Done),
        LinearStateKind::Backlog | LinearStateKind::Triage => Some(PlanColumn::Backlog),
        LinearStateKind::Started => {
            if name.eq_ignore_ascii_case("blocked") {
                Some(PlanColumn::Blocked)
            } else {
                Some(PlanColumn::Doing)
            }
        }
        LinearStateKind::Unstarted => Some(PlanColumn::Todo),
        LinearStateKind::Canceled | LinearStateKind::Unknown => None,
    }
}

fn identifier_number(identifier: &str) -> u64 {
    identifier
        .rsplit_once('-')
        .and_then(|(_, tail)| tail.parse().ok())
        .unwrap_or(0)
}

fn names(nodes: Option<RawNodes<RawName>>) -> Vec<String> {
    list_of(nodes)
        .into_iter()
        .filter_map(|node| node.name)
        .collect()
}

fn list_of<T>(nodes: Option<RawNodes<T>>) -> Vec<T> {
    nodes.and_then(|nodes| nodes.nodes).unwrap_or_default()
}

struct ProjectBuilder {
    id: String,
    name: String,
    url: String,
    sort_order: f64,
    team_keys: BTreeSet<String>,
}

fn projects_of(nodes: &[Node]) -> (Vec<PlanProject>, Vec<String>, HashMap<String, f64>) {
    let mut builders: HashMap<String, ProjectBuilder> = HashMap::new();
    for node in nodes {
        let Some(project) = node.project.as_ref() else {
            continue;
        };
        let builder = builders
            .entry(project.id.clone())
            .or_insert_with(|| ProjectBuilder {
                id: project.id.clone(),
                name: project.name.clone(),
                url: project.url.clone(),
                sort_order: project.sort_order,
                team_keys: BTreeSet::new(),
            });
        builder.team_keys.insert(node.team_key.clone());
    }
    let mut ordered: Vec<ProjectBuilder> = builders.into_values().collect();
    ordered.sort_by(|left, right| {
        left.sort_order
            .total_cmp(&right.sort_order)
            .then_with(|| left.name.cmp(&right.name))
            .then_with(|| left.id.cmp(&right.id))
    });
    let mut projects = Vec::with_capacity(ordered.len());
    let mut project_order = Vec::with_capacity(ordered.len());
    let mut sort_orders = HashMap::with_capacity(ordered.len());
    for builder in ordered {
        project_order.push(builder.id.clone());
        sort_orders.insert(builder.id.clone(), builder.sort_order);
        projects.push(PlanProject {
            id: builder.id,
            name: builder.name,
            url: builder.url,
            team_keys: builder.team_keys.into_iter().collect(),
        });
    }
    (projects, project_order, sort_orders)
}

fn project_groups(nodes: &[Node], project_order: &[String]) -> Vec<Vec<usize>> {
    let mut by_project: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut no_project = Vec::new();
    for (index, node) in nodes.iter().enumerate() {
        match node.project.as_ref() {
            Some(project) => by_project
                .entry(project.id.as_str())
                .or_default()
                .push(index),
            None => no_project.push(index),
        }
    }
    let mut groups: Vec<Vec<usize>> = project_order
        .iter()
        .map(|id| by_project.remove(id.as_str()).unwrap_or_default())
        .collect();
    groups.push(no_project);
    groups
}

fn root_parent(node: &Node, ids: &HashSet<String>) -> Option<String> {
    node.parent
        .as_ref()
        .filter(|parent| ids.contains(&parent.id))
        .map(|parent| parent.identifier.clone())
}

fn sort_top(indices: &mut [usize], nodes: &[Node]) {
    indices.sort_by(|&left, &right| {
        let (left, right) = (&nodes[left], &nodes[right]);
        left.sort_order
            .total_cmp(&right.sort_order)
            .then_with(|| left.number.cmp(&right.number))
    });
}

fn sub_issue_order(left: &Node, right: &Node) -> Ordering {
    left.sub_issue_sort_order
        .total_cmp(&right.sub_issue_sort_order)
        .then_with(|| left.number.cmp(&right.number))
}

struct Walker<'a> {
    nodes: &'a [Node],
    children: HashMap<String, Vec<usize>>,
    visited: HashSet<usize>,
    order: Vec<usize>,
    parents: HashMap<usize, Option<String>>,
}

impl<'a> Walker<'a> {
    fn new(nodes: &'a [Node], ids: &HashSet<String>) -> Self {
        let mut children: HashMap<String, Vec<usize>> = HashMap::new();
        for (index, node) in nodes.iter().enumerate() {
            if let Some(parent) = node
                .parent
                .as_ref()
                .filter(|parent| ids.contains(&parent.id))
            {
                children.entry(parent.id.clone()).or_default().push(index);
            }
        }
        for kids in children.values_mut() {
            kids.sort_by(|&left, &right| sub_issue_order(&nodes[left], &nodes[right]));
        }
        Self {
            nodes,
            children,
            visited: HashSet::new(),
            order: Vec::new(),
            parents: HashMap::new(),
        }
    }

    fn walk(&mut self, index: usize, parent: Option<String>) {
        if !self.visited.insert(index) {
            return;
        }
        self.order.push(index);
        self.parents.insert(index, parent);
        let Some(kids) = self.children.remove(&self.nodes[index].id) else {
            return;
        };
        for kid in kids {
            let parent = Some(self.nodes[index].identifier.clone());
            self.walk(kid, parent);
        }
    }
}

fn plan_order(nodes: Vec<Node>, project_order: &[String]) -> Vec<PlanIssue> {
    let ids: HashSet<String> = nodes.iter().map(|node| node.id.clone()).collect();
    let roots: HashSet<usize> = nodes
        .iter()
        .enumerate()
        .filter(|(_, node)| {
            node.parent
                .as_ref()
                .is_none_or(|parent| !ids.contains(&parent.id))
        })
        .map(|(index, _)| index)
        .collect();
    let groups = project_groups(&nodes, project_order);
    let (order, parents) = {
        let mut walker = Walker::new(&nodes, &ids);
        for group in &groups {
            let mut tops: Vec<usize> = group
                .iter()
                .copied()
                .filter(|index| roots.contains(index))
                .collect();
            sort_top(&mut tops, &nodes);
            for index in tops {
                let parent = root_parent(&nodes[index], &ids);
                walker.walk(index, parent);
            }
        }
        for group in &groups {
            let mut rest: Vec<usize> = group
                .iter()
                .copied()
                .filter(|index| !walker.visited.contains(index))
                .collect();
            sort_top(&mut rest, &nodes);
            for index in rest {
                walker.walk(index, None);
            }
        }
        (walker.order, walker.parents)
    };
    let mut slots: Vec<Option<Node>> = nodes.into_iter().map(Some).collect();
    let mut issues = Vec::with_capacity(order.len());
    for index in order {
        let Some(node) = slots[index].take() else {
            continue;
        };
        issues.push(node.into_plan_issue(parents.get(&index).cloned().flatten()));
    }
    issues
}

fn done_order(mut nodes: Vec<Node>) -> Vec<PlanIssue> {
    let ids: HashSet<String> = nodes.iter().map(|node| node.id.clone()).collect();
    nodes.sort_by(|left, right| {
        right
            .completed_at
            .cmp(&left.completed_at)
            .then_with(|| right.number.cmp(&left.number))
    });
    nodes
        .into_iter()
        .map(|node| {
            let parent = root_parent(&node, &ids);
            node.into_plan_issue(parent)
        })
        .collect()
}

fn waits_of(relations: &[RawRelation], comments: &[RawComment]) -> Option<PlanWait> {
    let blockers: Vec<PlanIssueRef> = relations
        .iter()
        .filter(|relation| relation.kind.as_deref() == Some("blocks"))
        .filter_map(|relation| relation.issue.as_ref())
        .filter_map(blocker_ref)
        .collect();
    let (note, noted_at) = note_of(comments);
    if blockers.is_empty() && note.is_none() {
        return None;
    }
    Some(PlanWait {
        blockers,
        note,
        noted_at,
    })
}

fn blocker_ref(issue: &RawRelatedIssue) -> Option<PlanIssueRef> {
    if issue.state.as_ref().is_some_and(is_closed_state) {
        return None;
    }
    Some(PlanIssueRef {
        identifier: issue.identifier.clone(),
        title: issue.title.clone(),
        url: issue.url.clone(),
        column: issue.state.as_ref().and_then(column_of),
    })
}

fn is_closed_state(state: &RawState) -> bool {
    let kind = state.kind.as_deref().unwrap_or_default();
    kind == "duplicate"
        || matches!(
            state_kind(kind),
            LinearStateKind::Completed | LinearStateKind::Canceled
        )
}

fn note_of(comments: &[RawComment]) -> (Option<String>, Option<DateTime<Utc>>) {
    let waiting = comments.iter().filter(|comment| {
        comment
            .body
            .as_deref()
            .is_some_and(|body| body.starts_with(WAITING_PREFIX))
    });
    let Some(comment) = waiting.max_by_key(|comment| comment.created_at) else {
        return (None, None);
    };
    let body = comment.body.as_deref().unwrap_or_default();
    let text = body.strip_prefix(WAITING_PREFIX).unwrap_or_default().trim();
    if text.is_empty() {
        return (None, None);
    }
    (Some(text.to_owned()), comment.created_at)
}

#[cfg(test)]
mod tests;
