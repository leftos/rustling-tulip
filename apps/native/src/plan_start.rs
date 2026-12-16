//! Starting a session on a Plan issue: which buttons the issue's detail
//! offers, the branch and prompt its form opens with, the repo it starts in,
//! and the spawn the form sends with the line naming its agent. The form
//! itself is [`crate::plan_view::start`]'s.

use std::collections::BTreeMap;

use protocol::{
    AgentDescriptor, AgentId, AgentSelection, OptionValues, PlanColumn, PlanIssue, RepoEntry,
    SessionMode, SpawnRequest, SpawnTarget, WorktreeReusePolicy,
};

use crate::agent_options::{AgentOptions, descriptor_for};

/// The longest branch the form opens with, in characters.
const BRANCH_MAX: usize = 50;

const NOT_CONNECTED: &str = "This PC is not connected.";
const NO_REPO: &str = "No git repo on this PC reads this issue's team.";
const NO_BRANCH: &str = "Name a branch.";
const NO_AGENT: &str = "This PC lists no agent.";

/// The buttons an issue's detail offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Offer {
    /// Start, which opens the form on the issue.
    pub(crate) start: bool,
    /// Answer in a session, which opens it on the issue's waiting note.
    pub(crate) answer: bool,
}

/// What to offer for an issue in `column`, given whether a live session works
/// on it, whether it has a waiting note and whether a git repo reads its team.
pub(crate) fn offer(column: &PlanColumn, live_session: bool, note: bool, repos: bool) -> Offer {
    let blocked = *column == PlanColumn::Blocked;
    let start = match column {
        PlanColumn::Todo | PlanColumn::Backlog | PlanColumn::Blocked => true,
        PlanColumn::Doing => !live_session,
        PlanColumn::Done | PlanColumn::Unknown => false,
    };
    Offer {
        start: repos && start,
        answer: repos && blocked && note,
    }
}

/// What a form opens with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StartDraft {
    /// The team key the issue belongs to.
    pub(crate) team: String,
    pub(crate) branch: String,
    pub(crate) prompt: String,
}

impl StartDraft {
    /// The form that starts on `issue`.
    pub(crate) fn start(issue: &PlanIssue) -> Self {
        Self::with_prompt(issue, format!("Work on {}", head(issue)))
    }

    /// The form that answers `note`, which `issue` waits on.
    pub(crate) fn answer(issue: &PlanIssue, note: &str) -> Self {
        Self::with_prompt(issue, answer_prompt(issue, note))
    }

    fn with_prompt(issue: &PlanIssue, prompt: String) -> Self {
        Self {
            team: issue.team_key.clone(),
            branch: start_branch(&issue.identifier, &issue.title),
            prompt,
        }
    }
}

/// The waiting note of `issue`, trimmed, when it says something.
pub(crate) fn waiting_note(issue: &PlanIssue) -> Option<&str> {
    let note = issue.waits_on.as_ref()?.note.as_deref()?.trim();
    (!note.is_empty()).then_some(note)
}

/// `issue`'s identifier and title, then its address when it has one.
fn head(issue: &PlanIssue) -> String {
    let named = format!("{}: {}", issue.identifier, issue.title);
    if issue.url.trim().is_empty() {
        named
    } else {
        format!("{named}\n{}", issue.url)
    }
}

/// `issue`, its `note` quoted, and room for the answer.
fn answer_prompt(issue: &PlanIssue, note: &str) -> String {
    let quoted: Vec<String> = note
        .trim()
        .lines()
        .map(|line| {
            if line.trim().is_empty() {
                ">".to_owned()
            } else {
                format!("> {line}")
            }
        })
        .collect();
    format!(
        "{}\n\nThis issue waits on an answer:\n\n{}\n\nAnswer: ",
        head(issue),
        quoted.join("\n")
    )
}

/// The branch for issue `identifier`: the identifier leads its last segment,
/// which is how the daemon joins a session to its issue, then as many whole
/// words of `title` as fit.
fn start_branch(identifier: &str, title: &str) -> String {
    let mut branch = format!("feat/{}", identifier.to_lowercase());
    for word in branch_words(title).split_whitespace() {
        if branch.chars().count() + 1 + word.len() > BRANCH_MAX {
            break;
        }
        branch.push('-');
        branch.push_str(word);
    }
    branch
}

/// `title`'s words in lower-case ASCII, parted by spaces: apostrophes and
/// other scripts' letters are dropped, any other character parts two words.
fn branch_words(title: &str) -> String {
    title
        .to_lowercase()
        .chars()
        .filter_map(|c| match c {
            '\'' | '’' => None,
            c if c.is_ascii_alphanumeric() => Some(c),
            c if c.is_alphanumeric() => None,
            _ => Some(' '),
        })
        .collect()
}

/// The repo a form starts in: the one `picked` in it, else the one `named`
/// for the team, else the first, each only while `candidates` holds it.
pub(crate) fn chosen_repo<'a>(
    candidates: &[&'a RepoEntry],
    picked: Option<&str>,
    named: Option<&str>,
) -> Option<&'a RepoEntry> {
    let by_id = |id: &str| candidates.iter().copied().find(|repo| repo.id == id);
    picked
        .and_then(by_id)
        .or_else(|| named.and_then(by_id))
        .or_else(|| candidates.first().copied())
}

/// What a form's spawn is made of.
#[derive(Debug, Clone, Copy)]
pub(crate) struct StartInputs<'a> {
    /// Whether This PC is connected and serves the board.
    pub(crate) connected: bool,
    pub(crate) repo: Option<&'a RepoEntry>,
    /// The agents This PC lists.
    pub(crate) agents: &'a [AgentDescriptor],
    /// Each agent's Settings values.
    pub(crate) settings: Option<&'a BTreeMap<AgentId, OptionValues>>,
    pub(crate) branch: &'a str,
    pub(crate) prompt: &'a str,
}

impl StartInputs<'_> {
    /// The spawn to send: a new worktree on the typed branch, run as the
    /// repo's last interactive agent spawn was, else as its last agent with
    /// the Settings values. An `Err` says why nothing can be sent.
    pub(crate) fn request(&self) -> Result<SpawnRequest, &'static str> {
        if !self.connected {
            return Err(NOT_CONNECTED);
        }
        let repo = self.repo.ok_or(NO_REPO)?;
        let branch = self.branch.trim();
        if branch.is_empty() {
            return Err(NO_BRANCH);
        }
        let target = SpawnTarget::Single {
            repo_id: repo.id.clone(),
            branch_name: branch.to_owned(),
            base_branch: None,
            use_worktree: true,
            checkout_strategy: None,
            worktree_reuse: WorktreeReusePolicy::RefuseLeftover,
            existing_worktree: None,
        };
        let prompt = self.prompt.trim();
        let mut request = match self.last_spawn(repo) {
            Some(last) => last,
            None => self.first_spawn(repo, &target).ok_or(NO_AGENT)?,
        };
        request.target = target;
        request.initial_prompt = (!prompt.is_empty()).then(|| prompt.to_owned());
        Ok(request)
    }

    /// `repo`'s last spawn again, when it ran a listed agent interactively.
    fn last_spawn(&self, repo: &RepoEntry) -> Option<SpawnRequest> {
        let config = repo.last_spawn_config.as_ref()?;
        let selection = config.agent.as_ref()?;
        let descriptor = descriptor_for(self.agents, &selection.agent)?;
        if config.mode != SessionMode::Interactive {
            return None;
        }
        let mut request = config.to_clone_request();
        // The daemon folds the flag into the options, so the agent line must
        // read them folded too.
        request.fold_trusted(Some(descriptor));
        Some(request)
    }

    /// A spawn of `repo`'s last agent, else the first listed, on its Settings
    /// values.
    fn first_spawn(&self, repo: &RepoEntry, target: &SpawnTarget) -> Option<SpawnRequest> {
        let last = repo.last_agent.as_ref();
        let descriptor = last
            .and_then(|agent| descriptor_for(self.agents, agent))
            .or_else(|| self.agents.first())?;
        let settings = self.settings.and_then(|all| all.get(&descriptor.id));
        let options = AgentOptions::new(descriptor.clone(), settings).wire_values();
        Some(SpawnRequest {
            label: None,
            target: target.clone(),
            mode: SessionMode::Interactive,
            initial_prompt: None,
            dangerously_skip_permissions: descriptor.bypasses(&options),
            agent: Some(AgentSelection {
                agent: descriptor.id.clone(),
                options,
            }),
            extra_env: Vec::new(),
            extra_args: Vec::new(),
            secret_env_keys: Vec::new(),
            prompt_injector: None,
            request_id: None,
            resume_conversation: None,
        })
    }
}

/// The agent a spawn runs and how, in words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AgentLine {
    pub(crate) text: String,
    /// Whether it runs with its permission prompts bypassed.
    pub(crate) bypass: bool,
}

/// The line for `request`: its agent's name, each option set away from its
/// default, and how many env rows and arguments it carries.
pub(crate) fn agent_line(request: &SpawnRequest, agents: &[AgentDescriptor]) -> Option<AgentLine> {
    let selection = request.agent.as_ref()?;
    let descriptor = descriptor_for(agents, &selection.agent)?;
    let options = AgentOptions::new(descriptor.clone(), Some(&selection.options));
    let mut parts = vec![descriptor.label.clone()];
    parts.extend(options.summary_fields());
    if !request.extra_env.is_empty() {
        parts.push(format!("{} env", request.extra_env.len()));
    }
    match request.extra_args.len() {
        0 => {}
        1 => parts.push("1 arg".to_owned()),
        n => parts.push(format!("{n} args")),
    }
    Some(AgentLine {
        text: parts.join(" · "),
        bypass: descriptor.bypasses(&selection.options),
    })
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
mod tests {
    use protocol::OptionValue;
    use serde_json::{Value, json};

    use super::*;

    fn issue(url: &str) -> PlanIssue {
        serde_json::from_value(json!({
            "identifier": "RT-1", "title": "Fix it", "url": url,
            "team_key": "RT", "column": "todo",
        }))
        .expect("a plan issue")
    }

    #[test]
    fn the_offer_follows_the_column_the_session_and_the_note() {
        use PlanColumn::{Backlog, Blocked, Doing, Done, Todo, Unknown};
        let both = [false, true];
        for live in both {
            for note in both {
                for (column, start, answer) in [
                    (Todo, true, false),
                    (Backlog, true, false),
                    (Blocked, true, note),
                    (Doing, !live, false),
                    (Done, false, false),
                    (Unknown, false, false),
                ] {
                    let case = format!("{column:?}, live {live}, note {note}");
                    let wanted = Offer { start, answer };
                    assert_eq!(offer(&column, live, note, true), wanted, "{case}");
                    let none = Offer {
                        start: false,
                        answer: false,
                    };
                    assert_eq!(offer(&column, live, note, false), none, "{case}, no repo");
                }
            }
        }
    }

    #[test]
    fn a_branch_holds_the_identifier_and_the_whole_words_that_fit() {
        let long = format!("{} x", "a".repeat(60));
        let docked = "Dock the Plan issue detail with Start and Go to session (PT.8)";
        for (identifier, title, wanted) in [
            (
                "RT-2415",
                docked,
                "feat/rt-2415-dock-the-plan-issue-detail-with-start",
            ),
            ("RT-1", "", "feat/rt-1"),
            ("RT-1", "→ … —", "feat/rt-1"),
            (
                "RT-7",
                "Don't lose the café's menu",
                "feat/rt-7-dont-lose-the-cafs-menu",
            ),
            ("RT-8", "a—b  c/d", "feat/rt-8-a-b-c-d"),
            ("RT-9", long.as_str(), "feat/rt-9"),
            ("RT-3", "3 slips", "feat/rt-3-3-slips"),
        ] {
            assert_eq!(start_branch(identifier, title), wanted, "{title}");
        }
        assert_eq!(start_branch("RT-2415", docked).len(), BRANCH_MAX);
    }

    #[test]
    fn the_start_prompt_names_the_issue_and_its_address() {
        let draft = StartDraft::start(&issue("https://l/RT-1"));
        assert_eq!(draft.prompt, "Work on RT-1: Fix it\nhttps://l/RT-1");
        assert_eq!(draft.branch, "feat/rt-1-fix-it");
        assert_eq!(draft.team, "RT");
        let draft = StartDraft::start(&issue(" "));
        assert_eq!(draft.prompt, "Work on RT-1: Fix it");
    }

    #[test]
    fn the_answer_prompt_quotes_every_line_of_the_note() {
        let draft = StartDraft::answer(&issue("https://l/RT-1"), "\n Which one?\n\nA or B \n");
        assert_eq!(
            draft.prompt,
            "RT-1: Fix it\nhttps://l/RT-1\n\nThis issue waits on an answer:\n\n\
             > Which one?\n>\n> A or B\n\nAnswer: "
        );
        let draft = StartDraft::answer(&issue(""), "Why?");
        assert_eq!(
            draft.prompt,
            "RT-1: Fix it\n\nThis issue waits on an answer:\n\n> Why?\n\nAnswer: "
        );
    }

    #[test]
    fn a_blank_note_is_none() {
        let mut issue = issue("");
        assert_eq!(waiting_note(&issue), None);
        for (note, wanted) in [(" \n\t", None), (" Why? ", Some("Why?"))] {
            let wait = json!({ "note": note });
            issue.waits_on = Some(serde_json::from_value(wait).expect("a wait"));
            assert_eq!(waiting_note(&issue), wanted);
        }
    }

    fn repo(id: &str) -> RepoEntry {
        let repo = json!({ "id": id, "name": id, "path": format!("C:/{id}") });
        serde_json::from_value(repo).expect("a repo")
    }

    #[test]
    fn the_pick_wins_while_it_is_a_candidate_then_the_named_repo() {
        let (a, b, c) = (repo("a"), repo("b"), repo("c"));
        let all = [&a, &b, &c];
        let id = |picked, named| chosen_repo(&all, picked, named).map(|repo| repo.id.as_str());
        assert_eq!(id(Some("c"), Some("b")), Some("c"));
        assert_eq!(id(Some("gone"), Some("b")), Some("b"));
        assert_eq!(id(None, Some("gone")), Some("a"));
        assert_eq!(id(None, None), Some("a"));
        assert_eq!(chosen_repo(&[], Some("a"), Some("a")), None);
    }

    fn agents() -> Vec<AgentDescriptor> {
        let mut agents = agent_registry::descriptors();
        agents.push(agent_api::test_agent::DESCRIPTOR.clone());
        agents
    }

    fn bypassing() -> OptionValues {
        let value = OptionValue::Text("bypass_permissions".to_owned());
        [("permission_mode".to_owned(), value)].into()
    }

    /// A stored spawn of `agent` in `mode` with a bypass choice, two env rows and
    /// an argument, and `target`'s fields over a worktree on `old`.
    fn stored(agent: &str, mode: &str, target: &Value) -> RepoEntry {
        let mut config = json!({
            "target": { "kind": "single", "repo_id": "r1", "branch_name": "old",
                "base_branch": "dev", "use_worktree": true },
            "mode": mode,
            "dangerously_skip_permissions": true,
            "agent": { "agent": agent, "options": bypassing() },
            "extra_env": [["A", "1"], ["B", "2"]],
            "extra_args": ["--x"],
        });
        for (name, value) in target.as_object().expect("fields") {
            config["target"][name.as_str()] = value.clone();
        }
        RepoEntry {
            last_spawn_config: Some(serde_json::from_value(config).expect("a config")),
            ..repo("r1")
        }
    }

    fn inputs<'a>(repo: &'a RepoEntry, agents: &'a [AgentDescriptor]) -> StartInputs<'a> {
        StartInputs {
            connected: true,
            repo: Some(repo),
            agents,
            settings: None,
            branch: " feat/rt-1 ",
            prompt: "\nGo\n",
        }
    }

    fn new_worktree() -> SpawnTarget {
        SpawnTarget::Single {
            repo_id: "r1".to_owned(),
            branch_name: "feat/rt-1".to_owned(),
            base_branch: None,
            use_worktree: true,
            checkout_strategy: None,
            worktree_reuse: WorktreeReusePolicy::RefuseLeftover,
            existing_worktree: None,
        }
    }

    #[test]
    fn a_stored_interactive_spawn_runs_again_in_a_new_worktree() {
        let agents = agents();
        for target in [
            json!({}),
            json!({ "use_worktree": false, "checkout_strategy": "stash" }),
            json!({ "worktree_reuse": "recreate_from_base" }),
            json!({ "existing_worktree": "C:/wt/old" }),
        ] {
            let repo = stored("claude", "interactive", &target);
            let request = inputs(&repo, &agents).request().expect("a request");
            assert_eq!(request.target, new_worktree(), "{target}");
            assert_eq!(request.mode, SessionMode::Interactive);
            assert_eq!(request.initial_prompt.as_deref(), Some("Go"));
            assert!(request.dangerously_skip_permissions, "kept");
            let selection = request.agent.as_ref().expect("an agent");
            assert_eq!(selection.agent.0, "claude");
            assert_eq!(selection.options, bypassing());
            assert_eq!(request.extra_env.len(), 2);
            assert_eq!(request.extra_args, ["--x"]);
            assert_eq!(request.label, None);
            assert_eq!(request.request_id, None);
        }
    }

    #[test]
    fn any_other_stored_spawn_gives_the_agents_settings() {
        let agents = agents();
        let mut plain = stored("claude", "plain_shell", &json!({}));
        if let Some(config) = &mut plain.last_spawn_config {
            config.agent = None;
        }
        for repo in [
            repo("r1"),
            plain,
            stored("claude", "headless", &json!({})),
            stored("gone", "interactive", &json!({})),
        ] {
            let request = inputs(&repo, &agents).request().expect("a request");
            assert_eq!(request.target, new_worktree());
            assert_eq!(request.mode, SessionMode::Interactive);
            assert!(!request.dangerously_skip_permissions);
            let selection = request.agent.expect("an agent");
            assert_eq!(selection.agent, agents[0].id, "the first listed");
            assert_eq!(selection.options, OptionValues::new());
            assert!(request.extra_env.is_empty() && request.extra_args.is_empty());
        }
    }

    #[test]
    fn with_no_config_the_last_agent_runs_while_it_is_listed() {
        let agents = agents();
        let test_agent = agents.last().expect("the test agent").id.clone();
        for (last, wanted) in [
            (test_agent.clone(), &test_agent),
            (AgentId("gone".to_owned()), &agents[0].id),
        ] {
            let repo = RepoEntry {
                last_agent: Some(last),
                ..repo("r1")
            };
            let request = inputs(&repo, &agents).request().expect("a request");
            assert_eq!(&request.agent.expect("an agent").agent, wanted);
        }
    }

    #[test]
    fn with_no_config_the_settings_bypass_sets_the_flag() {
        let agents = agents();
        let repo = RepoEntry {
            last_agent: Some(AgentId("claude".to_owned())),
            ..repo("r1")
        };
        let settings = BTreeMap::from([(AgentId("claude".to_owned()), bypassing())]);
        let inputs = StartInputs {
            settings: Some(&settings),
            ..inputs(&repo, &agents)
        };
        let request = inputs.request().expect("a request");
        assert!(request.dangerously_skip_permissions);
        assert_eq!(request.agent.expect("an agent").options, bypassing());
    }

    #[test]
    fn the_first_thing_in_the_way_is_the_one_named() {
        let (repo, agents) = (repo("r1"), agents());
        let mut inputs = StartInputs {
            connected: false,
            repo: None,
            agents: &[],
            branch: " ",
            ..inputs(&repo, &agents)
        };
        assert_eq!(inputs.request(), Err("This PC is not connected."));
        inputs.connected = true;
        let no_repo = "No git repo on this PC reads this issue's team.";
        assert_eq!(inputs.request(), Err(no_repo));
        inputs.repo = Some(&repo);
        assert_eq!(inputs.request(), Err("Name a branch."));
        inputs.branch = "b";
        assert_eq!(inputs.request(), Err("This PC lists no agent."));
        inputs.agents = &agents;
        inputs.prompt = " \n";
        let request = inputs.request().expect("a request");
        assert_eq!(request.initial_prompt, None, "a blank prompt is none");
    }

    #[test]
    fn the_agent_line_names_the_options_the_env_and_the_args() {
        let agents = agents();
        let label = |id: &str| {
            let agent = agents.iter().find(|agent| agent.id.0 == id);
            agent.expect("a listed agent").label.clone()
        };
        let line = |repo: &RepoEntry| {
            let request = inputs(repo, &agents).request().expect("a request");
            agent_line(&request, &agents).expect("a line")
        };
        let mut repo = stored("claude", "interactive", &json!({}));
        let first = line(&repo);
        assert!(first.bypass);
        let parts: Vec<&str> = first.text.split(" · ").collect();
        assert_eq!(parts.len(), 4, "{parts:?}");
        assert_eq!(parts[0], label("claude"));
        assert_eq!(parts[2..], ["2 env", "1 arg"]);

        if let Some(config) = &mut repo.last_spawn_config {
            config.extra_env.clear();
            config.extra_args.push("--y".to_owned());
            config.agent.as_mut().expect("an agent").options.clear();
            config.dangerously_skip_permissions = false;
        }
        let wanted = AgentLine {
            text: format!("{} · 2 args", label("claude")),
            bypass: false,
        };
        assert_eq!(line(&repo), wanted);
    }

    #[test]
    fn a_stored_flag_and_bypass_option_agree_in_the_request_and_the_line() {
        let agents = agents();
        for (flag, option, wanted) in [
            (true, false, true),
            (false, true, true),
            (true, true, true),
            (false, false, false),
        ] {
            let case = format!("flag {flag}, option {option}");
            let mut repo = stored("claude", "interactive", &json!({}));
            let config = repo.last_spawn_config.as_mut().expect("a config");
            config.dangerously_skip_permissions = flag;
            if !option {
                config.agent.as_mut().expect("an agent").options.clear();
            }
            let request = inputs(&repo, &agents).request().expect("a request");
            assert_eq!(request.dangerously_skip_permissions, wanted, "{case}");
            let line = agent_line(&request, &agents).expect("a line");
            assert_eq!(line.bypass, wanted, "{case}");
            let named = line.text.contains("Bypass permissions");
            assert_eq!(named, wanted, "{case}: {}", line.text);
            let options = request.agent.expect("an agent").options;
            let held = if wanted {
                bypassing()
            } else {
                OptionValues::new()
            };
            assert_eq!(options, held, "{case}");
        }
    }
}
