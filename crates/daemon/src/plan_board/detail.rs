//! One issue's detail for the Plan tab's docked pane: the detail query and its
//! mapping into the board's wire types.

use chrono::{DateTime, Utc};
use protocol::{PlanColumn, PlanComment, PlanIssue, PlanIssueDetail, PlanIssueRef};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    RawComment, RawName, RawNodes, RawParent, RawProject, RawRelation, RawState, TeamRef, Usage,
    column_of, identifier_number, is_rate_limited, is_refused, list_of, names, state_of, waits_of,
};
use crate::linear::{
    Failure, LinearError, LinearReply, LinearTransport, error_list, graphql_error, priority_level,
    status_error, take_data,
};
use crate::user_env::Secret;

/// The prefix Linear's error gives an issue it does not know.
const NOT_FOUND_PREFIX: &str = "Entity not found";
/// The GraphQL error code Linear answers a missing issue with.
const INPUT_ERROR: &str = "INPUT_ERROR";
/// The detail query: one issue with its project, parent, labels, releases,
/// blockers, comments and children.
const PLAN_DETAIL_QUERY: &str = r"query PlanIssue($id: String!) {
  issue(id: $id) {
    id identifier url title sortOrder subIssueSortOrder priority priorityLabel
    updatedAt completedAt description
    team { key }
    state { name type color }
    project { id name url sortOrder }
    parent { id identifier state { type } }
    assignee { name }
    labels(first: 10) { nodes { name } }
    releases(first: 5) { nodes { name } }
    inverseRelations(first: 10) {
      nodes { type issue { identifier title url state { name type } } }
    }
    comments(first: 50, orderBy: createdAt) {
      nodes { body createdAt user { name } botActor { name } }
    }
    children(first: 50) {
      nodes { identifier title url state { name type } subIssueSortOrder }
    }
  }
}";

/// What went wrong reading one issue's detail.
#[derive(Debug, thiserror::Error)]
pub(crate) enum DetailError {
    /// Linear has no issue with the identifier asked for.
    #[error("Linear has no issue")]
    NotFound,
    /// Any other failure; see [`LinearError`].
    #[error(transparent)]
    Linear(#[from] LinearError),
}

impl DetailError {
    /// The failure to settle a loan with, or none when Linear said the issue
    /// does not exist.
    pub(crate) fn failure(&self) -> Option<Failure> {
        match self {
            Self::NotFound => None,
            Self::Linear(err) => Some(Failure::of(err)),
        }
    }
}

/// The detail reply's data.
#[derive(Deserialize)]
struct DetailData {
    #[serde(default)]
    issue: Option<RawDetailIssue>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawDetailIssue {
    identifier: String,
    url: String,
    title: String,
    team: TeamRef,
    #[serde(default)]
    priority: Option<f64>,
    #[serde(default)]
    priority_label: Option<String>,
    #[serde(default)]
    updated_at: Option<DateTime<Utc>>,
    #[serde(default)]
    completed_at: Option<DateTime<Utc>>,
    #[serde(default)]
    description: Option<String>,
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
    comments: Option<RawNodes<RawDetailComment>>,
    #[serde(default)]
    children: Option<RawNodes<RawChild>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawDetailComment {
    #[serde(default)]
    body: Option<String>,
    created_at: DateTime<Utc>,
    #[serde(default)]
    user: Option<RawName>,
    #[serde(default)]
    bot_actor: Option<RawName>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawChild {
    identifier: String,
    title: String,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    state: Option<RawState>,
    #[serde(default)]
    sub_issue_sort_order: Option<f64>,
}

/// Read one issue's detail by identifier.
///
/// # Errors
///
/// [`DetailError::NotFound`] when Linear does not know the identifier; any
/// other failure through [`DetailError::Linear`].
pub(crate) async fn read_issue_detail(
    transport: &dyn LinearTransport,
    key: &Secret,
    identifier: &str,
    now: DateTime<Utc>,
) -> (Result<PlanIssueDetail, DetailError>, Usage) {
    let body = json!({
        "query": PLAN_DETAIL_QUERY,
        "variables": { "id": identifier }
    });
    let mut usage = Usage::default();
    let reply = match transport.post(key, body).await {
        Ok(reply) => reply,
        Err(err) => return (Err(DetailError::Linear(err)), usage),
    };
    usage.requests = 1;
    usage.complexity = reply.rate.complexity.unwrap_or(0);
    usage.last_rate = reply.rate;
    let result = parse_reply(reply, now);
    usage.rate_limited = matches!(
        result.as_ref().err(),
        Some(DetailError::Linear(LinearError::RateLimited))
    );
    (result, usage)
}

fn parse_reply(reply: LinearReply, now: DateTime<Utc>) -> Result<PlanIssueDetail, DetailError> {
    if is_refused(&reply) {
        return Err(DetailError::Linear(LinearError::Rejected));
    }
    if is_rate_limited(&reply) {
        return Err(DetailError::Linear(LinearError::RateLimited));
    }
    let mut body = reply.body;
    let errors = error_list(&body);
    if !(200..=299).contains(&reply.status) {
        return Err(DetailError::Linear(status_error(reply.status)));
    }
    if !errors.is_empty() {
        return if is_not_found(errors) {
            Err(DetailError::NotFound)
        } else {
            Err(DetailError::Linear(graphql_error(errors)))
        };
    }
    let data = take_data(&mut body);
    let data: DetailData = serde_json::from_value(data)
        .map_err(|err| DetailError::Linear(LinearError::Shape(err.to_string())))?;
    let raw = data.issue.ok_or_else(|| {
        DetailError::Linear(LinearError::Shape(
            "Linear answered without the issue".to_owned(),
        ))
    })?;
    Ok(into_detail(raw, now))
}

fn is_not_found(errors: &[Value]) -> bool {
    errors.iter().any(|error| {
        error.pointer("/extensions/code").and_then(Value::as_str) == Some(INPUT_ERROR)
            && error
                .get("message")
                .and_then(Value::as_str)
                .is_some_and(|message| message.starts_with(NOT_FOUND_PREFIX))
    })
}

fn into_detail(raw: RawDetailIssue, now: DateTime<Utc>) -> PlanIssueDetail {
    let RawDetailIssue {
        identifier,
        url,
        title,
        team,
        priority,
        priority_label,
        updated_at,
        completed_at,
        description,
        state,
        project,
        parent,
        assignee,
        labels,
        releases,
        inverse_relations,
        comments,
        children,
    } = raw;
    let column = state
        .as_ref()
        .and_then(column_of)
        .unwrap_or(PlanColumn::Unknown);
    let state = state.as_ref().map(state_of);
    let relations = list_of(inverse_relations);
    let mut raw_comments: Vec<RawDetailComment> = list_of(comments);
    raw_comments.reverse();
    let wait_comments: Vec<RawComment> = raw_comments
        .iter()
        .map(|comment| RawComment {
            body: comment.body.clone(),
            created_at: Some(comment.created_at),
        })
        .collect();
    let comments: Vec<PlanComment> = raw_comments.into_iter().map(comment_of).collect();
    let waits_on = if column == PlanColumn::Blocked {
        waits_of(&relations, &wait_comments)
    } else {
        None
    };
    let mut raw_children: Vec<RawChild> = list_of(children);
    raw_children.sort_by(child_order);
    let children = raw_children.into_iter().map(child_ref).collect();
    let project_name = project.as_ref().and_then(|project| project.name.clone());
    let issue = PlanIssue {
        identifier,
        title,
        url,
        team_key: team.key,
        column,
        state,
        priority: priority_level(priority.unwrap_or(0.0)),
        priority_label: priority_label.unwrap_or_default(),
        project_id: project.map(|project| project.id),
        parent: parent.map(|parent| parent.identifier),
        labels: names(labels),
        releases: names(releases),
        assignee: assignee.and_then(|assignee| assignee.name),
        updated_at,
        completed_at,
        waits_on,
        session_ids: Vec::new(),
    };
    PlanIssueDetail {
        issue,
        description: description.unwrap_or_default(),
        comments,
        children,
        fetched_at: now,
        project_name,
    }
}

fn comment_of(comment: RawDetailComment) -> PlanComment {
    let author = comment
        .user
        .and_then(|user| user.name)
        .or_else(|| comment.bot_actor.and_then(|actor| actor.name));
    PlanComment {
        author,
        body: comment.body.unwrap_or_default(),
        created_at: comment.created_at,
    }
}

fn child_order(left: &RawChild, right: &RawChild) -> std::cmp::Ordering {
    left.sub_issue_sort_order
        .unwrap_or(0.0)
        .total_cmp(&right.sub_issue_sort_order.unwrap_or(0.0))
        .then_with(|| {
            identifier_number(&left.identifier).cmp(&identifier_number(&right.identifier))
        })
}

fn child_ref(child: RawChild) -> PlanIssueRef {
    let column = child.state.as_ref().and_then(column_of);
    PlanIssueRef {
        identifier: child.identifier,
        title: child.title,
        url: child.url,
        column,
    }
}

#[cfg(test)]
mod tests;
