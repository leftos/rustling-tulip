//! The evaluator of an agent's screen rules: the state one rendered session
//! shows.
//!
//! A plugin hands the daemon its rule table as data
//! ([`agent_api::ScreenRules`]); [`CompiledRules::try_compile`] checks the
//! whole table and compiles its patterns once, refusing the table outright
//! when any rule is unsound, and [`CompiledRules::read`] evaluates it over the
//! regions [`Screen`] reads back, by priority: the highest-priority rule whose
//! matcher hits its region, and none of whose guards does, decides the
//! reading. An overlay rule keeps whatever state the session already has,
//! since the overlay is drawn over a turn that may be running or done. A
//! background rule never decides the state: [`CompiledRules::read_background`]
//! reads those rules apart, as a second reading of the same screen. An
//! agent session's status watcher ([`crate::pty_state::watch`]) and the
//! plain-shell watcher ([`crate::pty_state::watch_plain_shell`]) read its
//! screen through the rules of the session's agent ([`rules_for`]).
//! [`CompiledRules::explain`] traces the same evaluation rule by rule.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use agent_api::{LineMatcher, RuleError, ScreenRegion, ScreenRule, ScreenRules, ScreenVerdict};
use protocol::AgentId;
use regex::Regex;

use super::Screen;

/// The state a session's screen shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenState {
    /// A turn is in progress.
    Working,
    /// A dialog or a prompt waits for an answer.
    AwaitingInput,
    /// Nothing is running.
    Idle,
}

/// What a rule says about the session's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The screen shows this state.
    State(ScreenState),
    /// An overlay is open: leave the status as it is.
    Keep,
    /// Hooks run under a turn's spinner: the status stays as it is.
    HooksRunning,
    /// Work runs on in the background. Only a background rule gives it, and
    /// [`CompiledRules::read_background`] reads those rules apart from the
    /// state rules, so a [`Reading`] never carries it.
    Background,
    /// No rule matched.
    NoMatch,
}

/// One evaluation: the verdict, and the rule that gave it (`None` when no rule
/// matched).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reading {
    pub verdict: Verdict,
    pub rule: Option<Arc<str>>,
    /// Whether the winning rule read the OSC title rather than the screen
    /// body, so a caller can refuse a state known only from the title.
    pub from_title: bool,
}

/// How many characters of a region a rule trace's preview keeps.
const PREVIEW_CHARS: usize = 240;

/// One agent's rule table with its patterns compiled, highest priority first.
pub struct CompiledRules {
    rules: Vec<CompiledRule>,
    /// Why the agent's table was refused, when it was: the set then holds no
    /// rule. Empty for a table that compiled.
    rejected: Vec<RuleError>,
}

/// One evaluation traced rule by rule: what [`CompiledRules::explain`] gives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Explanation {
    /// The reading the evaluation gives, the same [`CompiledRules::read`]
    /// gives.
    pub winner: Reading,
    /// Every rule, in the order it is evaluated.
    pub rules: Vec<RuleTrace>,
    /// Why the agent's table was refused, when it was.
    pub rejected: Vec<RuleError>,
}

/// What one rule saw in one evaluation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleTrace {
    pub name: Arc<str>,
    pub priority: u16,
    pub region: ScreenRegion,
    pub verdict: Verdict,
    /// Whether the rule fired: its matcher hit and no guard did.
    pub matched: bool,
    /// The index of the first guard that vetoed a matcher hit.
    pub vetoed_by: Option<usize>,
    /// The region's lines joined with `" | "`, cut to [`PREVIEW_CHARS`]
    /// characters.
    pub preview: String,
}

/// What one rule makes of its region.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    /// The matcher hit no line.
    Missed,
    /// The matcher hit and no guard did.
    Matched,
    /// The matcher hit, and the guard at this index vetoed it.
    Vetoed(usize),
}

/// One rule with its matchers compiled.
struct CompiledRule {
    name: Arc<str>,
    priority: u16,
    region: ScreenRegion,
    matcher: CompiledMatcher,
    not: Vec<CompiledMatcher>,
    verdict: Verdict,
}

/// One matcher, compiled.
enum CompiledMatcher {
    Contains(String),
    Line(Regex),
    FollowedOnlyBy { hit: Regex, allowed: Vec<Regex> },
}

impl CompiledRules {
    /// Compiles `rules`, sorted by descending priority (rules of one priority
    /// keep their table order), or refuses the whole table.
    ///
    /// # Errors
    ///
    /// Every problem [`ScreenRules::validate`] finds, then every pattern
    /// that does not compile, in table order; one is enough to refuse the
    /// table.
    pub fn try_compile(rules: &ScreenRules) -> Result<Self, Vec<RuleError>> {
        let mut errors = match rules.validate() {
            Ok(()) => Vec::new(),
            Err(errors) => errors,
        };
        let mut compiled = Vec::with_capacity(rules.rules.len());
        for (index, rule) in rules.rules.iter().enumerate() {
            match compile_rule(rule) {
                Ok(Some(rule)) => compiled.push(rule),
                Ok(None) => {}
                Err(problems) => errors.extend(
                    problems
                        .into_iter()
                        .map(|problem| RuleError::new(index, rule, problem)),
                ),
            }
        }
        if !errors.is_empty() {
            return Err(errors);
        }
        compiled.sort_by_key(|rule| Reverse(rule.priority));
        Ok(Self {
            rules: compiled,
            rejected: Vec::new(),
        })
    }

    /// A set with no rule, standing for a table refused for `rejected`.
    fn refused(rejected: Vec<RuleError>) -> Self {
        Self {
            rules: Vec::new(),
            rejected,
        }
    }

    /// The state the screen shows.
    #[must_use]
    pub fn read(&self, screen: &Screen) -> Reading {
        self.evaluate(screen, None)
    }

    /// The background rule that fires on the screen, by priority: the name of
    /// the first one, or `None` when none does. The state rules play no part.
    #[must_use]
    pub fn read_background(&self, screen: &Screen) -> Option<Arc<str>> {
        let mut regions = RegionLines::default();
        self.rules
            .iter()
            .filter(|rule| rule.verdict == Verdict::Background)
            .find(|rule| rule.outcome(regions.get(screen, rule.region)) == Outcome::Matched)
            .map(|rule| Arc::clone(&rule.name))
    }

    /// Whether the terminal's title says a turn runs: a rule reading the
    /// title, giving the [`ScreenState::Working`] state, matches the frame.
    /// The rules are read by region and verdict, so a plugin that names the
    /// turn's title its own way is read the same, and one with no such rule
    /// never holds a turn this way.
    #[must_use]
    pub fn title_reads_working(&self, screen: &Screen) -> bool {
        let mut regions = RegionLines::default();
        self.rules
            .iter()
            .filter(|rule| {
                rule.region == ScreenRegion::Title
                    && rule.verdict == Verdict::State(ScreenState::Working)
            })
            .any(|rule| rule.outcome(regions.get(screen, rule.region)) == Outcome::Matched)
    }

    /// The state the screen shows, with what every rule saw on the way, the
    /// background rules among them.
    #[must_use]
    pub fn explain(&self, screen: &Screen) -> Explanation {
        let mut rules = Vec::with_capacity(self.rules.len());
        let winner = self.evaluate(screen, Some(&mut rules));
        Explanation {
            winner,
            rules,
            rejected: self.rejected.clone(),
        }
    }

    /// The one evaluation [`Self::read`] and [`Self::explain`] share: the
    /// first state rule that fires decides the reading. Without a trace to
    /// fill it skips the background rules and stops there; with one it goes on
    /// and traces every rule.
    fn evaluate(&self, screen: &Screen, mut trace: Option<&mut Vec<RuleTrace>>) -> Reading {
        let mut regions = RegionLines::default();
        let mut winner: Option<&CompiledRule> = None;
        for rule in &self.rules {
            let state_rule = rule.verdict != Verdict::Background;
            if !state_rule && trace.is_none() {
                continue;
            }
            let lines = regions.get(screen, rule.region);
            let outcome = rule.outcome(lines);
            if winner.is_none() && state_rule && outcome == Outcome::Matched {
                winner = Some(rule);
            }
            match trace.as_deref_mut() {
                Some(traces) => traces.push(rule.trace(outcome, lines)),
                None if winner.is_some() => break,
                None => {}
            }
        }
        winner.map_or(
            Reading {
                verdict: Verdict::NoMatch,
                rule: None,
                from_title: false,
            },
            |rule| Reading {
                verdict: rule.verdict,
                rule: Some(Arc::clone(&rule.name)),
                from_title: rule.region == ScreenRegion::Title,
            },
        )
    }
}

/// Each agent's compiled rules, compiled on first use.
static BY_AGENT: LazyLock<Mutex<HashMap<AgentId, Arc<CompiledRules>>>> =
    LazyLock::new(Mutex::default);

/// The compiled screen rules of `agent`'s plugin, compiled once per agent.
/// An agent with no registered plugin gets no rules, and so does one whose
/// table is refused ([`compile_or_reject`]).
#[must_use]
pub fn rules_for(agent: &AgentId) -> Arc<CompiledRules> {
    let mut cache = crate::sync::lock(&BY_AGENT);
    let rules = cache.entry(agent.clone()).or_insert_with(|| {
        let compiled = if let Some(plugin) = agent_registry::plugin(agent) {
            compile_or_reject(agent, plugin.screen_rules())
        } else {
            tracing::warn!(
                "no agent plugin `{}` is registered; its screen has no rules",
                agent.0
            );
            CompiledRules::refused(Vec::new())
        };
        Arc::new(compiled)
    });
    Arc::clone(rules)
}

/// `agent`'s table compiled, or, when it is refused, one error naming every
/// bad rule and a set with no rule: the screen then never writes a status.
fn compile_or_reject(agent: &AgentId, rules: &ScreenRules) -> CompiledRules {
    match CompiledRules::try_compile(rules) {
        Ok(compiled) => compiled,
        Err(errors) => {
            let listed: Vec<String> = errors.iter().map(ToString::to_string).collect();
            tracing::error!(
                agent = %agent.0,
                errors = %listed.join("; "),
                "screen rules: the agent's table is refused; its screen has no rules"
            );
            CompiledRules::refused(errors)
        }
    }
}

/// A shell's prompt row, each pattern with whether it is the POSIX form,
/// which a row holding one of an agent's box glyphs never matches: PowerShell's
/// `PS <path>>`, its bare fallback `PS>`, and a nested prompt's repeated `>`
/// (`PS <path>>>`), cmd's `<drive>:\<path>>`, and a POSIX shell's row ending
/// in `$`, `#` or `%`, which may be the sigil alone. The POSIX form needs a
/// non-blank first column, which keeps an agent's statusline and footer rows,
/// drawn inside its own left spacing, from reading as the prompt.
const SHELL_PROMPTS: [(&str, bool); 3] = [
    (r"^PS(?: [^>]*)?>+$", false),
    (r"^[A-Za-z]:\\[^>]*>$", false),
    (r"^(?:\S.*)?[$#%]$", true),
];

/// [`SHELL_PROMPTS`] compiled once; a pattern that does not compile is left
/// out.
static COMPILED_PROMPTS: LazyLock<Vec<(Regex, bool)>> = LazyLock::new(|| {
    SHELL_PROMPTS
        .iter()
        .filter_map(|&(pattern, posix)| match Regex::new(pattern) {
            Ok(regex) => Some((regex, posix)),
            Err(error) => {
                tracing::error!(
                    pattern = pattern,
                    %error,
                    "screen rules: a shell prompt pattern did not compile; it is skipped"
                );
                None
            }
        })
        .collect()
});

/// Whether the shell is back at its own prompt, whatever an ended program left
/// painted above: the last line of the grid, soft-wrapped rows joined, is a
/// shell's prompt, or the shell, which marks its commands with OSC 133, last
/// marked a prompt start after any command's start or end.
#[must_use]
pub fn last_row_is_shell_prompt(screen: &Screen) -> bool {
    screen
        .bottom_logical_line()
        .is_some_and(|line| is_shell_prompt(line.trim_end()))
        || screen.at_marked_prompt()
}

fn is_shell_prompt(row: &str) -> bool {
    let box_glyph = row.contains(['│', '─', '❯']);
    COMPILED_PROMPTS
        .iter()
        .any(|(regex, posix)| !(*posix && box_glyph) && regex.is_match(row))
}

/// The regions read so far, so each one is read once per evaluation.
#[derive(Default)]
struct RegionLines {
    read: Vec<(ScreenRegion, Vec<String>)>,
}

impl RegionLines {
    /// The lines of `region`, read now unless this evaluation has already read
    /// them.
    fn get(&mut self, screen: &Screen, region: ScreenRegion) -> &[String] {
        let index = if let Some(index) = self.read.iter().position(|(key, _)| *key == region) {
            index
        } else {
            self.read.push((region, region_lines(screen, region)));
            self.read.len() - 1
        };
        &self.read[index].1
    }
}

/// Compiles one rule's matchers. A pattern that does not compile is an error
/// naming the matcher; a rule with a part this build does not know gives
/// `None`, since [`ScreenRules::validate`] already reports that part.
fn compile_rule(rule: &ScreenRule) -> Result<Option<CompiledRule>, Vec<String>> {
    let mut problems = Vec::new();
    let matcher = compile_matcher("its matcher", &rule.matcher, &mut problems);
    let mut not = Vec::with_capacity(rule.not.len());
    for (index, guard) in rule.not.iter().enumerate() {
        not.push(compile_matcher(
            &format!("guard {index}"),
            guard,
            &mut problems,
        ));
    }
    if !problems.is_empty() {
        return Err(problems);
    }
    let (Some(verdict), Some(matcher), Some(not)) = (
        verdict_of(rule.verdict),
        matcher,
        not.into_iter().collect::<Option<Vec<_>>>(),
    ) else {
        return Ok(None);
    };
    if rule.region == ScreenRegion::Unknown {
        return Ok(None);
    }
    Ok(Some(CompiledRule {
        name: Arc::from(rule.name.as_str()),
        priority: rule.priority,
        region: rule.region,
        matcher,
        not,
        verdict,
    }))
}

/// The verdict a rule gives, or `None` when this build does not know it.
fn verdict_of(verdict: ScreenVerdict) -> Option<Verdict> {
    match verdict {
        ScreenVerdict::Working => Some(Verdict::State(ScreenState::Working)),
        ScreenVerdict::AwaitingInput => Some(Verdict::State(ScreenState::AwaitingInput)),
        ScreenVerdict::Idle => Some(Verdict::State(ScreenState::Idle)),
        ScreenVerdict::Keep => Some(Verdict::Keep),
        ScreenVerdict::HooksRunning => Some(Verdict::HooksRunning),
        ScreenVerdict::Background => Some(Verdict::Background),
        ScreenVerdict::Unknown => None,
    }
}

/// Compiles one matcher, named `what` in a problem it adds to `problems` when
/// its pattern does not compile; `None` for that and for a matcher this
/// build does not know.
fn compile_matcher(
    what: &str,
    matcher: &LineMatcher,
    problems: &mut Vec<String>,
) -> Option<CompiledMatcher> {
    match matcher {
        LineMatcher::Contains(needle) => Some(CompiledMatcher::Contains(needle.clone())),
        LineMatcher::Regex(pattern) => match Regex::new(pattern) {
            Ok(regex) => Some(CompiledMatcher::Line(regex)),
            Err(error) => {
                problems.push(format!("{what} does not compile: {error}"));
                None
            }
        },
        LineMatcher::MatchFollowedOnlyBy { pattern, allowed } => {
            let hit = compile_regex(what, pattern, problems);
            let allowed: Vec<Option<Regex>> = allowed
                .iter()
                .enumerate()
                .map(|(index, regex)| {
                    compile_regex(&format!("{what}'s allowed row {index}"), regex, problems)
                })
                .collect();
            Some(CompiledMatcher::FollowedOnlyBy {
                hit: hit?,
                allowed: allowed.into_iter().collect::<Option<_>>()?,
            })
        }
        LineMatcher::Unknown => None,
    }
}

/// Compiles one regex, named `what` in a problem it adds to `problems` when
/// it does not compile.
fn compile_regex(what: &str, pattern: &str, problems: &mut Vec<String>) -> Option<Regex> {
    match Regex::new(pattern) {
        Ok(regex) => Some(regex),
        Err(error) => {
            problems.push(format!("{what} does not compile: {error}"));
            None
        }
    }
}

impl CompiledRule {
    /// What the rule makes of `lines`: whether its matcher hits one of them,
    /// and if so the first guard that also does.
    fn outcome(&self, lines: &[String]) -> Outcome {
        if !self.matcher.hits(lines) {
            return Outcome::Missed;
        }
        match self.not.iter().position(|guard| guard.hits(lines)) {
            Some(index) => Outcome::Vetoed(index),
            None => Outcome::Matched,
        }
    }

    /// The trace of this rule's `outcome` over `lines`.
    fn trace(&self, outcome: Outcome, lines: &[String]) -> RuleTrace {
        RuleTrace {
            name: Arc::clone(&self.name),
            priority: self.priority,
            region: self.region,
            verdict: self.verdict,
            matched: outcome == Outcome::Matched,
            vetoed_by: match outcome {
                Outcome::Vetoed(index) => Some(index),
                Outcome::Missed | Outcome::Matched => None,
            },
            preview: lines.join(" | ").chars().take(PREVIEW_CHARS).collect(),
        }
    }
}

impl CompiledMatcher {
    /// Whether the matcher hits `lines`, which run top to bottom: any of
    /// them for a row matcher; for [`Self::FollowedOnlyBy`], a row matching
    /// `hit` with every non-empty row below the last such one matching one
    /// of `allowed`.
    fn hits(&self, lines: &[String]) -> bool {
        match self {
            Self::Contains(needle) => lines.iter().any(|line| line.contains(needle.as_str())),
            Self::Line(regex) => lines.iter().any(|line| regex.is_match(line)),
            Self::FollowedOnlyBy { hit, allowed } => lines
                .iter()
                .rposition(|line| hit.is_match(line))
                .is_some_and(|last| {
                    lines.iter().skip(last + 1).all(|line| {
                        line.trim().is_empty() || allowed.iter().any(|regex| regex.is_match(line))
                    })
                }),
        }
    }
}

/// The lines of one region; a region this build does not know has none (a
/// compiled rule never reads one: [`CompiledRules::try_compile`] refuses it).
fn region_lines(screen: &Screen, region: ScreenRegion) -> Vec<String> {
    match region {
        ScreenRegion::BottomNonEmpty { rows } => screen.bottom_non_empty_lines(rows),
        ScreenRegion::BottomNonEmptyAboveTasks { rows } => {
            last_non_empty_above_tasks(&screen.region_rows().0, rows)
        }
        ScreenRegion::PromptBoxBody => screen.prompt_box_body(),
        ScreenRegion::AbovePromptBox { rows } => screen.above_prompt_box(rows),
        ScreenRegion::Title => screen.title().into_iter().collect(),
        ScreenRegion::AfterLastRule => screen.after_last_horizontal_rule(),
        ScreenRegion::FromLastMarkedRow {
            marker,
            or_marker,
            rows,
        } => from_last_marked_row(&screen.region_rows().0, marker, or_marker, rows),
        ScreenRegion::Unknown => Vec::new(),
    }
}

/// The marks a task panel draws before one of its rows.
const TASK_MARKS: [char; 6] = ['◻', '◼', '✔', '✓', '☐', '☒'];

/// One row of a task panel: a task's state mark and a space, then its text.
fn is_task_row(row: &str) -> bool {
    let text = row.trim_start();
    TASK_MARKS.iter().any(|&mark| {
        text.strip_prefix(mark)
            .is_some_and(|rest| rest.starts_with(' '))
    })
}

/// Whether `row` heads a task panel: a `3/3 tasks done` (or `1 task done`)
/// count.
fn is_task_panel_header(row: &str) -> bool {
    let Some((done, rest)) = row.trim().split_once('/') else {
        return false;
    };
    let Some((total, tail)) = rest.split_once(' ') else {
        return false;
    };
    let tail = tail
        .strip_prefix("tasks ")
        .or_else(|| tail.strip_prefix("task "));
    is_count(done)
        && is_count(total)
        && tail.is_some_and(|after| after.strip_prefix("done").is_some_and(is_word_end))
}

/// Whether `text` is a run of ASCII digits, the counts a task panel's header
/// carries.
fn is_count(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

/// Whether nothing word-like follows the text just matched: the word boundary
/// that ends the header's count.
fn is_word_end(after: &str) -> bool {
    after
        .chars()
        .next()
        .is_none_or(|c| !c.is_alphanumeric() && c != '_')
}

/// Whether `row` is a task panel's one summary row of the tasks it leaves
/// out: `… +2 tasks (open)`, `… +2 completed`.
fn is_task_summary_row(row: &str) -> bool {
    row.trim()
        .strip_prefix("… +")
        .and_then(|rest| rest.split_once(' '))
        .is_some_and(|(count, words)| {
            is_count(count) && words.chars().next().is_some_and(char::is_alphabetic)
        })
}

/// The last `n` non-empty rows of `rows`, a trailing task panel left out:
/// blank rows, then a run of task rows (with at most one summary row of the
/// tasks it leaves out directly under them) and the `N/M tasks done` header
/// directly above them. Without both a task row and its header there is no
/// panel, and the rows read exactly as [`Screen::bottom_non_empty_lines`]
/// gives them.
fn last_non_empty_above_tasks(rows: &[String], n: usize) -> Vec<String> {
    let mut end = rows.len();
    while end > 0 && rows[end - 1].is_empty() {
        end -= 1;
    }
    let mut tasks_end = end;
    if tasks_end > 0 && is_task_summary_row(&rows[tasks_end - 1]) {
        tasks_end -= 1;
    }
    let mut top = tasks_end;
    while top > 0 && is_task_row(&rows[top - 1]) {
        top -= 1;
    }
    if top < tasks_end && top > 0 && is_task_panel_header(&rows[top - 1]) {
        end = top - 1;
    }
    let mut lines: Vec<String> = rows[..end]
        .iter()
        .filter(|row| !row.is_empty())
        .cloned()
        .collect();
    let excess = lines.len().saturating_sub(n);
    lines.drain(..excess);
    lines
}

/// The last `n` non-empty rows of `rows` from the last one that starts with
/// `marker` or `or_marker` (leading blanks skipped) down, that row included;
/// the last `n` non-empty rows of all of them when none does.
fn from_last_marked_row(
    rows: &[String],
    marker: char,
    or_marker: Option<char>,
    n: usize,
) -> Vec<String> {
    let start = rows
        .iter()
        .rposition(|row| {
            let text = row.trim_start();
            text.starts_with(marker) || or_marker.is_some_and(|other| text.starts_with(other))
        })
        .unwrap_or(0);
    let mut lines: Vec<String> = rows[start..]
        .iter()
        .filter(|row| !row.is_empty())
        .cloned()
        .collect();
    let excess = lines.len().saturating_sub(n);
    lines.drain(..excess);
    lines
}

#[cfg(test)]
#[expect(clippy::expect_used, reason = "test assertions")]
mod tests {
    use super::*;
    use crate::screen::fixture_screen::screen_from;
    use unicode_width::UnicodeWidthStr;

    /// The state the screen shows by Claude's rules.
    fn read_claude(screen: &Screen) -> Reading {
        rules_for(&agent_registry::default_agent()).read(screen)
    }

    /// Claude's rule table as its plugin hands it over.
    fn claude_table() -> &'static ScreenRules {
        agent_api::AgentPlugin::screen_rules(&agent_claude::CLAUDE)
    }

    /// The regex Claude's compiled rules hold for the line rule `name`.
    fn line_rule(name: &str) -> Regex {
        rules_for(&agent_registry::default_agent())
            .rules
            .iter()
            .find(|rule| &*rule.name == name)
            .and_then(|rule| match &rule.matcher {
                CompiledMatcher::Line(regex) => Some(regex.clone()),
                CompiledMatcher::Contains(_) | CompiledMatcher::FollowedOnlyBy { .. } => None,
            })
            .expect("a compiled line rule")
    }

    fn rule(
        name: &str,
        priority: u16,
        region: ScreenRegion,
        matcher: LineMatcher,
        verdict: ScreenVerdict,
    ) -> ScreenRule {
        ScreenRule {
            name: name.to_string(),
            priority,
            region,
            matcher,
            not: Vec::new(),
            verdict,
        }
    }

    /// A rule that reads `BUSY` anywhere in the last four rows as working.
    fn busy_rule(name: &str, priority: u16) -> ScreenRule {
        rule(
            name,
            priority,
            ScreenRegion::BottomNonEmpty { rows: 4 },
            LineMatcher::Contains("BUSY".to_string()),
            ScreenVerdict::Working,
        )
    }

    /// `rules` compiled, which the test expects to succeed.
    fn compiled(rules: Vec<ScreenRule>) -> CompiledRules {
        CompiledRules::try_compile(&ScreenRules { rules }).expect("the table compiles")
    }

    #[test]
    fn claude_rules_all_compile() {
        let compiled =
            CompiledRules::try_compile(claude_table()).expect("Claude's rule table compiles");
        assert_eq!(
            compiled.rules.len(),
            claude_table().rules.len(),
            "no Claude rule was dropped"
        );
        let background = compiled
            .rules
            .iter()
            .filter(|rule| rule.verdict == Verdict::Background)
            .count();
        assert_eq!(background, 2, "two of them read background work");
    }

    #[test]
    fn a_review_above_a_task_panel_reads_awaiting_input() {
        let reading = read_claude(&screen_from(include_str!(
            "fixtures/claude--v2.1.330-ask-review-tasks-w200.txt"
        )));
        assert_eq!(reading.verdict, Verdict::State(ScreenState::AwaitingInput));
        assert_eq!(reading.rule.as_deref(), Some("dialog_question_review"));
    }

    /// `rows` as a screen hands them over.
    fn rows_of(rows: &[&str]) -> Vec<String> {
        rows.iter().map(|row| (*row).to_owned()).collect()
    }

    #[test]
    fn above_tasks_drops_a_trailing_task_panel() {
        let rows = rows_of(&[
            "❯ 1. Submit answers",
            "2. Cancel",
            "",
            "  0/3 tasks done",
            "  ◻ a",
            "  ◻ b",
        ]);
        assert_eq!(
            last_non_empty_above_tasks(&rows, 2),
            ["❯ 1. Submit answers", "2. Cancel"]
        );
        let done = rows_of(&["1. Submit answers", "1/1 task done", "  ✔ Fix it"]);
        assert_eq!(last_non_empty_above_tasks(&done, 2), ["1. Submit answers"]);
        for summary in ["      … +2 tasks (open)", "      … +2 completed"] {
            let rows = rows_of(&["1. Submit answers", "0/7 tasks done", "  ◻ a", summary]);
            assert_eq!(last_non_empty_above_tasks(&rows, 2), ["1. Submit answers"]);
        }
    }

    /// `capture` with a right-hand file panel: every row padded to one cell
    /// column past the widest row and closed with the panel's edge, above
    /// four bare-edge rows at the bottom.
    fn with_side_panel(capture: &str) -> String {
        let lines: Vec<&str> = capture.lines().collect();
        let column = lines
            .iter()
            .map(|line| UnicodeWidthStr::width(*line))
            .max()
            .unwrap_or(0)
            + 1;
        let mut rows: Vec<String> = lines
            .iter()
            .map(|line| {
                let pad = column - UnicodeWidthStr::width(*line);
                format!("{line}{}│ notes.md", " ".repeat(pad))
            })
            .collect();
        let bare = format!("{}│", " ".repeat(column));
        for _ in 0..4 {
            rows.push(bare.clone());
        }
        rows.join("\n")
    }

    #[test]
    fn a_rewind_overlay_reads_beside_a_file_panel() {
        let capture = with_side_panel(include_str!("fixtures/claude--v2346-rewind-restore.txt"));
        let reading = read_claude(&screen_from(&capture));
        assert_eq!(reading.verdict, Verdict::Keep);
        assert_eq!(reading.rule.as_deref(), Some("overlay_rewind_restore"));
    }

    /// `lines` as a capture's text, one row each.
    fn capture(lines: &[&str]) -> String {
        let mut text = lines.join("\n");
        text.push('\n');
        text
    }

    /// A reply row quoting the agents view's heading.
    const QUOTED_AGENTS_VIEW: &str = "● The view said: Your session moved to the background · enter opens it · esc returns to it";

    #[test]
    fn a_quoted_agents_view_heading_does_not_pin_the_status() {
        let rule = "─".repeat(60);
        let idle = capture(&[
            QUOTED_AGENTS_VIEW,
            "",
            &rule,
            "❯ ",
            &rule,
            "  ⏵⏵ auto mode on (shift+tab to cycle)",
        ]);
        assert_eq!(
            read_claude(&screen_from(&idle)).verdict,
            Verdict::State(ScreenState::Idle)
        );
        let question = capture(&[
            QUOTED_AGENTS_VIEW,
            "",
            &rule,
            " ☐ Keep",
            "",
            "Keep the file?",
            "",
            "❯ 1. Yes",
            "  2. No",
            "  3. Type something.",
            &rule,
            "  4. Chat about this",
            "",
            "Enter to select · ↑/↓ to navigate · Esc to cancel",
        ]);
        assert_eq!(
            read_claude(&screen_from(&question)).verdict,
            Verdict::State(ScreenState::AwaitingInput)
        );
    }

    #[test]
    fn rewind_with_code_changes_reads_as_its_overlay() {
        let rewind = capture(&[
            "  Rewind",
            "",
            "  Restore to the point before you sent this message:",
            "",
            "  │ fix the build",
            "",
            "  The conversation goes back to before this message.",
            "",
            "❯ 1. Restore code and conversation",
            "  2. Restore conversation",
            "  3. Restore code",
            "  4. Summarize from here",
            "  5. Summarize up to here",
            "  6. Never mind",
        ]);
        let reading = read_claude(&screen_from(&rewind));
        assert_eq!(reading.verdict, Verdict::Keep);
        assert_eq!(reading.rule.as_deref(), Some("overlay_rewind_restore"));
    }

    #[test]
    fn above_tasks_skips_only_one_summary_row_under_task_rows() {
        let no_tasks = rows_of(&["1. Submit answers", "0/7 tasks done", "  … +2 tasks (open)"]);
        assert_eq!(
            last_non_empty_above_tasks(&no_tasks, 2),
            ["0/7 tasks done", "  … +2 tasks (open)"]
        );
        let two = rows_of(&[
            "1. Submit",
            "0/7 tasks done",
            "  ◻ a",
            "  … +2 completed",
            "  … +2 tasks (open)",
        ]);
        assert_eq!(
            last_non_empty_above_tasks(&two, 2),
            ["  … +2 completed", "  … +2 tasks (open)"]
        );
        let other = rows_of(&["1. Submit", "0/7 tasks done", "  ◻ a", "  … more"]);
        assert_eq!(last_non_empty_above_tasks(&other, 2), ["  ◻ a", "  … more"]);
    }

    #[test]
    fn above_tasks_without_a_panel_is_bottom_non_empty() {
        let rows = rows_of(&["a", "", "b", "c"]);
        assert_eq!(last_non_empty_above_tasks(&rows, 2), ["b", "c"]);
    }

    #[test]
    fn a_lone_task_like_row_is_not_a_panel() {
        let rows = rows_of(&["a", "", "b", "◻ x"]);
        assert_eq!(last_non_empty_above_tasks(&rows, 2), ["b", "◻ x"]);
        let header_only = rows_of(&["a", "", "0/3 tasks done"]);
        assert_eq!(
            last_non_empty_above_tasks(&header_only, 2),
            ["a", "0/3 tasks done"]
        );
    }

    /// The background rule Claude's rules read on `text`, as a screen.
    fn read_background_claude(text: &str) -> Option<Arc<str>> {
        rules_for(&agent_registry::default_agent()).read_background(&screen_from(text))
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one row per capture; the table is the test"
    )]
    fn background_footer_is_read_from_fixtures() {
        let shown = [
            (
                "claude--idle-background-shell",
                include_str!("fixtures/claude--idle-background-shell.txt"),
                "background_shell",
            ),
            (
                "claude--v2301-done-shell-running--w100",
                include_str!("fixtures/claude--v2301-done-shell-running--w100.txt"),
                "background_shell",
            ),
            (
                "claude--v2302-working-agents-panel--w119",
                include_str!("fixtures/claude--v2302-working-agents-panel--w119.txt"),
                "background_subagents",
            ),
            (
                "v71-agents-running",
                include_str!("fixtures/v71-agents-running.txt"),
                "background_shell",
            ),
            (
                "v194-agent-view-chat-about-this-typed",
                include_str!("fixtures/v194-agent-view-chat-about-this-typed.txt"),
                "background_shell",
            ),
            (
                "v198-main-up-lands-on-tasks-pill",
                include_str!("fixtures/v198-main-up-lands-on-tasks-pill.txt"),
                "background_shell",
            ),
            (
                "v2318-subagent-running-w40",
                include_str!("fixtures/v2318-subagent-running-w40.txt"),
                "background_subagents",
            ),
            (
                "claude--v2330-manual-mode-bg-shell",
                include_str!("fixtures/claude--v2330-manual-mode-bg-shell.txt"),
                "background_shell",
            ),
            (
                "claude--v2330-default-mode-setting-bg-shell",
                include_str!("fixtures/claude--v2330-default-mode-setting-bg-shell.txt"),
                "background_shell",
            ),
            (
                "claude--v2330-manual-mode-bg-shell-and-agent",
                include_str!("fixtures/claude--v2330-manual-mode-bg-shell-and-agent.txt"),
                "background_shell",
            ),
            (
                "claude--v2.1.150-default-mode-bg-shell",
                include_str!("fixtures/claude--v2.1.150-default-mode-bg-shell.txt"),
                "background_shell",
            ),
            (
                "claude--v2.1.330-default-mode-bg-shell-and-monitor",
                include_str!("fixtures/claude--v2.1.330-default-mode-bg-shell-and-monitor.txt"),
                "background_shell",
            ),
            (
                "claude--v2.1.330-slow-first-token-5s",
                include_str!("fixtures/claude--v2.1.330-slow-first-token-5s.txt"),
                "background_shell",
            ),
            (
                "claude--v2.1.330-subagent-running-past-1m",
                include_str!("fixtures/claude--v2.1.330-subagent-running-past-1m.txt"),
                "background_subagents",
            ),
            (
                "claude--v2.1.330-subagent-running-past-2m",
                include_str!("fixtures/claude--v2.1.330-subagent-running-past-2m.txt"),
                "background_subagents",
            ),
        ];
        for (name, text, rule) in shown {
            assert_eq!(
                read_background_claude(text).as_deref(),
                Some(rule),
                "{name}: background work not read"
            );
        }
        let absent = [
            (
                "claude--fresh-idle",
                include_str!("fixtures/claude--fresh-idle.txt"),
            ),
            ("claude--done", include_str!("fixtures/claude--done.txt")),
            ("v03-ready", include_str!("fixtures/v03-ready.txt")),
            ("c11-turn1-end", include_str!("fixtures/c11-turn1-end.txt")),
            (
                "claude--working",
                include_str!("fixtures/claude--working.txt"),
            ),
            (
                "claude--permission-bash",
                include_str!("fixtures/claude--permission-bash.txt"),
            ),
        ];
        for (name, text) in absent {
            assert_eq!(
                read_background_claude(text),
                None,
                "{name}: background work read where none runs"
            );
        }
    }

    #[test]
    fn background_rule_ignores_prose() {
        let capture = include_str!("fixtures/v03-ready.txt");
        let prose = with_rows_above_the_box(
            capture,
            &[
                "  ran 2 shell commands · 1 shell",
                "  ⏵⏵ auto mode on · 1 shell",
                "✻ Worked for 6s · done 12:36 PM · 1 shell still running",
            ],
        );
        assert_eq!(
            read_background_claude(&prose),
            None,
            "a transcript row above the box read as background work"
        );
        let mode_line = "  ⏵⏵ auto mode on (shift+tab to cycle) · ← 2 agents";
        assert!(capture.contains(mode_line));
        let footer = capture.replace(mode_line, "  ⏵⏵ auto mode on · 2 shells · ← 2 agents");
        assert_eq!(
            read_background_claude(&footer).as_deref(),
            Some("background_shell"),
            "the footer's shell count was not read"
        );
        let rule = line_rule("background_shell");
        for other in [
            "  ran 2 shell commands · 1 shell commands",
            "✻ Worked for 6s · done 12:36 PM · 1 shell still running",
            "  ⏵⏵ auto mode on · 1 shell still running",
        ] {
            assert!(!rule.is_match(other), "read as a shell count: {other:?}");
        }
    }

    #[test]
    fn background_rule_reads_monitors_and_mcp_tasks() {
        let capture = include_str!("fixtures/v03-ready.txt");
        let mode_line = "  ⏵⏵ auto mode on (shift+tab to cycle) · ← 2 agents";
        assert!(capture.contains(mode_line));
        for footer in [
            "  ⏵⏵ auto mode on · 1 MCP task · ← 2 agents",
            "  ⏵⏵ auto mode on · 3 MCP tasks · ← 2 agents",
            "  ⏵⏵ auto mode on · 2 monitors · ← 2 agents",
            "  ⏸ manual mode on · 1 monitor",
            "  ⏵⏵ auto mode on (shift+tab to cycle) · 1 shell, 2 monitors · ← 2 agents",
            "  ⏵⏵ auto mode on · 2 background tasks · ← 2 agents",
        ] {
            let text = capture.replace(mode_line, footer);
            assert_eq!(
                read_background_claude(&text).as_deref(),
                Some("background_shell"),
                "{footer:?}: background work not read"
            );
        }
        let rule = line_rule("background_shell");
        for other in [
            "  ⏵⏵ auto mode on (shift+tab to cycle) · ← 2 agents",
            "  ⏸ manual mode on",
            "  MCP tools · /mcp (loaded on-demand)",
            "Running 1 MCP task…",
            "  ⏵⏵ auto mode on · 1 Artifact comment monitor",
            "  ⏵⏵ auto mode on · 1 MCP task still running",
            "  ⏵⏵ auto mode on · 2 local agents",
        ] {
            assert!(!rule.is_match(other), "read as background work: {other:?}");
        }
    }

    #[test]
    fn after_last_rule_region_reads_the_footer() {
        let rule_row = "─".repeat(24);
        let footer = compiled(vec![rule(
            "footer_shell",
            100,
            ScreenRegion::AfterLastRule,
            LineMatcher::Contains("1 shell".to_string()),
            ScreenVerdict::Idle,
        )]);
        let needle_above_the_rule = screen_from(&format!(
            "some output\n1 shell running\nmore output\n{rule_row}\n  ? for shortcuts"
        ));
        let miss = footer.read(&needle_above_the_rule);
        assert_eq!(
            miss.verdict,
            Verdict::NoMatch,
            "the footer below the last rule holds no needle"
        );
        let needle_below_the_rule = screen_from(&format!(
            "some output\nmore output\n{rule_row}\n1 shell running"
        ));
        let hit = footer.read(&needle_below_the_rule);
        assert_eq!(hit.rule.as_deref(), Some("footer_shell"));
        assert_eq!(hit.verdict, Verdict::State(ScreenState::Idle));
        let last_four = compiled(vec![rule(
            "last_four",
            100,
            ScreenRegion::BottomNonEmpty { rows: 4 },
            LineMatcher::Contains("1 shell".to_string()),
            ScreenVerdict::Idle,
        )]);
        let hit = last_four.read(&needle_above_the_rule);
        assert_eq!(
            hit.rule.as_deref(),
            Some("last_four"),
            "the text is there; the region is what misses"
        );
    }

    /// In a pane narrower than a question's footer, the footer wraps across
    /// two rows; the dialog is still up, and its `❯ 1.` row is not an idle box.
    #[test]
    fn a_question_whose_footer_wrapped_still_reads_as_a_dialog() {
        let rules = rules_for(&agent_registry::default_agent());
        for (name, capture) in [
            (
                "w48",
                include_str!("fixtures/claude--question-footer-wrapped-w48.txt"),
            ),
            (
                "w40",
                include_str!("fixtures/claude--question-footer-wrapped-w40.txt"),
            ),
        ] {
            let reading = rules.read(&screen_from(capture));
            assert_eq!(
                reading.verdict,
                Verdict::State(ScreenState::AwaitingInput),
                "{name}: rule {:?}",
                reading.rule
            );
        }
    }

    /// Tab and Down take the hint off a permission dialog's footer. Under a
    /// named session's second rule the idle box would otherwise win.
    #[test]
    fn a_permission_dialog_without_its_hint_still_reads_as_a_dialog() {
        let rules = rules_for(&agent_registry::default_agent());
        let named = include_str!("fixtures/v2319-edit-perm-session-rule.txt")
            .replace(" Esc to cancel · Tab to amend", " Esc to cancel");
        assert!(!named.contains("Tab to amend"), "the hint must be gone");
        for (name, capture) in [
            ("v23", include_str!("fixtures/v23-amend-open.txt")),
            ("v24", include_str!("fixtures/v24-amend-typed.txt")),
            ("named session", named.as_str()),
        ] {
            let reading = rules.read(&screen_from(capture));
            assert_eq!(
                reading.rule.as_deref(),
                Some("dialog_permission"),
                "{name}: verdict {:?}",
                reading.verdict
            );
            assert_eq!(
                reading.verdict,
                Verdict::State(ScreenState::AwaitingInput),
                "{name}"
            );
        }
    }

    /// A select list whose Esc does anything but cancel is not a question
    /// that needs the owner: ultrareview's dialogs and `/remote-control`.
    #[test]
    fn a_select_footer_with_another_esc_action_is_not_a_question() {
        let rules = rules_for(&agent_registry::default_agent());
        let capture = include_str!("fixtures/v2319-ask-long-question-w120.txt");
        let footer = "Enter to select · ↑/↓ to navigate · Esc to cancel";
        assert!(capture.contains(footer), "the capture draws the footer");
        for other in [
            "Enter to select · Esc to go back",
            "Enter to select · Esc to continue",
        ] {
            let reading = rules.read(&screen_from(&capture.replace(footer, other)));
            assert_ne!(
                reading.rule.as_deref(),
                Some("dialog_question"),
                "{other}: must not read as a question"
            );
            assert_ne!(
                reading.verdict,
                Verdict::State(ScreenState::AwaitingInput),
                "{other}: rule {:?}",
                reading.rule
            );
        }
    }

    #[test]
    fn explain_lists_every_rule_with_the_winner_marked() {
        let screen = screen_from(include_str!("fixtures/v21-perm-bash.txt"));
        let rules = rules_for(&agent_registry::default_agent());
        let explanation = rules.explain(&screen);
        assert_eq!(
            explanation.winner,
            rules.read(&screen),
            "explain and read agree"
        );
        let names: Vec<&str> = explanation.rules.iter().map(|trace| &*trace.name).collect();
        let table: Vec<&str> = claude_table()
            .rules
            .iter()
            .map(|r| r.name.as_str())
            .collect();
        assert_eq!(names, table, "every rule, in priority order");
        let winner = explanation.winner.rule.as_deref().expect("a rule wins");
        let at = names
            .iter()
            .position(|name| *name == winner)
            .expect("the winner is listed");
        assert!(
            explanation.rules[at].matched,
            "the winner is marked matched"
        );
        assert_eq!(explanation.rules[at].vetoed_by, None);
        for above in &explanation.rules[..at] {
            assert!(
                !above.matched,
                "{} sits above the winner yet matched",
                above.name
            );
        }
        assert_eq!(explanation.rejected, Vec::<RuleError>::new());
    }

    #[test]
    fn explain_reports_the_guard_that_vetoed() {
        let guarded = ScreenRule {
            not: vec![
                LineMatcher::Contains("absent".to_string()),
                LineMatcher::Contains("VETO".to_string()),
            ],
            verdict: ScreenVerdict::AwaitingInput,
            ..busy_rule("guarded", 900)
        };
        let rules = compiled(vec![guarded, busy_rule("busy", 100)]);
        let explanation = rules.explain(&screen_from("BUSY VETO"));
        let guarded = &explanation.rules[0];
        assert_eq!(&*guarded.name, "guarded");
        assert!(!guarded.matched);
        assert_eq!(guarded.vetoed_by, Some(1), "the second guard vetoed");
        assert_eq!(guarded.priority, 900);
        assert_eq!(guarded.region, ScreenRegion::BottomNonEmpty { rows: 4 });
        assert_eq!(guarded.verdict, Verdict::State(ScreenState::AwaitingInput));
        let busy = &explanation.rules[1];
        assert!(busy.matched);
        assert_eq!(busy.vetoed_by, None);
        assert_eq!(explanation.winner.rule.as_deref(), Some("busy"));
        let missed = rules.explain(&screen_from("idle"));
        assert!(
            missed
                .rules
                .iter()
                .all(|t| !t.matched && t.vetoed_by.is_none())
        );
        assert_eq!(missed.winner.verdict, Verdict::NoMatch);
    }

    #[test]
    fn explain_preview_is_capped_at_240_chars() {
        let rules = compiled(vec![busy_rule("busy", 100)]);
        let short = rules.explain(&screen_from("one\r\ntwo BUSY"));
        assert_eq!(short.rules[0].preview, "one | two BUSY");
        let long = "x".repeat(200);
        let text = format!("{long}\r\n{long}");
        let preview = &rules.explain(&screen_from(&text)).rules[0].preview;
        assert_eq!(preview.chars().count(), 240);
        assert_eq!(*preview, format!("{long} | {}", "x".repeat(37)));
    }

    #[test]
    fn a_table_with_one_bad_regex_is_rejected_whole() {
        let rules = ScreenRules {
            rules: vec![
                rule(
                    "broken",
                    900,
                    ScreenRegion::BottomNonEmpty { rows: 4 },
                    LineMatcher::Regex("(unclosed".to_string()),
                    ScreenVerdict::AwaitingInput,
                ),
                busy_rule("busy", 100),
            ],
        };
        let errors = CompiledRules::try_compile(&rules)
            .err()
            .expect("a table with a bad regex is refused");
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(errors[0].rule, "broken");
        assert!(
            errors[0]
                .problem
                .starts_with("its matcher does not compile"),
            "{errors:?}"
        );

        let installed = compile_or_reject(&AgentId("test-agent".to_owned()), &rules);
        let explanation = installed.explain(&screen_from("BUSY"));
        assert!(
            explanation.rules.is_empty(),
            "no rule of a rejected table is used"
        );
        assert_eq!(explanation.winner.verdict, Verdict::NoMatch);
        assert_eq!(
            explanation.rejected, errors,
            "the rejection shows in the trace"
        );
    }

    #[test]
    fn an_unknown_part_rejects_the_whole_table() {
        let unknown_guard = ScreenRule {
            not: vec![LineMatcher::Unknown],
            ..busy_rule("unknown_guard", 800)
        };
        let unknown_region = ScreenRule {
            region: ScreenRegion::Unknown,
            ..busy_rule("unknown_region", 700)
        };
        let unknown_verdict = ScreenRule {
            verdict: ScreenVerdict::Unknown,
            ..busy_rule("unknown_verdict", 600)
        };
        let rules = ScreenRules {
            rules: vec![
                rule(
                    "unknown_matcher",
                    900,
                    ScreenRegion::BottomNonEmpty { rows: 4 },
                    LineMatcher::Unknown,
                    ScreenVerdict::AwaitingInput,
                ),
                unknown_guard,
                unknown_region,
                unknown_verdict,
                busy_rule("busy", 100),
            ],
        };
        let errors = CompiledRules::try_compile(&rules)
            .err()
            .expect("a table with unknown parts is refused");
        let refused: Vec<&str> = errors.iter().map(|error| error.rule.as_str()).collect();
        assert_eq!(
            refused,
            [
                "unknown_matcher",
                "unknown_guard",
                "unknown_region",
                "unknown_verdict"
            ],
            "every rule with an unknown part is named, and the table is refused"
        );
    }

    #[test]
    fn a_rising_priority_table_is_rejected() {
        let idle_first = ScreenRule {
            verdict: ScreenVerdict::Idle,
            ..busy_rule("low", 100)
        };
        let rules = ScreenRules {
            rules: vec![idle_first, busy_rule("high", 500)],
        };
        let errors = CompiledRules::try_compile(&rules)
            .err()
            .expect("a table whose priorities rise is refused");
        let refused: Vec<&str> = errors.iter().map(|error| error.rule.as_str()).collect();
        assert_eq!(refused, ["high"], "{errors:?}");
    }

    #[test]
    fn a_plugin_without_rules_reads_no_match() {
        let compiled = compiled(Vec::new());
        let reading = compiled.read(&screen_from(include_str!(
            "fixtures/v71-agents-running.txt"
        )));
        assert_eq!(
            reading,
            Reading {
                verdict: Verdict::NoMatch,
                rule: None,
                from_title: false
            }
        );
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one row per capture; the table is the test"
    )]
    fn every_fixture_reads_its_state() {
        use ScreenState::{AwaitingInput, Idle, Working};
        use Verdict::{Keep, State};
        let cases: [(&str, &str, Verdict); 223] = [
            (
                "claude--v2339-ask-solo",
                include_str!("fixtures/claude--v2339-ask-solo.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2339-ask-solo-down",
                include_str!("fixtures/claude--v2339-ask-solo-down.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2339-ask-solo-type-cursor",
                include_str!("fixtures/claude--v2339-ask-solo-type-cursor.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2339-ask-solo-typed",
                include_str!("fixtures/claude--v2339-ask-solo-typed.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2339-ask-multi-q1",
                include_str!("fixtures/claude--v2339-ask-multi-q1.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2339-ask-multi-q2-first",
                include_str!("fixtures/claude--v2339-ask-multi-q2-first.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2339-ask-multi-q2-ticked",
                include_str!("fixtures/claude--v2339-ask-multi-q2-ticked.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2339-ask-multi-q2-type-cursor",
                include_str!("fixtures/claude--v2339-ask-multi-q2-type-cursor.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2339-ask-multi-q2-next",
                include_str!("fixtures/claude--v2339-ask-multi-q2-next.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2339-ask-multi-q2-typed-next",
                include_str!("fixtures/claude--v2339-ask-multi-q2-typed-next.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2339-ask-review",
                include_str!("fixtures/claude--v2339-ask-review.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2339-ask-long-question",
                include_str!("fixtures/claude--v2339-ask-long-question.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2346-ask-solo",
                include_str!("fixtures/claude--v2346-ask-solo.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2346-ask-multi-q1",
                include_str!("fixtures/claude--v2346-ask-multi-q1.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2346-ask-multi-q2",
                include_str!("fixtures/claude--v2346-ask-multi-q2.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2346-ask-multi-q2-ticked",
                include_str!("fixtures/claude--v2346-ask-multi-q2-ticked.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2346-ask-review",
                include_str!("fixtures/claude--v2346-ask-review.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2346-permission",
                include_str!("fixtures/claude--v2346-permission.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2346-trust",
                include_str!("fixtures/claude--v2346-trust.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2346-mcp-server",
                include_str!("fixtures/claude--v2346-mcp-server.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2346-plan",
                include_str!("fixtures/claude--v2346-plan.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2346-rewind",
                include_str!("fixtures/claude--v2346-rewind.txt"),
                Keep,
            ),
            (
                "claude--v2346-rewind-restore",
                include_str!("fixtures/claude--v2346-rewind-restore.txt"),
                Keep,
            ),
            (
                "claude--v2346-btw-pending",
                include_str!("fixtures/claude--v2346-btw-pending.txt"),
                Keep,
            ),
            (
                "claude--v2346-btw",
                include_str!("fixtures/claude--v2346-btw.txt"),
                Keep,
            ),
            (
                "claude--v2346-transcript",
                include_str!("fixtures/claude--v2346-transcript.txt"),
                Keep,
            ),
            (
                "claude--v2358-ask-three-q1-w50",
                include_str!("fixtures/claude--v2358-ask-three-q1-w50.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2358-ask-three-q1-w59",
                include_str!("fixtures/claude--v2358-ask-three-q1-w59.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2358-ask-three-q1-w90",
                include_str!("fixtures/claude--v2358-ask-three-q1-w90.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2358-ask-three-q2-after-answer-w45",
                include_str!("fixtures/claude--v2358-ask-three-q2-after-answer-w45.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2358-ask-three-q2-after-answer-w59",
                include_str!("fixtures/claude--v2358-ask-three-q2-after-answer-w59.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2358-ask-three-q2-after-answer-w90",
                include_str!("fixtures/claude--v2358-ask-three-q2-after-answer-w90.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2358-ask-three-q2-type-empty-w59",
                include_str!("fixtures/claude--v2358-ask-three-q2-type-empty-w59.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2358-ask-three-q2-type-empty-w90",
                include_str!("fixtures/claude--v2358-ask-three-q2-type-empty-w90.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2358-ask-three-q2-type-text-w45",
                include_str!("fixtures/claude--v2358-ask-three-q2-type-text-w45.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2358-ask-three-q2-type-text-w59",
                include_str!("fixtures/claude--v2358-ask-three-q2-type-text-w59.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2358-ask-three-q2-type-text-w90",
                include_str!("fixtures/claude--v2358-ask-three-q2-type-text-w90.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2358-ask-three-review-w50",
                include_str!("fixtures/claude--v2358-ask-three-review-w50.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2358-ask-three-review-w59",
                include_str!("fixtures/claude--v2358-ask-three-review-w59.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2358-ask-three-review-w90",
                include_str!("fixtures/claude--v2358-ask-three-review-w90.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2358-ask-single-w50",
                include_str!("fixtures/claude--v2358-ask-single-w50.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2358-ask-single-w90",
                include_str!("fixtures/claude--v2358-ask-single-w90.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2358-ask-single-type-text-w59",
                include_str!("fixtures/claude--v2358-ask-single-type-text-w59.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2358-ask-single-type-text-w90",
                include_str!("fixtures/claude--v2358-ask-single-type-text-w90.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2358-ask-multi-w50",
                include_str!("fixtures/claude--v2358-ask-multi-w50.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2358-ask-multi-w90",
                include_str!("fixtures/claude--v2358-ask-multi-w90.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2358-ask-multi-type-text-w59",
                include_str!("fixtures/claude--v2358-ask-multi-type-text-w59.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2358-ask-multi-type-text-w90",
                include_str!("fixtures/claude--v2358-ask-multi-type-text-w90.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2358-ask-multi-on-submit-w50",
                include_str!("fixtures/claude--v2358-ask-multi-on-submit-w50.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2358-ask-multi-on-submit-w90",
                include_str!("fixtures/claude--v2358-ask-multi-on-submit-w90.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2358-ask-mixed-q2-multi-w50",
                include_str!("fixtures/claude--v2358-ask-mixed-q2-multi-w50.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2358-ask-mixed-q2-multi-w59",
                include_str!("fixtures/claude--v2358-ask-mixed-q2-multi-w59.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2358-ask-mixed-q2-multi-w90",
                include_str!("fixtures/claude--v2358-ask-mixed-q2-multi-w90.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2358-ask-mixed-q2-multi-on-next-w50",
                include_str!("fixtures/claude--v2358-ask-mixed-q2-multi-on-next-w50.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2358-ask-mixed-q2-multi-on-next-w90",
                include_str!("fixtures/claude--v2358-ask-mixed-q2-multi-on-next-w90.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2358-ask-four-q1-w50",
                include_str!("fixtures/claude--v2358-ask-four-q1-w50.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2358-ask-four-q1-w59",
                include_str!("fixtures/claude--v2358-ask-four-q1-w59.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2358-ask-four-q3-after-two-w50",
                include_str!("fixtures/claude--v2358-ask-four-q3-after-two-w50.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2358-ask-four-q3-after-two-w59",
                include_str!("fixtures/claude--v2358-ask-four-q3-after-two-w59.txt"),
                State(AwaitingInput),
            ),
            (
                "c2.1.358-ask-three-q1-w59",
                include_str!("fixtures/c2.1.358-ask-three-q1-w59.txt"),
                State(AwaitingInput),
            ),
            (
                "c2.1.358-ask-three-review-w50",
                include_str!("fixtures/c2.1.358-ask-three-review-w50.txt"),
                State(AwaitingInput),
            ),
            (
                "c2.1.358-ask-mixed-q2-multi-w59",
                include_str!("fixtures/c2.1.358-ask-mixed-q2-multi-w59.txt"),
                State(AwaitingInput),
            ),
            (
                "c2.1.358-ask-four-q3-after-two-w59",
                include_str!("fixtures/c2.1.358-ask-four-q3-after-two-w59.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2358-permission-bash-w59",
                include_str!("fixtures/claude--v2358-permission-bash-w59.txt"),
                State(AwaitingInput),
            ),
            (
                "c2.1.358-permission-bash-w59",
                include_str!("fixtures/c2.1.358-permission-bash-w59.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2358-plan-approval-w59",
                include_str!("fixtures/claude--v2358-plan-approval-w59.txt"),
                State(AwaitingInput),
            ),
            (
                "c2.1.358-plan-approval-w59",
                include_str!("fixtures/c2.1.358-plan-approval-w59.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--suggestion",
                include_str!("fixtures/claude--suggestion.txt"),
                State(Idle),
            ),
            (
                "claude--suggestion-typed",
                include_str!("fixtures/claude--suggestion-typed.txt"),
                State(Idle),
            ),
            (
                "v03-ready",
                include_str!("fixtures/v03-ready.txt"),
                State(Idle),
            ),
            (
                "v03-ready-quoting-question-footer--synthesized",
                include_str!("fixtures/v03-ready-quoting-question-footer--synthesized.txt"),
                State(Idle),
            ),
            (
                "v11-turn1-end",
                include_str!("fixtures/v11-turn1-end.txt"),
                State(Idle),
            ),
            (
                "c11-turn1-end",
                include_str!("fixtures/c11-turn1-end.txt"),
                State(Idle),
            ),
            (
                "v26-deny",
                include_str!("fixtures/v26-deny.txt"),
                State(Idle),
            ),
            ("c24-esc", include_str!("fixtures/c24-esc.txt"), State(Idle)),
            (
                "c130-ask-esc",
                include_str!("fixtures/c130-ask-esc.txt"),
                State(Idle),
            ),
            (
                "p98-compacted",
                include_str!("fixtures/p98-compacted.txt"),
                State(Idle),
            ),
            (
                "claude--fresh-idle",
                include_str!("fixtures/claude--fresh-idle.txt"),
                State(Idle),
            ),
            (
                "claude--done",
                include_str!("fixtures/claude--done.txt"),
                State(Idle),
            ),
            (
                "claude--idle-background-shell",
                include_str!("fixtures/claude--idle-background-shell.txt"),
                State(Idle),
            ),
            (
                "claude--v2301-done-shell-running--w100",
                include_str!("fixtures/claude--v2301-done-shell-running--w100.txt"),
                State(Idle),
            ),
            (
                "v71-agents-running",
                include_str!("fixtures/v71-agents-running.txt"),
                State(Working),
            ),
            (
                "v81-bang-out",
                include_str!("fixtures/v81-bang-out.txt"),
                State(Working),
            ),
            (
                "v54-plan-feedback-sent",
                include_str!("fixtures/v54-plan-feedback-sent.txt"),
                Verdict::HooksRunning,
            ),
            (
                "c80-bang-out",
                include_str!("fixtures/c80-bang-out.txt"),
                Verdict::HooksRunning,
            ),
            (
                "claude--working",
                include_str!("fixtures/claude--working.txt"),
                State(Working),
            ),
            (
                "claude--working-esc-to-interrupt",
                include_str!("fixtures/claude--working-esc-to-interrupt.txt"),
                State(Working),
            ),
            (
                "claude--v2301-spinner-no-timer--w100",
                include_str!("fixtures/claude--v2301-spinner-no-timer--w100.txt"),
                State(Working),
            ),
            (
                "claude--v2301-working-quiet--w100",
                include_str!("fixtures/claude--v2301-working-quiet--w100.txt"),
                State(Working),
            ),
            (
                "claude--v2302-working-agents-panel--w119",
                include_str!("fixtures/claude--v2302-working-agents-panel--w119.txt"),
                State(Working),
            ),
            (
                "claude--v2316-task-subject-spinner",
                include_str!("fixtures/claude--v2316-task-subject-spinner.txt"),
                State(Working),
            ),
            (
                "v01-start",
                include_str!("fixtures/v01-start.txt"),
                State(AwaitingInput),
            ),
            (
                "v21-perm-bash",
                include_str!("fixtures/v21-perm-bash.txt"),
                State(AwaitingInput),
            ),
            (
                "c23-perm-bash",
                include_str!("fixtures/c23-perm-bash.txt"),
                State(AwaitingInput),
            ),
            (
                "c52-edit-perm",
                include_str!("fixtures/c52-edit-perm.txt"),
                State(AwaitingInput),
            ),
            (
                "v31-ask-q1",
                include_str!("fixtures/v31-ask-q1.txt"),
                State(AwaitingInput),
            ),
            (
                "c31-ask-q1",
                include_str!("fixtures/c31-ask-q1.txt"),
                State(AwaitingInput),
            ),
            (
                "v42-ask-review",
                include_str!("fixtures/v42-ask-review.txt"),
                State(AwaitingInput),
            ),
            (
                "v42-ask-review-cursor-on-cancel--synthesized",
                include_str!("fixtures/v42-ask-review-cursor-on-cancel--synthesized.txt"),
                State(AwaitingInput),
            ),
            (
                "v42-ask-review-session-rule--synthesized",
                include_str!("fixtures/v42-ask-review-session-rule--synthesized.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2330-ask-review-w54",
                include_str!("fixtures/claude--v2330-ask-review-w54.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2330-ask-review-w120",
                include_str!("fixtures/claude--v2330-ask-review-w120.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2330-ask-review-gutter-w54--synthesized",
                include_str!("fixtures/claude--v2330-ask-review-gutter-w54--synthesized.txt"),
                State(AwaitingInput),
            ),
            (
                "v42-ask-review-w40-bar-wrapped",
                include_str!("fixtures/v42-ask-review-w40-bar-wrapped--synthesized.txt"),
                State(AwaitingInput),
            ),
            (
                "v42-ask-review-w40-bar-scrolled",
                include_str!("fixtures/v42-ask-review-w40-bar-scrolled--synthesized.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2330-review-quoted-with-bar--synthesized",
                include_str!("fixtures/claude--v2330-review-quoted-with-bar--synthesized.txt"),
                State(Idle),
            ),
            (
                "claude--v2330-review-under-quoted-ready--synthesized",
                include_str!("fixtures/claude--v2330-review-under-quoted-ready--synthesized.txt"),
                State(AwaitingInput),
            ),
            (
                "v03-ready-quoting-review--synthesized",
                include_str!("fixtures/v03-ready-quoting-review--synthesized.txt"),
                State(Idle),
            ),
            (
                "v03-ready-draft-under-review-quote--synthesized",
                include_str!("fixtures/v03-ready-draft-under-review-quote--synthesized.txt"),
                State(Idle),
            ),
            (
                "v03-ready-draft-submit-under-review-quote--synthesized",
                include_str!("fixtures/v03-ready-draft-submit-under-review-quote--synthesized.txt"),
                State(Idle),
            ),
            (
                "v51-plan-dialog",
                include_str!("fixtures/v51-plan-dialog.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--permission-bash",
                include_str!("fixtures/claude--permission-bash.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--trust-prompt",
                include_str!("fixtures/claude--trust-prompt.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--mcp-server-prompt",
                include_str!("fixtures/claude--mcp-server-prompt.txt"),
                State(AwaitingInput),
            ),
            (
                "v330-auto-mode",
                include_str!("fixtures/v330-auto-mode.txt"),
                State(AwaitingInput),
            ),
            (
                "v330-auto-mode-down",
                include_str!("fixtures/v330-auto-mode-down.txt"),
                State(AwaitingInput),
            ),
            (
                "v330-auto-mode-w60",
                include_str!("fixtures/v330-auto-mode-w60.txt"),
                State(AwaitingInput),
            ),
            (
                "v330-mcp-servers",
                include_str!("fixtures/v330-mcp-servers.txt"),
                State(AwaitingInput),
            ),
            (
                "v330-mcp-servers-down",
                include_str!("fixtures/v330-mcp-servers-down.txt"),
                State(AwaitingInput),
            ),
            (
                "v330-mcp-servers-toggled",
                include_str!("fixtures/v330-mcp-servers-toggled.txt"),
                State(AwaitingInput),
            ),
            (
                "v330-mcp-servers-on-enable",
                include_str!("fixtures/v330-mcp-servers-on-enable.txt"),
                State(AwaitingInput),
            ),
            (
                "v330-mcp-servers-w60",
                include_str!("fixtures/v330-mcp-servers-w60.txt"),
                State(AwaitingInput),
            ),
            (
                "v330-mcp-servers-6-synthesized",
                include_str!("fixtures/v330-mcp-servers-6-synthesized.txt"),
                State(AwaitingInput),
            ),
            (
                "v330-auto-mode-hint-synthesized",
                include_str!("fixtures/v330-auto-mode-hint-synthesized.txt"),
                State(AwaitingInput),
            ),
            ("v95-rewind", include_str!("fixtures/v95-rewind.txt"), Keep),
            ("v96-ctrl-o", include_str!("fixtures/v96-ctrl-o.txt"), Keep),
            (
                "v140-model-picker",
                include_str!("fixtures/v140-model-picker.txt"),
                Keep,
            ),
            ("v141-btw", include_str!("fixtures/v141-btw.txt"), Keep),
            (
                "v152-learn-more",
                include_str!("fixtures/v152-learn-more.txt"),
                Keep,
            ),
            (
                "v2319-heads-up-one-moment",
                include_str!("fixtures/v2319-heads-up-one-moment.txt"),
                Keep,
            ),
            (
                "claude--v2358-heads-up-offer-inline-59x43",
                include_str!("fixtures/claude--v2358-heads-up-offer-inline-59x43.txt"),
                Keep,
            ),
            (
                "claude--v2358-heads-up-you-should-know-fullscreen-59x43",
                include_str!(
                    "fixtures/claude--v2358-heads-up-you-should-know-fullscreen-59x43.txt"
                ),
                Keep,
            ),
            (
                "claude--v2358-heads-up-explanation-inline-59x43",
                include_str!("fixtures/claude--v2358-heads-up-explanation-inline-59x43.txt"),
                Keep,
            ),
            (
                "claude--v2358-heads-up-one-moment-inline-59x43",
                include_str!("fixtures/claude--v2358-heads-up-one-moment-inline-59x43.txt"),
                State(Idle),
            ),
            (
                "claude--v2358-heads-up-dismissed-inline-59x43",
                include_str!("fixtures/claude--v2358-heads-up-dismissed-inline-59x43.txt"),
                Keep,
            ),
            (
                "claude--v2358-heads-up-dismissed-inline-40x43",
                include_str!("fixtures/claude--v2358-heads-up-dismissed-inline-40x43.txt"),
                Keep,
            ),
            (
                "claude--v2358-heads-up-explanation-fullscreen-60x20-clipped",
                include_str!(
                    "fixtures/claude--v2358-heads-up-explanation-fullscreen-60x20-clipped.txt"
                ),
                Keep,
            ),
            (
                "claude--v2358-heads-up-offer-effort-row-59",
                include_str!("fixtures/claude--v2358-heads-up-offer-effort-row-59.txt"),
                State(Working),
            ),
            (
                "claude--v2358-heads-up-offer-draft-row-59",
                include_str!("fixtures/claude--v2358-heads-up-offer-draft-row-59.txt"),
                Keep,
            ),
            (
                "claude--v2358-heads-up-offer-under-mod-row-59",
                include_str!("fixtures/claude--v2358-heads-up-offer-under-mod-row-59.txt"),
                Keep,
            ),
            (
                "claude--v2358-heads-up-offer-over-mod-row-59",
                include_str!("fixtures/claude--v2358-heads-up-offer-over-mod-row-59.txt"),
                State(Idle),
            ),
            (
                "claude--v2358-heads-up-quoted-in-code-block-59",
                include_str!("fixtures/claude--v2358-heads-up-quoted-in-code-block-59.txt"),
                State(Idle),
            ),
            (
                "v2319-heads-up-explained",
                include_str!("fixtures/v2319-heads-up-explained.txt"),
                Keep,
            ),
            (
                "v2319-heads-up-dismissed",
                include_str!("fixtures/v2319-heads-up-dismissed.txt"),
                Keep,
            ),
            (
                "v2319-heads-up-quoted-synthesized",
                include_str!("fixtures/v2319-heads-up-quoted-synthesized.txt"),
                State(Idle),
            ),
            (
                "claude--v2330-heads-up-offer-60x20-clipped",
                include_str!("fixtures/claude--v2330-heads-up-offer-60x20-clipped.txt"),
                Keep,
            ),
            (
                "claude--v2330-heads-up-offer-40x16-clipped",
                include_str!("fixtures/claude--v2330-heads-up-offer-40x16-clipped.txt"),
                Keep,
            ),
            (
                "claude--v2330-heads-up-offer-60x20-after-ctrlx-tab",
                include_str!("fixtures/claude--v2330-heads-up-offer-60x20-after-ctrlx-tab.txt"),
                Keep,
            ),
            (
                "claude--v2330-heads-up-explanation-lazy-60x20-clipped-top",
                include_str!(
                    "fixtures/claude--v2330-heads-up-explanation-lazy-60x20-clipped-top.txt"
                ),
                Keep,
            ),
            (
                "claude--v2330-heads-up-explanation-60x20-clipped",
                include_str!("fixtures/claude--v2330-heads-up-explanation-60x20-clipped.txt"),
                Keep,
            ),
            (
                "claude--v2330-heads-up-explanation-short-100x20-focused",
                include_str!(
                    "fixtures/claude--v2330-heads-up-explanation-short-100x20-focused.txt"
                ),
                Keep,
            ),
            (
                "claude--v2330-heads-up-explanation-scrolled-40x16",
                include_str!("fixtures/claude--v2330-heads-up-explanation-scrolled-40x16.txt"),
                Keep,
            ),
            (
                "claude--v2330-heads-up-offer-60x20-clipped-digit1-unfocused",
                include_str!(
                    "fixtures/claude--v2330-heads-up-offer-60x20-clipped-digit1-unfocused.txt"
                ),
                Keep,
            ),
            (
                "claude--v2330-heads-up-agent-view-60x20-with-offer",
                include_str!("fixtures/claude--v2330-heads-up-agent-view-60x20-with-offer.txt"),
                Keep,
            ),
            (
                "claude--v2330-heads-up-offer-inline-60x40-idle",
                include_str!("fixtures/claude--v2330-heads-up-offer-inline-60x40-idle.txt"),
                Keep,
            ),
            (
                "claude--v2330-heads-up-offer-60x40-fullscreen",
                include_str!("fixtures/claude--v2330-heads-up-offer-60x40-fullscreen.txt"),
                State(Working),
            ),
            (
                "claude--menu-model-picker",
                include_str!("fixtures/claude--menu-model-picker.txt"),
                Keep,
            ),
            (
                "claude--v2.1.329-model-picker",
                include_str!("fixtures/claude--v2.1.329-model-picker.txt"),
                Keep,
            ),
            (
                "claude--v2.1.329-model-picker-on-sonnet",
                include_str!("fixtures/claude--v2.1.329-model-picker-on-sonnet.txt"),
                Keep,
            ),
            (
                "claude--v2.1.329-model-picker-after-session-switch",
                include_str!("fixtures/claude--v2.1.329-model-picker-after-session-switch.txt"),
                Keep,
            ),
            (
                "claude--v2.1.329-model-picker-effort-left",
                include_str!("fixtures/claude--v2.1.329-model-picker-effort-left.txt"),
                Keep,
            ),
            (
                "claude--v2.1.329-model-picker-effort-right",
                include_str!("fixtures/claude--v2.1.329-model-picker-effort-right.txt"),
                Keep,
            ),
            (
                "claude--v2.1.329-model-picker-before-esc",
                include_str!("fixtures/claude--v2.1.329-model-picker-before-esc.txt"),
                Keep,
            ),
            (
                "claude--v2.1.329-model-switch-dialog-go-back",
                include_str!("fixtures/claude--v2.1.329-model-switch-dialog-go-back.txt"),
                Keep,
            ),
            (
                "claude--v2.1.329-model-picker-more-models",
                include_str!("fixtures/claude--v2.1.329-model-picker-more-models.txt"),
                Verdict::NoMatch,
            ),
            (
                "claude--v2.1.329-model-picker-more-models-right",
                include_str!("fixtures/claude--v2.1.329-model-picker-more-models-right.txt"),
                Verdict::NoMatch,
            ),
            (
                "claude--v2.1.329-model-typed-during-turn-0.7s",
                include_str!("fixtures/claude--v2.1.329-model-typed-during-turn-0.7s.txt"),
                Keep,
            ),
            (
                "claude--v2.1.329-model-typed-during-turn-2.7s",
                include_str!("fixtures/claude--v2.1.329-model-typed-during-turn-2.7s.txt"),
                Keep,
            ),
            (
                "claude--v2.1.329-model-switch-dialog",
                include_str!("fixtures/claude--v2.1.329-model-switch-dialog.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2.1.329-model-esc",
                include_str!("fixtures/claude--v2.1.329-model-esc.txt"),
                State(Idle),
            ),
            (
                "claude--v2.1.329-model-more-models-esc",
                include_str!("fixtures/claude--v2.1.329-model-more-models-esc.txt"),
                State(Idle),
            ),
            (
                "claude--v2.1.329-model-session-only-switch",
                include_str!("fixtures/claude--v2.1.329-model-session-only-switch.txt"),
                State(Idle),
            ),
            (
                "claude--v2.1.329-model-s-on-current",
                include_str!("fixtures/claude--v2.1.329-model-s-on-current.txt"),
                State(Idle),
            ),
            (
                "claude--v2.1.329-model-switch-dialog-yes",
                include_str!("fixtures/claude--v2.1.329-model-switch-dialog-yes.txt"),
                State(Idle),
            ),
            (
                "claude--v2.1.329-model-effort-left-s",
                include_str!("fixtures/claude--v2.1.329-model-effort-left-s.txt"),
                State(Idle),
            ),
            (
                "claude--v2.1.329-model-effort-right-s",
                include_str!("fixtures/claude--v2.1.329-model-effort-right-s.txt"),
                State(Idle),
            ),
            (
                "claude--v2.1.329-effort-status",
                include_str!("fixtures/claude--v2.1.329-effort-status.txt"),
                State(Idle),
            ),
            (
                "claude--v2.1.329-model-typed-during-turn-esc",
                include_str!("fixtures/claude--v2.1.329-model-typed-during-turn-esc.txt"),
                State(Idle),
            ),
            (
                "claude--v2.1.329-model-during-turn-1s",
                include_str!("fixtures/claude--v2.1.329-model-during-turn-1s.txt"),
                State(Working),
            ),
            (
                "claude--v2.1.329-model-during-turn-3s",
                include_str!("fixtures/claude--v2.1.329-model-during-turn-3s.txt"),
                State(Working),
            ),
            (
                "claude--v2302-turn-ending-stop-hooks--w119",
                include_str!("fixtures/claude--v2302-turn-ending-stop-hooks--w119.txt"),
                Verdict::HooksRunning,
            ),
            (
                "v2322-ask-vim-first-option-w120",
                include_str!("fixtures/v2322-ask-vim-first-option-w120.txt"),
                State(AwaitingInput),
            ),
            (
                "v2322-ask-vim-insert-w120",
                include_str!("fixtures/v2322-ask-vim-insert-w120.txt"),
                State(AwaitingInput),
            ),
            (
                "v2322-ask-vim-insert-typed-w120",
                include_str!("fixtures/v2322-ask-vim-insert-typed-w120.txt"),
                State(AwaitingInput),
            ),
            (
                "v2322-ask-vim-normal-w120",
                include_str!("fixtures/v2322-ask-vim-normal-w120.txt"),
                State(AwaitingInput),
            ),
            (
                "v2322-ask-vim-cancelled-idle-w120",
                include_str!("fixtures/v2322-ask-vim-cancelled-idle-w120.txt"),
                State(Idle),
            ),
            (
                "claude--v2330-file-panel-ask-w147x82",
                include_str!("fixtures/claude--v2330-file-panel-ask-w147x82.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2330-ask-review-tasks",
                include_str!("fixtures/claude--v2330-ask-review-tasks.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2330-ask-review-tasks-file-panel",
                include_str!("fixtures/claude--v2330-ask-review-tasks-file-panel.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2330-ask-multi-q1-tasks",
                include_str!("fixtures/claude--v2330-ask-multi-q1-tasks.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--v2330-ask-multi-q1-tasks-file-panel",
                include_str!("fixtures/claude--v2330-ask-multi-q1-tasks-file-panel.txt"),
                State(AwaitingInput),
            ),
            (
                "claude--synthesized-file-panel-working",
                include_str!("fixtures/claude--synthesized-file-panel-working.txt"),
                State(Working),
            ),
            (
                "claude--synthesized-file-panel-idle",
                include_str!("fixtures/claude--synthesized-file-panel-idle.txt"),
                State(Idle),
            ),
            (
                "claude--v2330-background-after-second-left",
                include_str!("fixtures/claude--v2330-background-after-second-left.txt"),
                Keep,
            ),
            (
                "claude--v2330-background-left-while-working",
                include_str!("fixtures/claude--v2330-background-left-while-working.txt"),
                Keep,
            ),
            (
                "v168-agent-view-left-background",
                include_str!("fixtures/v168-agent-view-left-background.txt"),
                Keep,
            ),
            (
                "claude--v2330-rewind-confirm",
                include_str!("fixtures/claude--v2330-rewind-confirm.txt"),
                Keep,
            ),
            (
                "claude--v2330-transcript-overlay-shortcuts",
                include_str!("fixtures/claude--v2330-transcript-overlay-shortcuts.txt"),
                Keep,
            ),
            (
                "claude--v2330-transcript-overlay-search",
                include_str!("fixtures/claude--v2330-transcript-overlay-search.txt"),
                Keep,
            ),
            (
                "claude--v2330-btw-pending",
                include_str!("fixtures/claude--v2330-btw-pending.txt"),
                Keep,
            ),
            (
                "claude--v2330-rewind-picker",
                include_str!("fixtures/claude--v2330-rewind-picker.txt"),
                Keep,
            ),
            (
                "claude--v2330-transcript-overlay",
                include_str!("fixtures/claude--v2330-transcript-overlay.txt"),
                Keep,
            ),
            (
                "claude--v2330-transcript-overlay-search-match",
                include_str!("fixtures/claude--v2330-transcript-overlay-search-match.txt"),
                Keep,
            ),
            (
                "claude--v2330-model-picker",
                include_str!("fixtures/claude--v2330-model-picker.txt"),
                Keep,
            ),
            (
                "claude--v2330-model-picker-down",
                include_str!("fixtures/claude--v2330-model-picker-down.txt"),
                Keep,
            ),
            (
                "claude--v2330-btw-answer",
                include_str!("fixtures/claude--v2330-btw-answer.txt"),
                Keep,
            ),
            (
                "claude--v2330-manual-mode-bg-shell",
                include_str!("fixtures/claude--v2330-manual-mode-bg-shell.txt"),
                State(Idle),
            ),
            (
                "claude--v2330-default-mode-setting-bg-shell",
                include_str!("fixtures/claude--v2330-default-mode-setting-bg-shell.txt"),
                State(Idle),
            ),
            (
                "claude--v2330-manual-mode-bg-shell-and-agent",
                include_str!("fixtures/claude--v2330-manual-mode-bg-shell-and-agent.txt"),
                State(Idle),
            ),
            (
                "claude--v2.1.150-default-mode-bg-shell",
                include_str!("fixtures/claude--v2.1.150-default-mode-bg-shell.txt"),
                State(Idle),
            ),
            (
                "claude--v2.1.330-default-mode-bg-shell-and-monitor",
                include_str!("fixtures/claude--v2.1.330-default-mode-bg-shell-and-monitor.txt"),
                State(Idle),
            ),
            (
                "claude--v2.1.330-slow-first-token-5s",
                include_str!("fixtures/claude--v2.1.330-slow-first-token-5s.txt"),
                State(Working),
            ),
            (
                "claude--v2.1.330-subagent-running-past-1m",
                include_str!("fixtures/claude--v2.1.330-subagent-running-past-1m.txt"),
                State(Idle),
            ),
            (
                "claude--v2.1.330-subagent-running-past-2m",
                include_str!("fixtures/claude--v2.1.330-subagent-running-past-2m.txt"),
                State(Idle),
            ),
            (
                "v175-main-heads-up-panel-keys",
                include_str!("fixtures/v175-main-heads-up-panel-keys.txt"),
                Keep,
            ),
            (
                "v176-main-heads-up-box-keys",
                include_str!("fixtures/v176-main-heads-up-box-keys.txt"),
                Keep,
            ),
            (
                "v177-main-heads-up-expanded",
                include_str!("fixtures/v177-main-heads-up-expanded.txt"),
                Keep,
            ),
            (
                "v152-heads-up-collapsed",
                include_str!("fixtures/v152-heads-up-collapsed.txt"),
                Keep,
            ),
            (
                "v2319-heads-up-dismissed-w60",
                include_str!("fixtures/v2319-heads-up-dismissed-w60.txt"),
                Keep,
            ),
            (
                "v2319-heads-up-dismissed-w120",
                include_str!("fixtures/v2319-heads-up-dismissed-w120.txt"),
                Keep,
            ),
            (
                "v2319-heads-up-explained-dismissed",
                include_str!("fixtures/v2319-heads-up-explained-dismissed.txt"),
                Keep,
            ),
            (
                "v174-agent-view-heads-up-builtin",
                include_str!("fixtures/v174-agent-view-heads-up-builtin.txt"),
                State(Working),
            ),
            (
                "v178-agent-view-heads-up-expanded",
                include_str!("fixtures/v178-agent-view-heads-up-expanded.txt"),
                State(Working),
            ),
        ];
        let mut wrong = Vec::new();
        for (name, text, expected) in cases {
            let screen = screen_from(text);
            let reading = read_claude(&screen);
            if reading.verdict != expected {
                let explanation = rules_for(&agent_registry::default_agent()).explain(&screen);
                let hits: Vec<String> = explanation
                    .rules
                    .iter()
                    .filter(|trace| trace.matched || trace.vetoed_by.is_some())
                    .map(|trace| {
                        format!(
                            "  {} [{}] matched {} vetoed by {:?}: {}",
                            trace.name,
                            trace.priority,
                            trace.matched,
                            trace.vetoed_by,
                            trace.preview
                        )
                    })
                    .collect();
                wrong.push(format!(
                    "{name}: wanted {expected:?}, got {:?} by rule {:?}\n{}",
                    reading.verdict,
                    reading.rule,
                    hits.join("\n")
                ));
            }
        }
        assert!(
            wrong.is_empty(),
            "captures read the wrong state:\n{}",
            wrong.join("\n")
        );
    }

    /// `above` over an idle 60-column input box.
    fn over_idle_box(above: &[&str]) -> String {
        let rule = "─".repeat(60);
        let mut lines = above.to_vec();
        lines.extend([
            rule.as_str(),
            "❯ ",
            rule.as_str(),
            "  ⏵⏵ auto mode on (shift+tab to cycle)",
        ]);
        capture(&lines)
    }

    #[test]
    fn an_indented_notice_holds_the_status_by_its_choice_row() {
        let toggle = format!("{}[-]", " ".repeat(56));
        let narrow = format!("{}[-]", " ".repeat(36));
        let offer = over_idle_box(&[
            toggle.as_str(),
            "  Heads up · A note says the drive gets wiped.",
            "  1: Learn more   2: Knew this already   0: Dismiss",
            "                 ● high · /effort",
        ]);
        let stacked = over_idle_box(&[
            narrow.as_str(),
            "  Heads up · A note.",
            "  1: Learn more",
            "  2: Knew this already",
            "  0: Dismiss",
        ]);
        for held in [offer, stacked] {
            let reading = read_claude(&screen_from(&held));
            assert_eq!(reading.verdict, Verdict::Keep, "{held}");
            assert_eq!(reading.rule.as_deref(), Some("overlay_heads_up_indented"));
        }
        for last in [
            "  Dismissed.",
            "  Heads up · the job runs nightly",
            "  One moment…",
        ] {
            let reply = over_idle_box(&["● The job's notes.", "", last]);
            assert_eq!(
                read_claude(&screen_from(&reply)).verdict,
                Verdict::State(ScreenState::Idle),
                "{last}"
            );
        }
    }

    #[test]
    fn a_turn_without_a_timer_is_working() {
        let capture = include_str!("fixtures/v71-agents-running.txt");
        assert!(capture.contains("· Cooking… (21s · ↓ 1.1k tokens)"));
        let text = capture.replace("· Cooking… (21s · ↓ 1.1k tokens)", "✶ Cooking…");
        let reading = read_claude(&screen_from(&text));
        assert_eq!(reading.verdict, Verdict::State(ScreenState::Working));
        assert_eq!(reading.rule.as_deref(), Some("turn_spinner"));
        assert!(!reading.from_title);
    }

    #[test]
    fn spinner_examples_and_non_examples() {
        let spinner = line_rule("turn_spinner");
        let spinners = [
            "· Cooking… (21s · ↓ 1.1k tokens)",
            "✽ Crafting… (4s · ↓ 215 tokens · thinking with high effort)",
            "· Onioning… (running PostToolUse hooks… 4/5 · 22s · ↓ 1.0k tokens · thought for 1s)",
            "· Deciphering… · tool use (running Stop hooks… 5/6 · 5s · ↓ 236 tokens · thought for 1s)",
            "✶ Wibbling… ",
            "✢ Puzzling… (3m 3s · ↓ 9.2k tokens)",
            "* Wibbling… (4s · ↓ 304 tokens)",
            "✳ Cooking… (3s · ↓ 120 tokens)",
            "· Cooking… (21s · ↓ 1.1k tokens · thinking with hi…",
            "✻ Brewing… (3s · ↓",
        ];
        for line in spinners {
            assert!(spinner.is_match(line), "read as no spinner: {line:?}");
        }
        let others = [
            "✻ Baked for 22s · done 5:13 PM",
            "● Running 1 shell command…",
            "  Running 1 shell command…",
            "* Loading the config…",
            "❯ Cooking… now",
            "",
        ];
        for line in others {
            assert!(!spinner.is_match(line), "read as a spinner: {line:?}");
        }
    }

    #[test]
    fn hooks_running_examples() {
        let hooks = line_rule("turn_hooks_running");
        let running = [
            "· Onioning… (running PostToolUse hooks… 4/5 · 22s · ↓ 1.0k tokens · thought for 1s)",
            "· Deciphering… · tool use (running Stop hooks… 5/6 · 5s · ↓ 236 tokens · thought for 1s)",
        ];
        for line in running {
            assert!(hooks.is_match(line), "read as no running hooks: {line:?}");
        }
        let others = ["· Cooking… (21s · ↓ 1.1k tokens)", "✶ Wibbling… "];
        for line in others {
            assert!(!hooks.is_match(line), "read as running hooks: {line:?}");
        }
    }

    /// The index of a capture's box prompt row: the last row that starts with
    /// the prompt glyph.
    fn prompt_row<S: AsRef<str>>(lines: &[S]) -> usize {
        lines
            .iter()
            .rposition(|line| line.as_ref().trim_start().starts_with('❯'))
            .expect("the capture's prompt row")
    }

    /// A capture with `rows` inserted above the box's top rule.
    fn with_rows_above_the_box(capture: &str, rows: &[&str]) -> String {
        let lines: Vec<&str> = capture.lines().collect();
        let prompt = prompt_row(&lines);
        let top = lines[..prompt]
            .iter()
            .rposition(|line| line.trim_start().starts_with('─'))
            .expect("the box's top rule");
        let mut built: Vec<&str> = lines[..top].to_vec();
        built.extend_from_slice(rows);
        built.extend_from_slice(&lines[top..]);
        built.join("\r\n")
    }

    /// A capture whose box row reads the bash-mode prompt.
    fn with_bash_prompt(capture: &str) -> String {
        let mut lines: Vec<String> = capture.lines().map(str::to_owned).collect();
        let prompt = prompt_row(&lines);
        lines[prompt] = "! ".to_owned();
        lines.join("\r\n")
    }

    #[test]
    fn reply_prose_is_not_a_dialog() {
        let frame = with_rows_above_the_box(
            include_str!("fixtures/v03-ready.txt"),
            &[
                "● I've drafted the change. Would you like to proceed?",
                "Ready to submit your answers?",
            ],
        );
        let reading = read_claude(&screen_from(&frame));
        assert_eq!(reading.verdict, Verdict::State(ScreenState::Idle));
        assert_eq!(reading.rule.as_deref(), Some("idle_prompt_box"));
    }

    /// `capture` with `rows` drawn above its effort indicator, where Claude
    /// draws the transcript's last rows.
    fn with_rows_above_the_effort_row(capture: &str, rows: &[&str]) -> String {
        let lines: Vec<&str> = capture.lines().collect();
        let effort = lines
            .iter()
            .rposition(|line| line.trim_end().ends_with("· /effort"))
            .expect("the effort row");
        let mut built: Vec<&str> = lines[..effort].to_vec();
        built.extend_from_slice(rows);
        built.extend_from_slice(&lines[effort..]);
        built.join("\r\n")
    }

    /// A fresh Esc interrupt reads as the turn's end in the main view, under
    /// the effort indicator and a task panel, and in a subagent's view.
    #[test]
    fn a_fresh_interrupt_row_reads_as_the_interrupt() {
        for (name, capture) in [
            ("v26-deny", include_str!("fixtures/v26-deny.txt")),
            (
                "v163-agent-view-esc-interrupted",
                include_str!("fixtures/v163-agent-view-esc-interrupted.txt"),
            ),
        ] {
            assert!(
                capture.contains("Interrupted ·"),
                "{name} holds the interrupt row"
            );
            let reading = read_claude(&screen_from(capture));
            assert_eq!(reading.rule.as_deref(), Some("idle_interrupted"), "{name}");
        }
        let ready = include_str!("fixtures/v03-ready.txt");
        for rows in [
            &[INTERRUPT, "", "✻ Worked for 12s"][..],
            &[
                INTERRUPT,
                "",
                "✻ Worked for 11s",
                "",
                "  2 tasks (0 done, 2 open)",
                "  ◻ check div",
                "  ◻ write docs",
            ][..],
            &[
                INTERRUPT,
                "",
                "  1/2 tasks done",
                "  ✔ check div",
                "  ◻ write docs",
            ][..],
        ] {
            let reading = read_claude(&screen_from(&with_rows_above_the_effort_row(ready, rows)));
            assert_eq!(
                reading.rule.as_deref(),
                Some("idle_interrupted"),
                "{rows:?}"
            );
        }
    }

    /// An interrupt row with a later turn's rows under it, a subagent's
    /// message or a finished background command, is not the screen's end.
    #[test]
    fn an_interrupt_row_above_a_later_turn_does_not_read_as_the_interrupt() {
        let capture = include_str!("fixtures/v81-bang-out.txt");
        assert!(
            capture.contains("Interrupted ·"),
            "v81 holds the interrupt row"
        );
        let reading = read_claude(&screen_from(capture));
        assert_ne!(reading.rule.as_deref(), Some("idle_interrupted"));
        let ready = include_str!("fixtures/v03-ready.txt");
        let rows = [INTERRUPT, "", "● Background command \"x\" completed"];
        let reading = read_claude(&screen_from(&with_rows_above_the_effort_row(ready, &rows)));
        assert_eq!(reading.rule.as_deref(), Some("idle_prompt_box"));
    }

    /// An interrupt row with a prompt echo under it belongs to an earlier
    /// turn: the screen reads the idle box.
    #[test]
    fn a_stale_interrupt_row_reads_the_idle_box() {
        let ready = include_str!("fixtures/v03-ready.txt");
        let rows = [INTERRUPT, "", "❯ next task"];
        let reading = read_claude(&screen_from(&with_rows_above_the_effort_row(ready, &rows)));
        assert_eq!(reading.verdict, Verdict::State(ScreenState::Idle));
        assert_eq!(reading.rule.as_deref(), Some("idle_prompt_box"));
    }

    /// The interrupt row Claude draws under an interrupted turn.
    const INTERRUPT: &str = "  ⎿  Interrupted · What should Claude do instead?";

    #[test]
    fn the_interrupt_matcher_reads_only_rows_below_its_last_hit() {
        let matcher = CompiledMatcher::FollowedOnlyBy {
            hit: Regex::new("^hit").expect("the hit compiles"),
            allowed: vec![
                Regex::new("^ok").expect("an allowed row compiles"),
                Regex::new("fine$").expect("an allowed row compiles"),
            ],
        };
        let cases: [(&[&str], bool); 7] = [
            (&["other", "ok"], false),
            (&["before", "hit", "ok", "also fine"], true),
            (&["hit", "", "   "], true),
            (&["hit"], true),
            (&["hit", "ok", "other"], false),
            (&["hit", "other", "hit", "ok"], true),
            (&["a hit", "ok"], false),
        ];
        for (rows, hits) in cases {
            let lines: Vec<String> = rows.iter().map(|row| (*row).to_owned()).collect();
            assert_eq!(matcher.hits(&lines), hits, "{rows:?}");
        }
    }

    /// A question's footer quoted in a reply above the idle box is
    /// transcript, not a dialog: the box under it is what the screen shows.
    #[test]
    fn a_quoted_question_footer_above_the_idle_box_reads_idle() {
        let capture = include_str!("fixtures/v03-ready-quoting-question-footer--synthesized.txt");
        assert!(
            capture.contains("  Enter to select · ↑/↓ to navigate · Esc to cancel"),
            "the reply quotes the footer"
        );
        let reading = read_claude(&screen_from(capture));
        assert_eq!(reading.verdict, Verdict::State(ScreenState::Idle));
        assert_eq!(reading.rule.as_deref(), Some("idle_prompt_box"));
    }

    /// A bash-mode box draws `!` where the idle box draws `❯`, so the region
    /// must anchor on the `!` row too: a footer quoted above the box is still
    /// transcript, with an older `❯` row higher up.
    #[test]
    fn a_quoted_question_footer_above_a_bash_mode_box_reads_idle() {
        let capture = include_str!("fixtures/v03-bang-quoting-question-footer--synthesized.txt");
        assert!(
            capture.contains("  Enter to select · ↑/↓ to navigate · Esc to cancel"),
            "the reply quotes the footer"
        );
        let lines: Vec<&str> = capture.lines().collect();
        let prompt = lines
            .iter()
            .position(|line| line.trim_start().starts_with('❯'))
            .expect("the transcript holds a ❯ row");
        let footer = lines
            .iter()
            .position(|line| line.contains("Enter to select · ↑/↓ to navigate"))
            .expect("the reply quotes the footer");
        assert!(prompt < footer, "the ❯ row sits above the quoted footer");
        let reading = read_claude(&screen_from(capture));
        assert_eq!(reading.verdict, Verdict::State(ScreenState::Idle));
    }

    /// With the vim editor mode on, the cursor on `Type something` heads the
    /// question's footer with `-- INSERT --` and drops its `Esc to cancel`.
    #[test]
    fn a_question_in_vim_insert_mode_reads_as_a_dialog() {
        let capture = include_str!("fixtures/v2322-ask-vim-insert-w120.txt");
        assert!(
            capture.contains(
                "\n-- INSERT -- · Enter to select · ↑/↓ to navigate · ctrl+g to edit in Notepad\n"
            ),
            "the capture draws the vim footer"
        );
        let reading = read_claude(&screen_from(capture));
        assert_eq!(reading.verdict, Verdict::State(ScreenState::AwaitingInput));
        assert_eq!(reading.rule.as_deref(), Some("dialog_question"));
    }

    /// The `-- INSERT -- ` head the vim editor mode draws on the mode line
    /// changes nothing about the shell it counts.
    #[test]
    fn a_vim_insert_mode_line_with_a_shell_reads_background() {
        let capture = include_str!("fixtures/v2322-vim-bg-shell-insert-w120.txt");
        assert!(
            capture.contains("-- INSERT -- ⏸ manual mode on · 1 shell · ← 3 agents"),
            "the capture heads the mode line with the vim marker"
        );
        assert_eq!(
            read_background_claude(capture).as_deref(),
            Some("background_shell")
        );
    }

    /// The normal mode line counts the shell the same way.
    #[test]
    fn a_vim_normal_mode_line_with_a_shell_reads_background() {
        let capture = include_str!("fixtures/v2322-vim-bg-shell-normal-w120.txt");
        assert!(
            capture.contains("⏸ manual mode on · 1 shell · ← 3 agents"),
            "the capture draws the normal mode line"
        );
        assert_eq!(
            read_background_claude(capture).as_deref(),
            Some("background_shell")
        );
    }

    /// A narrow pane wraps the vim footer, its head row ending at
    /// `Enter to select`: the question still reads as a dialog.
    #[test]
    fn a_vim_question_at_30_columns_reads_as_a_dialog() {
        let capture = include_str!("fixtures/v2322-ask-vim-insert-w30.txt");
        assert!(
            capture.contains("\n-- INSERT -- · Enter to select\n"),
            "the capture's footer row ends at the footer's head"
        );
        let reading = read_claude(&screen_from(capture));
        assert_eq!(reading.verdict, Verdict::State(ScreenState::AwaitingInput));
        assert_eq!(reading.rule.as_deref(), Some("dialog_question"));
    }

    /// At 24 columns the footer's head row ends at `Enter to`, its `select`
    /// starting the wrapped row under it.
    #[test]
    fn a_vim_question_at_24_columns_reads_as_a_dialog() {
        let capture = include_str!("fixtures/v2322-ask-vim-insert-w24.txt");
        assert!(
            capture.contains("\n-- INSERT -- · Enter to\n"),
            "the capture's footer row ends at `Enter to`"
        );
        let reading = read_claude(&screen_from(capture));
        assert_eq!(reading.verdict, Verdict::State(ScreenState::AwaitingInput));
        assert_eq!(reading.rule.as_deref(), Some("dialog_question"));
    }

    /// The normal mode footer wraps the same way at 24 columns and still
    /// reads as a dialog.
    #[test]
    fn a_vim_normal_question_at_24_columns_reads_as_a_dialog() {
        let capture = include_str!("fixtures/v2322-ask-vim-normal-w24.txt");
        assert!(
            capture.contains("\nEnter to select · ↑/↓ to\n"),
            "the capture wraps the footer's head"
        );
        let reading = read_claude(&screen_from(capture));
        assert_eq!(reading.verdict, Verdict::State(ScreenState::AwaitingInput));
        assert_eq!(reading.rule.as_deref(), Some("dialog_question"));
    }

    /// Text typed on the `Type something` row keeps the vim footer, and the
    /// dialog stays up.
    #[test]
    fn a_question_with_typed_text_in_vim_insert_mode_reads_as_a_dialog() {
        let capture = include_str!("fixtures/v2322-ask-vim-insert-typed-w120.txt");
        assert!(capture.contains("❯ 3. x\n"), "the row holds the typed text");
        let reading = read_claude(&screen_from(capture));
        assert_eq!(reading.verdict, Verdict::State(ScreenState::AwaitingInput));
        assert_eq!(reading.rule.as_deref(), Some("dialog_question"));
    }

    /// The idle box's own `-- INSERT --` status line is not a question's
    /// footer: once the dialog is cancelled the screen reads idle.
    #[test]
    fn the_vim_insert_status_line_under_an_idle_box_reads_idle() {
        let capture = include_str!("fixtures/v2322-ask-vim-cancelled-idle-w120.txt");
        assert!(
            capture.contains("  -- INSERT -- ⏵⏵ auto mode on"),
            "the box's status line shows the vim mode"
        );
        let reading = read_claude(&screen_from(capture));
        assert_eq!(reading.verdict, Verdict::State(ScreenState::Idle));
        assert_eq!(reading.rule.as_deref(), Some("idle_prompt_box"));
    }

    /// A real question drawn under a reply that quoted the footer is still
    /// a dialog: the quote above it changes nothing.
    #[test]
    fn a_real_question_under_a_quoted_footer_reads_as_a_dialog() {
        let capture = include_str!("fixtures/c31-ask-q1.txt");
        assert!(
            capture.contains("\n• …"),
            "the capture's dialog follows its bullet"
        );
        let quoted = capture.replacen(
            "\n• …",
            "\n  Enter to select · ↑/↓ to navigate · Esc to cancel\n\n• …",
            1,
        );
        let reading = read_claude(&screen_from(&quoted));
        assert_eq!(reading.verdict, Verdict::State(ScreenState::AwaitingInput));
        assert_eq!(reading.rule.as_deref(), Some("dialog_question"));
    }

    /// The answers review draws no footer, and with its cursor on `2. Cancel`
    /// the `1. Submit answers` row sits above the cursor: still a dialog.
    #[test]
    fn a_question_review_with_its_cursor_on_cancel_reads_as_a_dialog() {
        let capture = include_str!("fixtures/v42-ask-review-cursor-on-cancel--synthesized.txt");
        assert!(capture.contains("❯ 2. Cancel"), "the cursor sits on Cancel");
        let reading = read_claude(&screen_from(capture));
        assert_eq!(reading.verdict, Verdict::State(ScreenState::AwaitingInput));
        assert_eq!(reading.rule.as_deref(), Some("dialog_question_review"));
    }

    /// A review quoted in a reply above the idle box is transcript: the box's
    /// own prompt row vetoes the dialog rule.
    #[test]
    fn a_review_quoted_above_the_box_reads_idle() {
        let capture =
            include_str!("fixtures/claude--v2330-review-quoted-with-bar--synthesized.txt");
        let reading = read_claude(&screen_from(capture));
        assert_eq!(reading.verdict, Verdict::State(ScreenState::Idle));
        assert_eq!(reading.rule.as_deref(), Some("idle_prompt_box"));
    }

    /// A live review, which draws no input box under its options, reads as a
    /// dialog with or without the `Ready to submit your answers?` row.
    #[test]
    fn a_live_review_reads_as_a_dialog() {
        let cases = [
            ("v42", include_str!("fixtures/v42-ask-review.txt")),
            (
                "w54",
                include_str!("fixtures/claude--v2330-ask-review-w54.txt"),
            ),
            (
                "w120",
                include_str!("fixtures/claude--v2330-ask-review-w120.txt"),
            ),
            (
                "gutter",
                include_str!("fixtures/claude--v2330-ask-review-gutter-w54--synthesized.txt"),
            ),
        ];
        for (name, capture) in cases {
            let reading = read_claude(&screen_from(capture));
            assert_eq!(
                reading.verdict,
                Verdict::State(ScreenState::AwaitingInput),
                "{name}"
            );
            assert_eq!(
                reading.rule.as_deref(),
                Some("dialog_question_review"),
                "{name}"
            );
        }
    }

    #[test]
    fn a_long_todo_list_keeps_the_spinner_in_view() {
        let mut rows = vec!["· Cooking… (21s · ↓ 1.1k tokens)".to_owned()];
        for task in 1..=15 {
            rows.push(format!("  ⎿  ◻ task {task}"));
        }
        rows.push("─".repeat(40));
        rows.push("❯ ".to_owned());
        rows.push("─".repeat(40));
        rows.push("  ? for shortcuts".to_owned());
        let reading = read_claude(&screen_from(&rows.join("\r\n")));
        assert_eq!(reading.verdict, Verdict::State(ScreenState::Working));
        assert_eq!(reading.rule.as_deref(), Some("turn_spinner"));
    }

    #[test]
    fn a_bash_mode_box_reads_idle() {
        let frame = with_bash_prompt(include_str!("fixtures/v03-ready.txt"));
        let reading = read_claude(&screen_from(&frame));
        assert_eq!(reading.verdict, Verdict::State(ScreenState::Idle));
        assert_eq!(reading.rule.as_deref(), Some("idle_prompt_box"));
        assert!(!reading.from_title);
    }

    /// The anchor row is the last one starting with either marker: a `!` box
    /// row below an older `❯` prompt starts the region, and without the
    /// second marker the prompt does.
    #[test]
    fn from_last_marked_row_anchors_on_either_marker() {
        let rows = [
            "❯ old".to_string(),
            "quoted".to_string(),
            "! now".to_string(),
            "tail".to_string(),
        ];
        assert_eq!(
            from_last_marked_row(&rows, '❯', Some('!'), 24),
            ["! now".to_string(), "tail".to_string()]
        );
        assert_eq!(from_last_marked_row(&rows, '❯', None, 24), rows);
    }

    #[test]
    fn rules_are_in_priority_order() {
        for pair in claude_table().rules.windows(2) {
            let [above, below] = pair else { continue };
            assert!(
                above.priority >= below.priority,
                "{} ({}) sits above {} ({})",
                above.name,
                above.priority,
                below.name,
                below.priority
            );
        }
    }

    #[test]
    fn every_pattern_compiles() {
        assert_eq!(
            rules_for(&agent_registry::default_agent()).rules.len(),
            claude_table().rules.len(),
            "every rule compiled, none skipped"
        );
        assert_eq!(
            COMPILED_PROMPTS.len(),
            SHELL_PROMPTS.len(),
            "every shell prompt pattern compiled, none skipped"
        );
    }

    #[test]
    fn shell_prompt_examples_and_non_examples() {
        let last_row_is_prompt = |row: &str| {
            let mut screen = Screen::new(80, 5);
            screen.feed(format!("some output\r\n{row}").as_bytes());
            last_row_is_shell_prompt(&screen)
        };
        let prompts = [
            r"PS C:\work>",
            r"PS C:\Users\me\src\rt>",
            r"C:\work>",
            "me@box:~/rt$",
            "root@box:/#",
            "$",
            "#",
        ];
        for row in prompts {
            assert!(last_row_is_prompt(row), "read as no prompt: {row:?}");
        }
        let others = [
            "❯",
            "  ⏵⏵ auto mode on · 1 shell",
            "  ctx:  11%  |  ds: $  17.40  |  Opus 5.5",
            "  ctx:  11%  |  ds: $  17.40  |  12%",
            "· Cooking… (21s · ↓ 1.1k tokens)",
            "",
        ];
        for row in others {
            assert!(!last_row_is_prompt(row), "read as a prompt: {row:?}");
        }
    }

    #[test]
    fn title_rules() {
        let reading = |title: &str| {
            let mut screen = Screen::new(40, 5);
            screen.feed(format!("\x1b]0;{title}\x07").as_bytes());
            read_claude(&screen)
        };
        for working in ["⠋ Fix tests", "◐ Fix tests"] {
            let reading = reading(working);
            assert_eq!(reading.verdict, Verdict::State(ScreenState::Working));
            assert_eq!(reading.rule.as_deref(), Some("title_working"));
            assert!(reading.from_title);
        }
        let idle = reading("✳ Claude Code");
        assert_eq!(idle.verdict, Verdict::State(ScreenState::Idle));
        assert_eq!(idle.rule.as_deref(), Some("title_idle"));
        assert!(idle.from_title);
        let blank = read_claude(&Screen::new(40, 5));
        assert_eq!(
            blank,
            Reading {
                verdict: Verdict::NoMatch,
                rule: None,
                from_title: false
            }
        );
    }

    /// Whether Claude's rules read a working title on a screen titled `title`.
    fn title_reads_working(title: &str) -> bool {
        let mut screen = Screen::new(40, 5);
        screen.feed(format!("\x1b]0;{title}\x07").as_bytes());
        rules_for(&agent_registry::default_agent()).title_reads_working(&screen)
    }

    #[test]
    fn title_reads_working_is_true_only_for_a_working_title() {
        assert!(title_reads_working("◐ Fixing tests"), "a working title");
        assert!(!title_reads_working("✳ Fixing tests"), "the idle title");
        assert!(!title_reads_working("MINGW64:/c"), "a shell's title");
        let untitled = rules_for(&agent_registry::default_agent());
        assert!(
            !untitled.title_reads_working(&Screen::new(40, 5)),
            "no title at all"
        );
    }

    #[test]
    fn a_plugin_without_title_rules_never_reads_a_working_title() {
        let mut screen = Screen::new(40, 5);
        screen.feed("\x1b]0;◐ Fixing tests\x07".as_bytes());
        assert!(
            !compiled(Vec::new()).title_reads_working(&screen),
            "a table with no title rule held a turn"
        );
    }

    /// pwsh writes its prompt as one unbroken string, so a prompt wider than
    /// the pane soft-wraps and the grid's last row holds only its tail.
    #[test]
    fn a_soft_wrapped_powershell_prompt_is_the_shells_prompt() {
        let mut screen = Screen::new(38, 6);
        screen.feed(
            b"[fake-claude] bye\r\n\x1b]133;D;0\x07\x1b]133;A\x07PS X:\\dev\\rustling-tulip.wt\\smoke-0100-b\\.tmp\\drive\\repos\\delve> \x1b]133;B\x07",
        );
        assert_eq!(
            screen.bottom_non_empty_lines(2),
            [
                r"PS X:\dev\rustling-tulip.wt\smoke-0100",
                r"-b\.tmp\drive\repos\delve>"
            ],
            "the prompt wraps onto two rows"
        );
        assert!(
            last_row_is_shell_prompt(&screen),
            "a soft-wrapped pwsh prompt read as no prompt"
        );
    }

    /// Git Bash's default prompt puts `$ ` on a row of its own.
    #[test]
    fn a_git_bash_prompt_with_its_sigil_on_its_own_row_is_the_shells_prompt() {
        let mut screen = Screen::new(80, 8);
        screen.feed(
            b"[fake-claude] bye\r\n\x1b]133;D;0\x07\x1b]7;file://LEFTOS-PC/c\x07\x1b]133;A\x07\x1b[?2004h\x1b[32m\r\nlefto@LEFTOS-PC \x1b[35mUCRT64 \x1b[33m/c\x1b[m\r\n$ \x1b]0;UCRT64:/c\x07",
        );
        assert_eq!(screen.bottom_non_empty_lines(1), ["$"]);
        assert!(
            last_row_is_shell_prompt(&screen),
            "Git Bash's `$` row read as no prompt"
        );
    }

    /// A prompt-looking line above the agent's TUI is not the shell's prompt.
    #[test]
    fn an_agent_tui_under_a_prompt_looking_line_is_not_the_shells_prompt() {
        for above in [r"PS C:\work>", "$", "me@box:~/rt$"] {
            let mut screen = Screen::new(60, 12);
            let rule = "─".repeat(58);
            screen.feed(
                format!(
                    "{above}\r\n{rule}\r\n❯ \r\n{rule}\r\n  ⏵⏵ auto mode on (shift+tab to cycle)"
                )
                .as_bytes(),
            );
            assert!(
                !last_row_is_shell_prompt(&screen),
                "the agent's footer under {above:?} read as a prompt"
            );
        }
    }

    /// Claude draws its statusline, and every footer row under its box,
    /// inside its built-in left spacing (a statusline's `padding` only adds
    /// to it), so a statusline ending in `%`, `$` or `#` is never the shell's
    /// prompt, even as the bottom row with no mode line below it.
    #[test]
    fn a_statusline_ending_in_a_sigil_is_not_the_shells_prompt() {
        let capture = include_str!("fixtures/v03-ready.txt");
        let lines: Vec<&str> = capture.lines().collect();
        let status = prompt_row(&lines) + 2;
        assert!(
            lines[status].starts_with("  sub: 5h"),
            "the capture's statusline row: {:?}",
            lines[status]
        );
        for statusline in [
            "  ctx 12%",
            "  ctx:  12%  |  cost: $",
            "  main #",
            "  %",
            "    ctx 12%",
        ] {
            for keep_footer in [true, false] {
                let mut rows: Vec<&str> = lines[..status].to_vec();
                rows.push(statusline);
                if keep_footer {
                    rows.extend_from_slice(&lines[status + 1..]);
                }
                let screen = screen_from(&rows.join("\r\n"));
                assert!(
                    !last_row_is_shell_prompt(&screen),
                    "the statusline {statusline:?} (footer below: {keep_footer}) read as a prompt"
                );
            }
        }
    }

    /// An agent's run in a shell that marks its prompt and its commands with
    /// OSC 133, ended, with `prompt` (bytes, marks included) after it.
    fn marked_run_then(prompt: &str) -> Vec<u8> {
        format!(
            "\x1b]133;A\x07me@box ~> \x1b]133;B\x07claude\r\n\x1b]133;C\x07[fake-claude] ready (pid: 1)\r\n[fake-claude] bye\r\n\x1b]133;D;0\x07{prompt}"
        )
        .into_bytes()
    }

    /// Prompts no pattern reads, each marked the way its shell marks it:
    /// Nushell's as measured through `ConPTY` (ST-terminated, a right prompt
    /// after `133;P;k=r`), the others with the daemon's own BEL form.
    #[test]
    fn a_prompt_the_shell_marked_with_osc_133_is_the_shells_prompt() {
        let prompts = [
            (
                "nushell",
                "\x1b]133;A;k=i;click_events=1\x1b\\X:\\work> \x1b]133;P;k=r\x1b\\\x1b[41C 11/06/2026 11:01:02 AM\x1b]133;B\x1b\\",
            ),
            ("fish", "\x1b]133;A\x07me@box ~> \x1b]133;B\x07"),
            (
                "starship",
                "\x1b]133;A\x07\r\n~/rt on main\r\n❯ \x1b]133;B\x07",
            ),
            (
                "zsh rprompt",
                "\x1b]133;A\x07box%                       10:32:01\x1b[34G\x1b]133;B\x07",
            ),
            ("pwsh fallback", "\x1b]133;A\x07PS> \x1b]133;B\x07"),
        ];
        for (shell, prompt) in prompts {
            let mut screen = Screen::new(80, 12);
            screen.feed(&marked_run_then(prompt));
            assert!(
                last_row_is_shell_prompt(&screen),
                "{shell}'s marked prompt read as no prompt: {:?}",
                screen.bottom_logical_line()
            );
        }
    }

    /// A command started after the prompt mark: the program runs, whatever
    /// mark came before it.
    #[test]
    fn a_command_started_after_the_prompt_mark_is_not_the_shells_prompt() {
        let mut screen = Screen::new(60, 12);
        let rule = "─".repeat(58);
        screen.feed(
            format!(
                "\x1b]133;A\x07me@box ~> \x1b]133;B\x07claude\r\n\x1b]133;C\x07{rule}\r\n❯ \r\n{rule}\r\n  ⏵⏵ auto mode on (shift+tab to cycle)"
            )
            .as_bytes(),
        );
        assert!(
            !last_row_is_shell_prompt(&screen),
            "the agent's footer after a command start read as a prompt"
        );
    }

    /// A shell that marks its prompt but never a command's start or end (a
    /// pwsh prompt with no `PSReadLine`) cannot tell a running program from
    /// its prompt: its prompt mark alone is not the prompt back.
    #[test]
    fn a_prompt_mark_from_a_shell_that_marks_no_command_is_not_the_shells_prompt() {
        let mut screen = Screen::new(60, 12);
        let rule = "─".repeat(58);
        screen.feed(
            format!(
                "\x1b]133;A\x07me@box ~> \x1b]133;B\x07claude\r\n{rule}\r\n❯ \r\n{rule}\r\n  ⏵⏵ auto mode on (shift+tab to cycle)"
            )
            .as_bytes(),
        );
        assert!(
            !last_row_is_shell_prompt(&screen),
            "a prompt mark with no command mark read as the prompt back"
        );
    }

    /// pwsh's own fallback prompt and a nested prompt's repeated `>`.
    #[test]
    fn a_bare_or_nested_powershell_prompt_is_the_shells_prompt() {
        let last_row_is_prompt = |row: &str| {
            let mut screen = Screen::new(80, 5);
            screen.feed(format!("some output\r\n{row}").as_bytes());
            last_row_is_shell_prompt(&screen)
        };
        for row in ["PS>", r"PS C:\>>", r"PS C:\work>>>"] {
            assert!(last_row_is_prompt(row), "read as no prompt: {row:?}");
        }
        for row in [">", ">>", "PS", "-->", "PS> done", "  PS>"] {
            assert!(!last_row_is_prompt(row), "read as a prompt: {row:?}");
        }
    }
}
