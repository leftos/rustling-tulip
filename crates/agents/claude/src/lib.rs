//! Claude (`claude` CLI from `@anthropic-ai/claude-code`) plugin.
//!
//! Owns Claude's descriptor and option schema with the [`ClaudeOptions`] they
//! decode into, the argv layout for both interactive and headless spawns, the
//! hook plan whose settings document an interactive spawn passes as
//! `--settings`, the resume command a recovered shell types, and the
//! stream-json parser that turns a headless session's output into
//! [`HeadlessEvent`]s.

pub mod accounts;
mod activity;
mod background;
mod catalog;
mod chat_entries;
mod dialogs;
mod home;
mod hooks;
mod import;
mod narrated_reply;
pub mod options;
mod pricing;
mod providers;
mod records;
mod rules;
mod running;
mod scripts;
mod subagents;
mod summarize;
mod tail_paths;
mod transcripts;
mod trust;

pub use providers::{display_name, provider_for_model};
pub use scripts::ScriptBook;
pub use transcripts::encode_project_dir;

use agent_api::{
    ActivityReader, ActivityRow, ActivitySource, Agent, AgentError, AgentProcess, AnswerRecipe,
    AnswerRefusal, CatalogContext, CatalogEntry, CompactionRow, ConversationPlan,
    ConversationQuery, DraftReading, EnvPlan, FoundConversation, HeadlessEvent, HookPlan,
    HookReport, HookShim, ImportedRun, KeyLookup, LiveLine, QueueReading, ReadySignal,
    RecoveredRun, Refusal, ResolvedRows, RunningConversation, ScreenRules, ScreenWork, SpawnCheck,
    SpawnContext, SummarizerRequest, SummarizerSpec, TracerRun, TranscriptLineFacts,
    UserHooksState, VersionProbe, ViewGoal, ViewReading, ViewStep, hook_vocabulary,
    workspace_prelude,
};
use directories::UserDirs;
use options::{ClaudeProvider, Effort, PermissionMode};
use protocol::{
    AccentToken, AgentCaps, AgentDescriptor, AgentId, AgentTexts, BypassChoice, CharRange,
    ChatAnswerKind, ChatEntry, ChatPrompt, ChatScreen, ChipRule, Choice, ChoiceStyle, FieldKind,
    FieldOverride, FieldRule, ImagePaste, OptionField, OptionValue, SessionMember, SessionStatus,
    ShiftEnter, SpawnPlacement, TitleRules,
};
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use tracing::debug;

/// The instruction files the workspace prelude names.
const INSTRUCTION_FILES: &[&str] = &["CLAUDE.md", "AGENTS.md"];

/// The variable that moves the dispatch tool's log folder; its live runs sit
/// in `live` under it.
const DISPATCH_LOG_DIR_VAR: &str = "DISPATCH_LOG_DIR";

/// The model a `DeepSeek` spawn passes as `--model` when it names none.
pub const DEEPSEEK_MODEL: &str = "deepseek-flash";

/// The characters a double-quoted string does not protect in at least one of
/// cmd, PowerShell and POSIX shells: each stays live for expansion there, so a
/// hook settings path holding one cannot be quoted for all three at once and
/// the resume line drops its `--settings` instead. PowerShell closes a
/// double-quoted string on the typographic quotes U+201C, U+201D and U+201E,
/// which the daemon's `powershell_quote` handles the same way.
const SHELL_EXPANDED: &[char] = &[
    '"', '\u{201C}', '\u{201D}', '\u{201E}', '$', '`', '%', '!', '\r', '\n',
];

/// The options a Claude spawn takes, one per field of Claude's descriptor.
/// Every field has a default, so an empty object (a hand-started agent's shell
/// has no spawn options) decodes as the defaults.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClaudeOptions {
    /// Claude's `--permission-mode <value>`; `None` passes none, leaving the
    /// CLI's default. Bypass permissions runs without permission prompts.
    pub permission_mode: Option<PermissionMode>,
    /// The endpoint the CLI talks to.
    pub provider: ClaudeProvider,
    /// Claude's `--model <value>`; `None` passes the provider's default model
    /// (see [`default_model`]), or no flag when it has none.
    pub model: Option<String>,
    /// Claude's `--effort <level>`; `None` passes none, leaving the CLI's
    /// default.
    pub effort: Option<Effort>,
}

pub struct ClaudePlugin;

/// The Claude plugin the registry hands out.
pub static CLAUDE: ClaudePlugin = ClaudePlugin;

/// Claude's descriptor, built once.
static DESCRIPTOR: LazyLock<AgentDescriptor> = LazyLock::new(claude_descriptor);

fn claude_descriptor() -> AgentDescriptor {
    AgentDescriptor {
        id: AgentId("claude".to_string()),
        label: "Claude".to_string(),
        tag: "claude".to_string(),
        accent: AccentToken::Claude,
        shift_enter: ShiftEnter::BackslashCr,
        // Claude Code binds chat:imagePaste to Alt+V on Windows, Ctrl+V elsewhere.
        image_paste: if cfg!(windows) {
            ImagePaste::AltV
        } else {
            ImagePaste::CtrlV
        },
        caps: AgentCaps {
            headless: true,
            resume: true,
            extra_folders: true,
            shell_resume: true,
            user_hooks: true,
        },
        bypass: Some(BypassChoice {
            field: "permission_mode".to_string(),
            value: "bypass_permissions".to_string(),
        }),
        texts: AgentTexts {
            shell_resume_label: "Shell running claude --resume".to_string(),
            no_conversation: "no conversation found".to_string(),
        },
        fields: vec![
            permission_mode_field(),
            provider_field(),
            model_field(),
            effort_field(),
        ],
        chips: vec![ChipRule {
            field: "provider".to_string(),
            hide_when: OptionValue::Text("anthropic".to_string()),
            tip: "Runs on DeepSeek".to_string(),
        }],
        title: TitleRules {
            glyphs: TITLE_GLYPHS.to_vec(),
            placeholder: Some("Claude Code".to_string()),
        },
        icon: Some(include_str!("../assets/icon.svg").trim_end().to_owned()),
    }
}

/// The glyphs Claude Code leads its terminal title with: a braille spinner
/// frame or a turning circle while a turn runs, the six-spoked asterisk when
/// idle; the `title_working` and `title_idle` screen rules match the same.
const TITLE_GLYPHS: [CharRange; 3] = [
    CharRange {
        first: '\u{2800}',
        last: '\u{28FF}',
    },
    CharRange {
        first: '\u{25D0}',
        last: '\u{25D3}',
    },
    CharRange {
        first: '\u{2733}',
        last: '\u{2733}',
    },
];

/// A field shown on Claude's Settings page and placed in the spawn dialog's
/// Main section, with no help text and no rules; a field placed elsewhere
/// sets its own `spawn`.
fn main_field(id: &str, label: &str, kind: FieldKind, default: OptionValue) -> OptionField {
    OptionField {
        id: id.to_string(),
        label: label.to_string(),
        help: None,
        kind,
        default,
        settings: true,
        spawn: SpawnPlacement::Main,
        locked_when_trusted: false,
        when: Vec::new(),
    }
}

fn choices(pairs: &[(&str, &str)]) -> Vec<Choice> {
    pairs
        .iter()
        .map(|(value, label)| Choice {
            value: (*value).to_string(),
            label: (*label).to_string(),
        })
        .collect()
}

/// The permission mode, in the spawn dialog's Advanced section: no value is
/// the CLI's default; each choice is a [`PermissionMode`]'s serde name.
fn permission_mode_field() -> OptionField {
    OptionField {
        spawn: SpawnPlacement::Advanced,
        locked_when_trusted: false,
        ..main_field(
            "permission_mode",
            "Permission mode",
            FieldKind::Choice {
                choices: choices(&[
                    ("default", "Default"),
                    ("accept_edits", "Accept edits"),
                    ("bypass_permissions", "Bypass permissions"),
                    ("plan", "Plan"),
                ]),
                style: ChoiceStyle::Dropdown,
            },
            OptionValue::Null,
        )
    }
}

fn provider_field() -> OptionField {
    main_field(
        "provider",
        "Provider",
        FieldKind::Choice {
            choices: choices(&[("anthropic", "Anthropic"), ("deepseek", "DeepSeek")]),
            style: ChoiceStyle::Segmented,
        },
        OptionValue::Text("anthropic".to_string()),
    )
}

/// The model, chosen per spawn in the dialog's Advanced section and not on
/// the Settings page: no value passes the provider's default; on `DeepSeek`
/// the placeholder names its default model and the Anthropic aliases go.
fn model_field() -> OptionField {
    OptionField {
        settings: false,
        spawn: SpawnPlacement::Advanced,
        when: vec![FieldRule {
            if_field: "provider".to_string(),
            equals: OptionValue::Text("deepseek".to_string()),
            then: FieldOverride {
                hidden: None,
                placeholder: Some(DEEPSEEK_MODEL.to_string()),
                suggestions: Some(Vec::new()),
            },
        }],
        ..main_field(
            "model",
            "Model",
            FieldKind::Model {
                placeholder: None,
                suggestions: ["fable", "opus", "sonnet", "haiku"]
                    .map(str::to_string)
                    .to_vec(),
            },
            OptionValue::Null,
        )
    }
}

/// The effort level, in the spawn dialog's Advanced section and on the
/// Settings page as a host default: no value is the CLI's default; each
/// choice is an [`Effort`]'s serde name. `DeepSeek` takes no effort level, so
/// the field hides there.
fn effort_field() -> OptionField {
    OptionField {
        spawn: SpawnPlacement::Advanced,
        when: vec![FieldRule {
            if_field: "provider".to_string(),
            equals: OptionValue::Text("deepseek".to_string()),
            then: FieldOverride {
                hidden: Some(true),
                placeholder: None,
                suggestions: None,
            },
        }],
        ..main_field(
            "effort",
            "Effort",
            FieldKind::Choice {
                choices: choices(&[
                    ("low", "Low"),
                    ("medium", "Medium"),
                    ("high", "High"),
                    ("xhigh", "Extra high"),
                    ("max", "Max"),
                ]),
                style: ChoiceStyle::Dropdown,
            },
            OptionValue::Null,
        )
    }
}

/// The dispatch tool's live-run folder from the log-folder override `log_dir`
/// ([`DISPATCH_LOG_DIR_VAR`]) and the tool's default home folder `home`: `live`
/// under the override when it is set and not empty, else under `dispatch` in
/// the home. `None` when neither is known.
fn live_runs_dir_from(log_dir: Option<OsString>, home: Option<PathBuf>) -> Option<PathBuf> {
    match log_dir.filter(|value| !value.is_empty()) {
        Some(dir) => Some(PathBuf::from(dir).join("live")),
        None => home.map(|home| home.join("dispatch").join("live")),
    }
}

impl Agent for ClaudePlugin {
    type Options = ClaudeOptions;
    type ChatContext = ScriptBook;

    fn descriptor(&self) -> &AgentDescriptor {
        &DESCRIPTOR
    }

    fn program_env_var(&self) -> &'static str {
        "RUSTLING_TULIP_CLAUDE"
    }

    fn default_program(&self) -> &'static str {
        "claude"
    }

    /// `live` under the dispatch tool's log folder, [`DISPATCH_LOG_DIR_VAR`],
    /// else under the tool's own default, the user's `<home>/.claude`, which
    /// ignores the config dir the transcripts follow.
    fn live_runs_dir(&self) -> Option<PathBuf> {
        live_runs_dir_from(
            std::env::var_os(DISPATCH_LOG_DIR_VAR),
            UserDirs::new().map(|dirs| dirs.home_dir().join(".claude")),
        )
    }

    /// `fake/`'s shim, relative to the workspace root, with Claude Code's
    /// home under `CLAUDE_CONFIG_DIR` and `claude` shadowed on `PATH`.
    #[cfg(feature = "test-support")]
    fn fake_cli(&self) -> Option<agent_api::FakeCli> {
        let shim = if cfg!(windows) {
            "fake-claude.cmd"
        } else {
            "fake-claude.sh"
        };
        Some(agent_api::FakeCli {
            shim_in_repo: std::path::Path::new("crates")
                .join("agents")
                .join("claude")
                .join("fake")
                .join(shim),
            home_env: Some("CLAUDE_CONFIG_DIR"),
            path_stub: Some("claude"),
        })
    }

    fn passthrough_vars(&self) -> &'static [&'static str] {
        &[
            "ANTHROPIC_API_KEY",
            "CLAUDE_CONFIG_DIR",
            "CLAUDE_CODE_CUSTOM_OAUTH_URL",
        ]
    }

    /// The markers Claude Code sets for a child: without their removal a
    /// spawned session has no transcript of its own and a messaging channel
    /// pointing at the parent. The last one is the account setting's, which a
    /// daemon started from a session would otherwise hand to sessions started
    /// with the setting off.
    fn inherited_session_vars(&self) -> &'static [&'static str] {
        &[
            "CLAUDECODE",
            "CLAUDE_CODE_CHILD_SESSION",
            "CLAUDE_CODE_SESSION_ID",
            "CLAUDE_CODE_ENTRYPOINT",
            "CLAUDE_CODE_MESSAGING_SOCKET",
            "CLAUDE_CODE_MESSAGING_TOKEN",
            "CLAUDE_CODE_SESSION_ATTENDED",
            "CLAUDE_PID",
            accounts::session_env::DISABLE_DIALOG_VAR,
        ]
    }

    /// `claude`, and `node`, which an npm-installed `claude` runs as.
    fn liveness_tokens(&self) -> &'static [&'static str] {
        &["claude", "node"]
    }

    /// The recorded options, else the default ones; the recorded permission
    /// mode stays as it was.
    fn recovery_options(&self, run: &RecoveredRun<'_>) -> ClaudeOptions {
        run.recorded_as().unwrap_or_default()
    }

    /// Revision 3 keeps the run's options on the history entry itself, so
    /// older imports are read again from their tracer logs.
    fn import_rev(&self) -> u32 {
        import::IMPORT_REV
    }

    fn import_tracer_run(&self, run: &TracerRun<'_>) -> Option<ImportedRun<ClaudeOptions>> {
        import::import_tracer_run(run)
    }

    /// Every flag the interactive and headless argv carry, plus the other
    /// ways of picking a conversation, which would break the session's
    /// conversation-id tracking.
    fn reserved_args(&self) -> &'static [&'static str] {
        &[
            "--settings",
            "--resume",
            "--session-id",
            "--model",
            "--permission-mode",
            "--effort",
            "--dangerously-skip-permissions",
            "--add-dir",
            "--append-system-prompt",
            "-p",
            "--print",
            "--output-format",
            "--verbose",
            "-r",
            "--continue",
            "-c",
            "--fork-session",
            "--",
        ]
    }

    fn check_request(&self, opts: &ClaudeOptions, req: &SpawnCheck<'_>) -> Result<(), Refusal> {
        providers::check_request(opts.provider, req)
    }

    fn spawn_env(
        &self,
        opts: &ClaudeOptions,
        rows: &ResolvedRows,
        keys: &dyn KeyLookup,
    ) -> Result<EnvPlan, Refusal> {
        providers::spawn_env(opts.provider, rows, keys)
    }

    /// Records Claude Code's folder trust for each of `folders`, which it
    /// would otherwise ask about on every spawn that opens them with
    /// `--add-dir`.
    fn prepare_extra_folders(
        &self,
        _opts: &ClaudeOptions,
        rows: &ResolvedRows,
        folders: &[PathBuf],
    ) -> Result<(), AgentError> {
        trust::record_trust(rows, folders)
    }

    /// A fresh session starts under an id Claude is handed with
    /// `--session-id`, so it can be resumed after it ends; a resumed one keeps
    /// its own.
    fn conversation_plan(&self, _opts: &ClaudeOptions, resume: Option<&str>) -> ConversationPlan {
        match resume {
            Some(id) => ConversationPlan::Resumed(id.to_string()),
            None => ConversationPlan::Minted(uuid::Uuid::new_v4().to_string()),
        }
    }

    /// `claude --version`, whose answer decides which hook events the
    /// `--settings` document names.
    fn version_probe(&self) -> Option<VersionProbe> {
        Some(VersionProbe {
            args: vec!["--version".to_owned()],
            parse: hooks::parse_cli_version,
        })
    }

    fn find_conversations(&self, query: &ConversationQuery<'_>) -> Vec<FoundConversation> {
        transcripts::find_conversations(query)
    }

    fn running_conversations(&self, rows: &ResolvedRows) -> Vec<RunningConversation> {
        running::running_conversations(rows)
    }

    /// Every session file Claude Code keeps, background (`bg`) or not, with
    /// its process's creation stamp when it records one, on Windows; none
    /// elsewhere.
    fn agent_processes(&self, rows: &ResolvedRows) -> Vec<AgentProcess> {
        running::agent_processes(rows)
    }

    fn transcript_path(
        &self,
        folder: &Path,
        conversation_id: &str,
        rows: &ResolvedRows,
    ) -> Option<PathBuf> {
        transcripts::transcript_path(folder, conversation_id, rows)
    }

    /// `stop <short id>` for a copy Claude Code's background host has on
    /// record in the Claude home `rows` give the session, when the program
    /// reports a version that knows the verb.
    fn background_stop_args(
        &self,
        id: &str,
        version: Option<&str>,
        rows: &ResolvedRows,
    ) -> Option<Vec<String>> {
        background::stop_args(id, version, rows)
    }

    fn subagent_transcript_path(
        &self,
        folder: &Path,
        conversation_id: &str,
        agent_id: &str,
        rows: &ResolvedRows,
    ) -> Option<PathBuf> {
        transcripts::subagent_transcript_path(folder, conversation_id, agent_id, rows)
    }

    fn tool_result_text(&self, transcript: &Path, tool_use_id: &str) -> Option<(String, bool)> {
        chat_entries::tool_result_text(transcript, tool_use_id)
    }

    fn chat_entries(
        &self,
        line: &str,
        known: &dyn Fn(&str) -> Option<ChatEntry>,
        context: &mut ScriptBook,
    ) -> Vec<ChatEntry> {
        chat_entries::chat_entries(line, known, context)
    }

    fn chat_line_facts(&self, line: &str) -> TranscriptLineFacts {
        chat_entries::line_facts(line)
    }

    fn model_label(&self, model: &str) -> String {
        activity::model_display(model)
    }

    fn model_switch_command(&self) -> Option<&'static str> {
        Some("/model")
    }

    fn interactive_args(
        &self,
        opts: &ClaudeOptions,
        common: &SpawnContext<'_>,
        members: &[SessionMember],
        initial_prompt: Option<&str>,
    ) -> Vec<String> {
        let mut args: Vec<String> = Vec::new();
        for extra in members.iter().skip(1) {
            args.push("--add-dir".to_string());
            args.push(extra.worktree_path.clone());
        }
        for dir in common.add_dirs {
            args.push("--add-dir".to_string());
            args.push(dir.clone());
        }
        // Workspace-context prelude rides on --append-system-prompt so it's
        // invisible to the user but the model sees it. Only emitted for 2+
        // member sessions (where the worktree-vs-original-path mismatch
        // actually matters).
        if let Some(prelude) = workspace_prelude(members, INSTRUCTION_FILES) {
            args.push("--append-system-prompt".to_string());
            args.push(prelude);
        }
        extend_common(&mut args, opts);
        // The injected hooks ride on the plan's args (`--settings <path>` for
        // Claude), ahead of the resume branch so a resumed conversation carries
        // them too, and ahead of `--session-id` so both interactive forms keep
        // them in one position.
        args.extend(common.hook_args.iter().cloned());
        // A resumed conversation keeps its own id and history, so it takes
        // neither a fresh `--session-id` nor a kickoff prompt.
        if let Some(id) = common.resume_conversation {
            args.push("--resume".to_string());
            args.push(id.to_string());
            return args;
        }
        if let Some(id) = common.conversation_id {
            args.push("--session-id".to_string());
            args.push(id.to_string());
        }
        // The prompt goes in as Claude's positional `[prompt]` argument, after
        // a `--` separator so a prompt starting with `-` is never read as a
        // flag, and so a variadic option before it (`--add-dir <dirs...>`)
        // cannot swallow it. That starts an interactive session whose first
        // message is the prompt; `-p` is print mode, which answers once and
        // ends the session. With a prompt injector attached, the injector
        // carries the prompt as scripted PTY input instead, since passing it
        // on the argv would race the injector and disable plan mode.
        if !common.has_prompt_injector
            && let Some(prompt) = initial_prompt
        {
            args.push("--".to_string());
            args.push(prompt.to_string());
        }
        args
    }

    fn headless_args(
        &self,
        opts: &ClaudeOptions,
        _common: &SpawnContext<'_>,
        members: &[SessionMember],
        prompt: &str,
    ) -> Option<Vec<String>> {
        let mut args: Vec<String> = vec![
            "--print".to_string(),
            "--output-format".to_string(),
            "stream-json".to_string(),
            "--verbose".to_string(),
        ];
        for extra in members.iter().skip(1) {
            args.push("--add-dir".to_string());
            args.push(extra.worktree_path.clone());
        }
        if let Some(prelude) = workspace_prelude(members, INSTRUCTION_FILES) {
            args.push("--append-system-prompt".to_string());
            args.push(prelude);
        }
        extend_common(&mut args, opts);
        args.push("-p".to_string());
        args.push(prompt.to_string());
        Some(args)
    }

    fn parse_headless_line(&self, line: &str) -> Vec<HeadlessEvent> {
        match serde_json::from_str::<StreamEvent>(line) {
            Ok(event) => headless_events(event),
            Err(err) => {
                debug!(?err, line, "unrecognized stream-json event");
                Vec::new()
            }
        }
    }

    fn hook_plan(&self, _opts: &ClaudeOptions, shim: &HookShim<'_>) -> HookPlan {
        hooks::hook_plan(shim)
    }

    fn user_settings_path(&self) -> Option<PathBuf> {
        transcripts::claude_home(&ResolvedRows::default()).map(|home| home.join("settings.json"))
    }

    fn install_user_hooks(
        &self,
        existing: Option<&str>,
        shim: &Path,
    ) -> Result<String, AgentError> {
        hooks::install_user_hooks(existing, shim)
    }

    fn remove_user_hooks(&self, existing: &str, shim: &Path) -> Result<String, AgentError> {
        hooks::remove_user_hooks(existing, shim)
    }

    fn user_hooks_state(
        &self,
        existing: Option<&str>,
        shim: &Path,
    ) -> Result<UserHooksState, AgentError> {
        hooks::user_hooks_state(existing, shim)
    }

    fn map_hook_event(
        &self,
        body: &serde_json::Value,
        spawn: Option<&ClaudeOptions>,
    ) -> Option<HookReport> {
        hooks::map_hook_event(body, spawn)
    }

    fn map_live_line(&self, body: &serde_json::Value) -> Option<LiveLine> {
        hook_vocabulary::live_line(body)
    }

    /// `claude`, then `--settings <path>` for the hook settings file the
    /// shell's spawn wrote, then `--resume <id>`; the daemon quotes each
    /// argument for the session's shell. A path holding a character a shell
    /// expands (`SHELL_EXPANDED`) or the pair `\\`, like a spawn that wrote no
    /// file, resumes without the settings.
    ///
    /// An id outside `[A-Za-z0-9][A-Za-z0-9-]*`, an empty id included, has no
    /// resume line at all: it could read as more than one word in some shell,
    /// so there is no shell resume for that session.
    ///
    /// A shell would type `claude` without a provider's routing, running on
    /// Anthropic, so a session on another provider is refused, naming the
    /// provider when this daemon knows it.
    fn shell_resume(
        &self,
        opts: &ClaudeOptions,
        conversation_id: &str,
        hook_files: &[PathBuf],
    ) -> Result<Option<Vec<String>>, AgentError> {
        if !opts.provider.is_anthropic() {
            return Err(AgentError::new(match display_name(opts.provider) {
                Some(name) => format!("{name} sessions recover as Claude."),
                None => "Sessions on this Claude provider recover as Claude.".to_owned(),
            }));
        }
        if !is_plain_conversation_id(conversation_id) {
            return Ok(None);
        }
        let settings = hook_files
            .first()
            .map(|path| path.to_string_lossy())
            .filter(|path| !path.contains(SHELL_EXPANDED) && !path.contains(r"\\"));
        let mut argv = vec!["claude".to_owned()];
        if let Some(path) = settings {
            argv.push("--settings".to_owned());
            argv.push(path.into_owned());
        }
        argv.push("--resume".to_owned());
        argv.push(conversation_id.to_owned());
        Ok(Some(argv))
    }

    /// Claude's rule table, which the daemon reads a session's rendered screen
    /// with.
    fn screen_rules(&self) -> &ScreenRules {
        rules::screen_rules()
    }

    /// The incremental reader of the session's main transcript.
    fn activity_reader(&self, source: &ActivitySource) -> Option<Box<dyn ActivityReader>> {
        activity::reader(source)
    }

    /// The account store's service, on the platforms whose locks work;
    /// `None` elsewhere, so the daemon lists no accounts feature there. It
    /// snapshots now and polls and switches as their items land.
    fn accounts(
        &self,
        cfg: &agent_api::AccountsConfig,
    ) -> Option<std::sync::Arc<dyn agent_api::AccountsService>> {
        if !accounts::LOCKS_SUPPORTED {
            return None;
        }
        Some(std::sync::Arc::new(accounts::ClaudeAccounts::new(
            cfg.clone(),
        )))
    }

    /// Haiku through the CLI on the user's own login, with an allow-listed
    /// environment.
    fn summarizer(&self, request: &SummarizerRequest<'_>) -> Option<SummarizerSpec> {
        Some(summarize::spec(request))
    }

    /// The banner tuning the daemon's startup heuristic was measured against.
    fn ready_signal(&self) -> ReadySignal {
        rules::READY_SIGNAL
    }

    /// Claude reads a file a prompt names with `@` in front of its path.
    fn file_reference(&self, repo_relative: &str) -> String {
        rules::file_reference(repo_relative)
    }

    /// The built-in commands, the user's own and the session's folders'
    /// commands and skills, read from Claude Code's home and its roots.
    fn command_catalog(&self, ctx: &CatalogContext<'_>) -> Vec<CatalogEntry> {
        catalog::catalog(ctx)
    }

    /// Claude's input box, dialog or overlay, read off the screen's rows.
    fn read_chat_screen(&self, rows: &[String]) -> Option<ChatScreen> {
        Some(dialogs::read(rows))
    }

    /// The keys Claude's dialogs take for `answer`.
    fn answer_recipe(
        &self,
        prompt: &ChatPrompt,
        answer: &ChatAnswerKind,
    ) -> Result<AnswerRecipe, AnswerRefusal> {
        dialogs::recipe(prompt, answer)
    }

    /// Which of Claude's conversations is in view and where its keys go.
    fn read_view(&self, rows: &[String]) -> Option<ViewReading> {
        Some(dialogs::read_view(rows))
    }

    /// Claude's input box, dialog or overlay, read off the screen's rows and
    /// their dim cells: a dim suggested next prompt is no draft.
    fn read_chat_screen_styled(&self, rows: &[String], dim: &[String]) -> Option<ChatScreen> {
        Some(dialogs::read_styled(rows, dim))
    }

    /// Which of Claude's conversations is in view and where its keys go,
    /// read off the screen's rows and their dim cells.
    fn read_view_styled(&self, rows: &[String], dim: &[String]) -> Option<ViewReading> {
        Some(dialogs::read_view_styled(rows, dim))
    }

    /// The draft in Claude's input box, read off the screen's rows.
    fn read_draft(&self, rows: &[String], dim: &[String]) -> Option<DraftReading> {
        dialogs::read_draft(rows, dim)
    }

    /// The keys that clear Claude's input box holding `draft`.
    fn clear_draft_recipe(&self, draft: &DraftReading) -> Result<AnswerRecipe, AnswerRefusal> {
        dialogs::clear_draft_recipe(draft)
    }

    /// The subagents and background shells Claude's screen counts.
    fn read_work(&self, rows: &[String]) -> Option<ScreenWork> {
        dialogs::read_work(rows)
    }

    /// What Claude's spinner row says of a running compaction.
    fn read_compaction(&self, rows: &[String]) -> Option<CompactionRow> {
        dialogs::read_compaction(rows)
    }

    /// What Claude's spinner row says it is doing.
    fn read_activity(&self, rows: &[String]) -> Option<ActivityRow> {
        dialogs::read_activity(rows)
    }

    /// Whether `text` is `/compact`, alone or with instructions.
    fn is_compaction_command(&self, text: &str) -> bool {
        dialogs::is_compaction_command(text)
    }

    /// The `/compact` Claude's screen shows running.
    fn read_compaction_command(&self, rows: &[String], filled: &[bool]) -> Option<String> {
        dialogs::read_compaction_command(rows, filled)
    }

    /// The commands waiting in the queue Claude's screen shows.
    fn read_queue(&self, rows: &[String], dim: &[String], filled: &[bool]) -> Option<QueueReading> {
        dialogs::read_queue(rows, dim, filled)
    }

    /// The cards of the Code Mode scripts Claude's screen shows running.
    fn read_live_cards(&self, rows: &[String]) -> Vec<ChatEntry> {
        scripts::running_scripts(rows)
    }

    /// The narrated reply Claude's screen shows.
    fn read_narrated_reply(&self, rows: &[String]) -> Option<String> {
        narrated_reply::narrated_reply(rows)
    }

    /// The key that brings up `goal`'s view in Claude's terminal.
    fn next_view_key(&self, goal: ViewGoal, reading: &ViewReading) -> ViewStep {
        dialogs::next_view_key(goal, reading)
    }
}

/// Whether `id` is a conversation id a shell can take as one bare word: an
/// ASCII letter or digit first, then only ASCII letters, digits and hyphens
/// (`[A-Za-z0-9][A-Za-z0-9-]*`).
fn is_plain_conversation_id(id: &str) -> bool {
    let mut chars = id.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// The session changes one parsed stream-json event makes, in order.
fn headless_events(event: StreamEvent) -> Vec<HeadlessEvent> {
    match event {
        StreamEvent::System {
            subtype,
            session_id,
        } => {
            let mut events = vec![HeadlessEvent::Status(SessionStatus::Working)];
            if subtype == "init" {
                events.push(HeadlessEvent::RecentAction(format!("system: {subtype}")));
            }
            events.extend(session_id.map(HeadlessEvent::SessionId));
            events
        }
        StreamEvent::Assistant { message } => message
            .and_then(|m| m.content)
            .into_iter()
            .flatten()
            .filter_map(block_action)
            .map(HeadlessEvent::RecentAction)
            .collect(),
        StreamEvent::Result {
            total_cost_usd,
            usage,
            subtype,
        } => vec![
            HeadlessEvent::Metrics {
                cost_usd: total_cost_usd,
                input_tokens: usage.as_ref().map(|u| u.input_tokens.unwrap_or(0)),
                output_tokens: usage.as_ref().map(|u| u.output_tokens.unwrap_or(0)),
            },
            HeadlessEvent::Status(SessionStatus::Stopped),
            HeadlessEvent::RecentAction(format!("result: {subtype}")),
        ],
        StreamEvent::User {} | StreamEvent::Other => Vec::new(),
    }
}

/// The recent action one assistant content block records, if any: a tool
/// call's name, or the first 120 characters of non-blank text.
fn block_action(block: ContentBlock) -> Option<String> {
    match block {
        ContentBlock::ToolUse { name } => Some(format!("tool: {name}")),
        ContentBlock::Text { text } => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return None;
            }
            let snippet = trimmed.chars().take(120).collect::<String>();
            Some(format!("assistant: {snippet}"))
        }
        ContentBlock::Other => None,
    }
}

/// The model a spawn on `provider` passes as `--model` when it names none.
#[must_use]
pub fn default_model(provider: ClaudeProvider) -> Option<&'static str> {
    match provider {
        ClaudeProvider::Deepseek => Some(DEEPSEEK_MODEL),
        ClaudeProvider::Anthropic | ClaudeProvider::Unknown => None,
    }
}

/// Append claude's `--model`, `--permission-mode` and `--effort` args. A spawn
/// that names no model on a provider with a default model (see
/// [`default_model`]) passes that one. Bypass permissions passes
/// `--permission-mode bypassPermissions`. `DeepSeek` takes no effort level,
/// and an [`Effort::Unknown`] passes none.
fn extend_common(args: &mut Vec<String>, opts: &ClaudeOptions) {
    if let Some(model) = opts
        .model
        .as_deref()
        .or_else(|| default_model(opts.provider))
    {
        args.push("--model".to_string());
        args.push(model.to_string());
    }
    if let Some(mode) = opts.permission_mode {
        args.push("--permission-mode".to_string());
        args.push(mode.as_cli_arg().to_string());
    }
    if opts.provider != ClaudeProvider::Deepseek
        && let Some(level) = opts.effort.and_then(Effort::as_cli_arg)
    {
        args.push("--effort".to_string());
        args.push(level.to_string());
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum StreamEvent {
    System {
        #[serde(default)]
        subtype: String,
        #[serde(default)]
        session_id: Option<String>,
    },
    Assistant {
        #[serde(default)]
        message: Option<AssistantMessage>,
    },
    User {},
    Result {
        #[serde(default)]
        subtype: String,
        #[serde(default)]
        total_cost_usd: Option<f64>,
        #[serde(default)]
        usage: Option<UsageInfo>,
    },
    #[serde(other)]
    Other,
}

#[derive(Debug, Deserialize)]
struct AssistantMessage {
    #[serde(default)]
    content: Option<Vec<ContentBlock>>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ContentBlock {
    Text {
        #[serde(default)]
        text: String,
    },
    ToolUse {
        #[serde(default)]
        name: String,
    },
    #[serde(other)]
    Other,
}

#[derive(Debug, Deserialize)]
struct UsageInfo {
    #[serde(default)]
    input_tokens: Option<u64>,
    #[serde(default)]
    output_tokens: Option<u64>,
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
mod tests {
    use super::*;
    use protocol::OptionValues;
    use std::ffi::OsString;

    #[test]
    fn passthrough_vars_carry_the_key_the_config_dir_and_the_custom_oauth_url() {
        assert_eq!(
            Agent::passthrough_vars(&ClaudePlugin),
            [
                "ANTHROPIC_API_KEY",
                "CLAUDE_CONFIG_DIR",
                "CLAUDE_CODE_CUSTOM_OAUTH_URL"
            ]
        );
    }

    #[test]
    fn the_model_label_is_the_display_name() {
        assert_eq!(
            Agent::model_label(&ClaudePlugin, "claude-opus-5-5"),
            "Opus 5.5"
        );
    }

    #[test]
    fn the_model_switch_command_is_slash_model() {
        assert_eq!(Agent::model_switch_command(&ClaudePlugin), Some("/model"));
    }

    #[test]
    fn live_runs_dir_honours_dispatch_log_dir() {
        assert_eq!(
            live_runs_dir_from(Some("X:/logs".into()), Some(PathBuf::from("H:/home"))),
            Some(PathBuf::from("X:/logs/live"))
        );
    }

    #[test]
    fn live_runs_dir_defaults_under_the_claude_home() {
        assert_eq!(
            live_runs_dir_from(None, Some(PathBuf::from("H:/home"))),
            Some(PathBuf::from("H:/home/dispatch/live"))
        );
    }

    #[test]
    fn live_runs_dir_is_none_without_a_home() {
        assert_eq!(live_runs_dir_from(None, None), None);
    }

    #[test]
    fn live_runs_dir_counts_an_empty_dispatch_log_dir_as_unset() {
        assert_eq!(
            live_runs_dir_from(Some(OsString::new()), Some(PathBuf::from("H:/home"))),
            Some(PathBuf::from("H:/home/dispatch/live"))
        );
    }

    /// The compiled regex of the title screen rule named `name`.
    fn title_rule(name: &str) -> regex::Regex {
        let rule = rules::screen_rules()
            .rules
            .iter()
            .find(|rule| rule.name == name)
            .expect("the title rule exists");
        let pattern = match &rule.matcher {
            agent_api::LineMatcher::Regex(pattern) => Some(pattern),
            _ => None,
        }
        .expect("the title rule is a regex");
        regex::Regex::new(pattern).expect("the title rule compiles")
    }

    #[test]
    fn image_paste_is_the_key_claude_binds_on_this_host() {
        // Claude Code binds chat:imagePaste to alt+v on Windows, ctrl+v elsewhere
        // (code.claude.com/docs/en/keybindings); a bare ^V on Windows pastes nothing.
        #[cfg(windows)]
        assert_eq!(claude_descriptor().image_paste, ImagePaste::AltV);
        #[cfg(not(windows))]
        assert_eq!(claude_descriptor().image_paste, ImagePaste::CtrlV);
    }

    #[test]
    fn title_rules_agree_with_the_title_screen_rules() {
        let rules = [title_rule("title_working"), title_rule("title_idle")];
        let title = &claude_descriptor().title;
        assert_eq!(title.glyphs, TITLE_GLYPHS);
        for range in &title.glyphs {
            for glyph in [range.first, range.last] {
                let line = format!("{glyph} Fixing");
                assert!(
                    rules.iter().any(|rule| rule.is_match(&line)),
                    "U+{:04X} with a trailing space matches a title rule",
                    u32::from(glyph)
                );
            }
            let outside = [u32::from(range.first) - 1, u32::from(range.last) + 1]
                .into_iter()
                .filter_map(char::from_u32)
                .filter(|c| !title.glyphs.iter().any(|other| other.contains(*c)));
            for glyph in outside {
                let line = format!("{glyph} Fixing");
                assert!(
                    !rules.iter().any(|rule| rule.is_match(&line)),
                    "U+{:04X} just outside a range matches no title rule",
                    u32::from(glyph)
                );
            }
        }
    }

    #[test]
    fn inherited_session_vars_are_claude_codes_child_markers() {
        let plugin: &dyn agent_api::AgentPlugin = &ClaudePlugin;
        assert_eq!(
            plugin.inherited_session_vars(),
            [
                "CLAUDECODE",
                "CLAUDE_CODE_CHILD_SESSION",
                "CLAUDE_CODE_SESSION_ID",
                "CLAUDE_CODE_ENTRYPOINT",
                "CLAUDE_CODE_MESSAGING_SOCKET",
                "CLAUDE_CODE_MESSAGING_TOKEN",
                "CLAUDE_CODE_SESSION_ATTENDED",
                "CLAUDE_PID",
                "CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG",
            ]
        );
    }

    fn members(paths: &[&str]) -> Vec<SessionMember> {
        paths
            .iter()
            .enumerate()
            .map(|(i, p)| SessionMember {
                repo_id: format!("r{i}"),
                repo_name: format!("repo{i}"),
                branch: "main".to_string(),
                worktree_path: (*p).to_string(),
                start_sha: None,
            })
            .collect()
    }

    fn options(permission_mode: Option<PermissionMode>, model: Option<&str>) -> ClaudeOptions {
        ClaudeOptions {
            permission_mode,
            provider: ClaudeProvider::Anthropic,
            model: model.map(str::to_string),
            effort: None,
        }
    }

    fn common(has_injector: bool) -> SpawnContext<'static> {
        SpawnContext {
            has_prompt_injector: has_injector,
            conversation_id: None,
            resume_conversation: None,
            add_dirs: &[],
            hook_args: &[],
        }
    }

    fn interactive(
        opts: &ClaudeOptions,
        common: &SpawnContext<'_>,
        members: &[SessionMember],
        prompt: Option<&str>,
    ) -> Vec<String> {
        ClaudePlugin.interactive_args(opts, common, members, prompt)
    }

    fn headless(
        opts: &ClaudeOptions,
        common: &SpawnContext<'_>,
        members: &[SessionMember],
        prompt: &str,
    ) -> Vec<String> {
        ClaudePlugin
            .headless_args(opts, common, members, prompt)
            .expect("Claude has a headless mode")
    }

    const RESUME_ID: &str = "85573bb1-c581-489e-baaa-94d5a384744c";

    #[test]
    fn conformance() {
        agent_api::conformance::check(&ClaudePlugin);
    }

    #[test]
    fn the_settings_page_holds_permission_mode_and_provider_not_model() {
        let settings: Vec<&str> = ClaudePlugin
            .descriptor()
            .fields
            .iter()
            .filter(|field| field.settings)
            .map(|field| field.id.as_str())
            .collect();
        assert_eq!(
            settings,
            ["permission_mode", "provider", "effort"],
            "the model is chosen per spawn, not on the Settings page; effort has a host default"
        );
    }

    fn field(id: &str) -> OptionField {
        ClaudePlugin
            .descriptor()
            .fields
            .iter()
            .find(|field| field.id == id)
            .cloned()
            .expect("Claude's descriptor has the field")
    }

    #[test]
    fn the_model_suggestions_offer_fable_first() {
        assert_eq!(
            field("model").kind,
            FieldKind::Model {
                placeholder: None,
                suggestions: ["fable", "opus", "sonnet", "haiku"]
                    .map(str::to_string)
                    .to_vec(),
            }
        );
    }

    #[test]
    fn the_effort_field_hides_on_deepseek() {
        let effort = field("effort");
        assert_eq!(effort.spawn, SpawnPlacement::Advanced);
        assert_eq!(effort.default, OptionValue::Null);
        assert_eq!(
            effort.when,
            vec![FieldRule {
                if_field: "provider".to_string(),
                equals: OptionValue::Text("deepseek".to_string()),
                then: FieldOverride {
                    hidden: Some(true),
                    placeholder: None,
                    suggestions: None,
                },
            }]
        );
    }

    #[test]
    fn effort_is_reserved() {
        assert!(ClaudePlugin.reserved_args().contains(&"--effort"));
    }

    fn passes_effort(args: &[String]) -> bool {
        args.iter().any(|arg| arg == "--effort")
    }

    #[test]
    fn effort_passes_its_level_on_anthropic() {
        let m = members(&["X:/dev/a"]);
        let opts = ClaudeOptions {
            effort: Some(Effort::High),
            ..options(Some(PermissionMode::Plan), Some("opus"))
        };
        let args = interactive(&opts, &with_session_id(false), &m, None);
        assert_eq!(
            args,
            vec![
                "--model",
                "opus",
                "--permission-mode",
                "plan",
                "--effort",
                "high",
                "--session-id",
                SESSION_ID,
            ]
        );
        let xhigh = ClaudeOptions {
            effort: Some(Effort::Xhigh),
            ..options(None, None)
        };
        let args = interactive(&xhigh, &with_session_id(false), &m, None);
        assert_eq!(args, vec!["--effort", "xhigh", "--session-id", SESSION_ID]);
    }

    #[test]
    fn no_effort_passes_no_flag() {
        let m = members(&["X:/dev/a"]);
        let opts = ClaudeOptions::default();
        assert!(!passes_effort(&interactive(
            &opts,
            &common(false),
            &m,
            None
        )));
        assert!(!passes_effort(&headless(&opts, &common(false), &m, "hi")));
    }

    #[test]
    fn effort_is_not_passed_to_deepseek() {
        let m = members(&["X:/dev/a"]);
        let opts = ClaudeOptions {
            provider: ClaudeProvider::Deepseek,
            effort: Some(Effort::Max),
            ..options(None, None)
        };
        assert!(!passes_effort(&interactive(
            &opts,
            &common(false),
            &m,
            None
        )));
        assert!(!passes_effort(&headless(&opts, &common(false), &m, "hi")));
    }

    #[test]
    fn an_unknown_effort_passes_no_flag() {
        let m = members(&["X:/dev/a"]);
        let opts: ClaudeOptions =
            serde_json::from_str(r#"{"effort":"turbo"}"#).expect("options decode");
        assert_eq!(opts.effort, Some(Effort::Unknown));
        assert!(!passes_effort(&interactive(
            &opts,
            &common(false),
            &m,
            None
        )));
    }

    #[test]
    fn options_saved_without_effort_read_as_none() {
        let opts: ClaudeOptions = serde_json::from_str(
            r#"{"permission_mode":"plan","provider":"anthropic","model":"opus"}"#,
        )
        .expect("options decode");
        assert_eq!(
            opts,
            ClaudeOptions {
                permission_mode: Some(PermissionMode::Plan),
                provider: ClaudeProvider::Anthropic,
                model: Some("opus".to_string()),
                effort: None,
            }
        );
    }

    fn shell_resume(hook_files: &[std::path::PathBuf]) -> Option<Vec<String>> {
        ClaudePlugin
            .shell_resume(&ClaudeOptions::default(), "abc-123", hook_files)
            .expect("Claude resumes in a shell")
    }

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    #[test]
    fn shell_resume_names_the_settings_file_and_the_conversation() {
        let path =
            std::path::PathBuf::from(r"C:\Users\Some Name\config\sessions\s1\hook-settings.json");
        assert_eq!(
            shell_resume(&[path]),
            Some(strings(&[
                "claude",
                "--settings",
                r"C:\Users\Some Name\config\sessions\s1\hook-settings.json",
                "--resume",
                "abc-123",
            ])),
            "the daemon quotes the path for the session's shell"
        );
    }

    #[test]
    fn shell_resume_without_hook_files_is_a_bare_resume() {
        assert_eq!(
            shell_resume(&[]),
            Some(strings(&["claude", "--resume", "abc-123"]))
        );
    }

    #[test]
    fn shell_resume_drops_the_settings_for_an_unquotable_path() {
        let path = std::path::PathBuf::from("C:\\odd\"name\\hook-settings.json");
        assert_eq!(
            shell_resume(&[path]),
            Some(strings(&["claude", "--resume", "abc-123"]))
        );
    }

    #[test]
    fn shell_resume_drops_the_settings_for_a_path_a_shell_would_expand() {
        for expanded in [
            '$', '`', '%', '!', '\r', '\n', '\u{201C}', '\u{201D}', '\u{201E}',
        ] {
            let path = std::path::PathBuf::from(format!(
                r"C:\Users\a{expanded}b\config\sessions\s1\hook-settings.json"
            ));
            assert_eq!(
                shell_resume(&[path]),
                Some(strings(&["claude", "--resume", "abc-123"])),
                "{expanded:?}"
            );
        }
    }

    #[test]
    fn shell_resume_drops_the_settings_for_a_unc_path() {
        let path = std::path::PathBuf::from(r"\\server\share\rt\sessions\s1\hook-settings.json");
        assert_eq!(
            shell_resume(&[path]),
            Some(strings(&["claude", "--resume", "abc-123"]))
        );
    }

    #[test]
    fn shell_resume_refuses_an_id_a_shell_could_read_as_more() {
        for id in ["", "-rf", "abc 123", "abc;rm", "abc$x", "abc%x%"] {
            assert_eq!(
                ClaudePlugin.shell_resume(&ClaudeOptions::default(), id, &[]),
                Ok(None),
                "{id:?}"
            );
        }
        for id in ["abc-123", "85573BB1-C581-489E-BAAA-94D5A384744C"] {
            assert_eq!(
                ClaudePlugin.shell_resume(&ClaudeOptions::default(), id, &[]),
                Ok(Some(strings(&["claude", "--resume", id]))),
                "{id:?}"
            );
        }
    }

    fn recovered(recorded: Option<&OptionValues>) -> ClaudeOptions {
        ClaudePlugin.recovery_options(&RecoveredRun { recorded })
    }

    fn claude_values(provider: &str, mode: OptionValue, model: OptionValue) -> OptionValues {
        OptionValues::from([
            (
                "provider".to_string(),
                OptionValue::Text(provider.to_string()),
            ),
            ("permission_mode".to_string(), mode),
            ("model".to_string(), model),
        ])
    }

    #[test]
    fn recovery_replays_recorded_provider_permission_and_model() {
        let recorded = claude_values(
            "deepseek",
            OptionValue::Text("plan".to_string()),
            OptionValue::Text("deepseek-pro".to_string()),
        );
        assert_eq!(
            recovered(Some(&recorded)),
            ClaudeOptions {
                permission_mode: Some(PermissionMode::Plan),
                provider: ClaudeProvider::Deepseek,
                model: Some("deepseek-pro".to_string()),
                effort: None,
            }
        );
    }

    #[test]
    fn recovery_without_a_record_is_the_default_options() {
        assert_eq!(recovered(None), ClaudeOptions::default());
    }

    /// A hand-started agent's shell has no spawn options, so the daemon maps
    /// its hook events with an empty object.
    #[test]
    fn options_from_an_empty_object_are_the_defaults() {
        let decoded: ClaudeOptions =
            serde_json::from_value(serde_json::json!({})).expect("an empty object is the defaults");
        assert_eq!(decoded, ClaudeOptions::default());
    }

    #[test]
    fn the_bypass_choice_is_bypass_permissions() {
        assert_eq!(
            ClaudePlugin.descriptor().bypass,
            Some(BypassChoice {
                field: "permission_mode".to_string(),
                value: "bypass_permissions".to_string(),
            })
        );
        let decoded: ClaudeOptions =
            serde_json::from_value(serde_json::json!({"permission_mode": "bypass_permissions"}))
                .expect("the bypass choice decodes");
        assert_eq!(
            decoded.permission_mode,
            Some(PermissionMode::BypassPermissions)
        );
    }

    fn on_provider(provider: ClaudeProvider) -> ClaudeOptions {
        ClaudeOptions {
            provider,
            ..ClaudeOptions::default()
        }
    }

    #[test]
    fn shell_resume_refuses_deepseek() {
        let err = ClaudePlugin
            .shell_resume(&on_provider(ClaudeProvider::Deepseek), "abc-123", &[])
            .expect_err("a DeepSeek entry does not resume in a shell");
        assert_eq!(err.to_string(), "DeepSeek sessions recover as Claude.");
    }

    #[test]
    fn shell_resume_refuses_an_unknown_provider() {
        let err = ClaudePlugin
            .shell_resume(&on_provider(ClaudeProvider::Unknown), "abc-123", &[])
            .expect_err("an unknown provider does not resume in a shell");
        assert_eq!(
            err.to_string(),
            "Sessions on this Claude provider recover as Claude."
        );
    }

    #[test]
    fn shell_resume_refusal_does_not_depend_on_the_id() {
        let files = [std::path::PathBuf::from(HOOK_SETTINGS)];
        for provider in [ClaudeProvider::Deepseek, ClaudeProvider::Unknown] {
            let opts = on_provider(provider);
            let refusals: Vec<Result<Option<Vec<String>>, AgentError>> = ["abc-123", "", RESUME_ID]
                .iter()
                .flat_map(|id| {
                    [
                        ClaudePlugin.shell_resume(&opts, id, &[]),
                        ClaudePlugin.shell_resume(&opts, id, &files),
                    ]
                })
                .collect();
            assert!(refusals[0].is_err(), "{provider:?}");
            for refusal in &refusals {
                assert_eq!(refusal, &refusals[0], "{provider:?}");
            }
        }
    }

    #[test]
    fn claude_reserved_args_list() {
        assert_eq!(
            Agent::reserved_args(&ClaudePlugin),
            [
                "--settings",
                "--resume",
                "--session-id",
                "--model",
                "--permission-mode",
                "--effort",
                "--dangerously-skip-permissions",
                "--add-dir",
                "--append-system-prompt",
                "-p",
                "--print",
                "--output-format",
                "--verbose",
                "-r",
                "--continue",
                "-c",
                "--fork-session",
                "--",
            ]
        );
    }

    /// Every flag-shaped token in `args`, the `--` separator included, which
    /// the plugin reserves because it decides where the prompt starts.
    fn flags(args: &[String]) -> Vec<String> {
        args.iter()
            .filter(|arg| arg.starts_with('-'))
            .cloned()
            .collect()
    }

    #[test]
    fn every_flag_claude_emits_is_reserved() {
        let m = members(&["X:/dev/a", "X:/dev/b"]);
        let extra = vec!["X:/dev/c".to_string()];
        let shim = HookShim {
            tracer_exe: std::path::Path::new("X:/rt/rt-tracer.exe"),
            session_id: SESSION_ID,
            config_dir: std::path::Path::new("X:/rt"),
            agent_version: None,
        };
        let hook_args = Agent::hook_plan(&ClaudePlugin, &ClaudeOptions::default(), &shim).args;
        let mut emitted = Vec::new();
        for mode in [PermissionMode::Plan, PermissionMode::BypassPermissions] {
            let opts = options(Some(mode), Some("opus"));
            let fresh = SpawnContext {
                add_dirs: &extra,
                hook_args: &hook_args,
                ..with_session_id(false)
            };
            emitted.extend(flags(&interactive(&opts, &fresh, &m, Some("hello"))));
            let resumed = SpawnContext {
                resume_conversation: Some(RESUME_ID),
                ..fresh
            };
            emitted.extend(flags(&interactive(&opts, &resumed, &m, None)));
            emitted.extend(flags(&headless(&opts, &fresh, &m, "hello")));
        }
        let reserved = Agent::reserved_args(&ClaudePlugin);
        for flag in [
            "--settings",
            "--resume",
            "--session-id",
            "--model",
            "--permission-mode",
            "--add-dir",
            "--append-system-prompt",
            "-p",
            "--print",
            "--output-format",
            "--verbose",
        ] {
            assert!(
                emitted.iter().any(|f| f == flag),
                "{flag} is emitted by some spawn: {emitted:?}"
            );
        }
        for flag in &emitted {
            assert!(
                reserved.contains(&flag.as_str()),
                "{flag} is emitted but not reserved"
            );
        }
    }

    #[test]
    fn resume_replaces_session_id_and_drops_the_prompt() {
        let m = members(&["X:/dev/a", "X:/dev/b"]);
        let opts = options(Some(PermissionMode::BypassPermissions), None);
        let common = SpawnContext {
            resume_conversation: Some(RESUME_ID),
            ..with_session_id(false)
        };
        let args = interactive(&opts, &common, &m, Some("hello"));
        assert!(!args.contains(&"--session-id".to_string()), "{args:?}");
        assert!(!args.contains(&SESSION_ID.to_string()), "{args:?}");
        assert!(!args.contains(&"-p".to_string()), "{args:?}");
        assert!(!args.contains(&"hello".to_string()), "{args:?}");
        let tail: Vec<&str> = args.iter().map(String::as_str).skip(2).collect();
        assert_eq!(args[..2], ["--add-dir", "X:/dev/b"]);
        assert_eq!(tail[0], "--append-system-prompt");
        assert_eq!(
            tail[2..],
            [
                "--permission-mode",
                "bypassPermissions",
                "--resume",
                RESUME_ID
            ]
        );
    }

    #[test]
    fn standalone_add_dirs_follow_member_add_dirs() {
        let m = members(&["X:/dev/a"]);
        let opts = options(None, None);
        let extra = vec!["X:/dev/b".to_string(), "X:/dev/c".to_string()];
        let common = SpawnContext {
            add_dirs: &extra,
            resume_conversation: Some(RESUME_ID),
            ..common(false)
        };
        let args = interactive(&opts, &common, &m, None);
        assert_eq!(
            args,
            vec![
                "--add-dir",
                "X:/dev/b",
                "--add-dir",
                "X:/dev/c",
                "--resume",
                RESUME_ID
            ]
        );
    }

    const SESSION_ID: &str = "0b6f4c7e-1111-4222-8333-944455556666";

    fn with_session_id(has_injector: bool) -> SpawnContext<'static> {
        SpawnContext {
            conversation_id: Some(SESSION_ID),
            ..common(has_injector)
        }
    }

    #[test]
    fn interactive_args_include_session_id() {
        let m = members(&["X:/dev/a"]);
        let opts = options(None, Some("opus"));
        let args = interactive(&opts, &with_session_id(false), &m, None);
        assert_eq!(args, vec!["--model", "opus", "--session-id", SESSION_ID]);
    }

    #[test]
    fn interactive_args_with_prompt_include_session_id() {
        let m = members(&["X:/dev/a"]);
        let opts = options(None, None);
        let args = interactive(&opts, &with_session_id(false), &m, Some("hello"));
        assert_eq!(args, vec!["--session-id", SESSION_ID, "--", "hello"]);

        // With an injector the prompt stays off the argv; the id does not.
        let injected = interactive(&opts, &with_session_id(true), &m, Some("hello"));
        assert_eq!(injected, vec!["--session-id", SESSION_ID]);
    }

    #[test]
    fn interactive_args_put_a_dash_prompt_after_the_separator() {
        let m = members(&["X:/dev/a", "X:/dev/b"]);
        let opts = options(None, None);
        let prompt = "-x starts with a dash";
        let args = interactive(&opts, &with_session_id(false), &m, Some(prompt));
        assert!(args.ends_with(&["--".to_string(), prompt.to_string()]));
        assert!(!args.contains(&"-p".to_string()));
    }

    const HOOK_SETTINGS: &str =
        "X:/rt/sessions/0b6f4c7e-1111-4222-8333-944455556666/hook-settings.json";

    #[test]
    fn interactive_args_pass_the_hook_settings_file() {
        let m = members(&["X:/dev/a"]);
        let opts = options(None, Some("opus"));
        let hook_args = ["--settings".to_string(), HOOK_SETTINGS.to_string()];
        let common = SpawnContext {
            hook_args: &hook_args,
            ..with_session_id(false)
        };
        let args = interactive(&opts, &common, &m, None);
        assert_eq!(
            args,
            vec![
                "--model",
                "opus",
                "--settings",
                HOOK_SETTINGS,
                "--session-id",
                SESSION_ID,
            ]
        );
    }

    #[test]
    fn resume_args_pass_the_hook_settings_file() {
        let m = members(&["X:/dev/a"]);
        let opts = options(Some(PermissionMode::BypassPermissions), None);
        let hook_args = ["--settings".to_string(), HOOK_SETTINGS.to_string()];
        let common = SpawnContext {
            hook_args: &hook_args,
            resume_conversation: Some(RESUME_ID),
            ..with_session_id(false)
        };
        let args = interactive(&opts, &common, &m, Some("hello"));
        assert_eq!(
            args,
            vec![
                "--permission-mode",
                "bypassPermissions",
                "--settings",
                HOOK_SETTINGS,
                "--resume",
                RESUME_ID,
            ]
        );
    }

    #[test]
    fn headless_args_take_no_settings() {
        let m = members(&["X:/dev/a"]);
        let opts = options(None, None);
        let hook_args = ["--settings".to_string(), HOOK_SETTINGS.to_string()];
        let common = SpawnContext {
            hook_args: &hook_args,
            ..common(false)
        };
        let args = headless(&opts, &common, &m, "hello");
        assert!(!args.contains(&"--settings".to_string()), "{args:?}");
        assert!(!args.contains(&HOOK_SETTINGS.to_string()), "{args:?}");
    }

    #[test]
    fn headless_args_have_no_session_id() {
        let m = members(&["X:/dev/a"]);
        let opts = options(None, None);
        let args = headless(&opts, &with_session_id(false), &m, "hello");
        assert!(!args.contains(&"--session-id".to_string()), "{args:?}");
        assert!(!args.contains(&SESSION_ID.to_string()), "{args:?}");
    }

    #[test]
    fn deepseek_spawn_passes_model_deepseek_flash() {
        let m = members(&["X:/dev/a"]);
        let opts = ClaudeOptions {
            provider: ClaudeProvider::Deepseek,
            ..options(None, None)
        };
        let interactive_args = interactive(&opts, &common(false), &m, None);
        assert!(
            interactive_args
                .windows(2)
                .any(|w| *w == ["--model", "deepseek-flash"]),
            "{interactive_args:?}"
        );
        let headless_args = headless(&opts, &common(false), &m, "hi");
        assert!(
            headless_args
                .windows(2)
                .any(|w| *w == ["--model", "deepseek-flash"]),
            "{headless_args:?}"
        );
        let chosen_opts = ClaudeOptions {
            model: Some("deepseek-pro".to_string()),
            ..opts
        };
        let chosen = interactive(&chosen_opts, &common(false), &m, None);
        assert_eq!(chosen, vec!["--model", "deepseek-pro"]);
        let anthropic = interactive(&options(None, None), &common(false), &m, None);
        assert!(!anthropic.contains(&"--model".to_string()), "{anthropic:?}");
    }

    #[test]
    fn interactive_single_repo_with_model() {
        let m = members(&["X:/dev/a"]);
        let opts = options(Some(PermissionMode::AcceptEdits), Some("opus"));
        let args = interactive(&opts, &common(false), &m, Some("hello"));
        assert_eq!(
            args,
            vec![
                "--model",
                "opus",
                "--permission-mode",
                "acceptEdits",
                "--",
                "hello",
            ]
        );
    }

    #[test]
    fn interactive_bypass_mode_passes_bypass_permissions() {
        let m = members(&["X:/dev/a"]);
        let opts = options(Some(PermissionMode::BypassPermissions), None);
        let args = interactive(&opts, &common(false), &m, Some("hi"));
        assert!(
            args.windows(2)
                .any(|pair| pair[0] == "--permission-mode" && pair[1] == "bypassPermissions"),
            "{args:?}"
        );
        assert!(
            !args.contains(&"--dangerously-skip-permissions".to_string()),
            "{args:?}"
        );
    }

    #[test]
    fn interactive_workspace_emits_add_dir_and_prelude() {
        let m = members(&["X:/dev/a", "X:/dev/b"]);
        let opts = options(None, None);
        let args = interactive(&opts, &common(false), &m, None);
        // --add-dir for the second member only (first is cwd).
        assert!(args.windows(2).any(|w| w == ["--add-dir", "X:/dev/b"]));
        // Workspace prelude emitted via --append-system-prompt.
        let idx = args
            .iter()
            .position(|a| a == "--append-system-prompt")
            .expect("prelude flag");
        assert!(args[idx + 1].contains("repo0"));
        assert!(args[idx + 1].contains("repo1"));
    }

    #[test]
    fn interactive_with_injector_omits_prompt_flag() {
        let m = members(&["X:/dev/a"]);
        let opts = options(None, None);
        let args = interactive(&opts, &common(true), &m, Some("would-be-prompt"));
        assert!(!args.contains(&"-p".to_string()));
        assert!(!args.iter().any(|a| a == "would-be-prompt"));
    }

    #[test]
    fn headless_args_include_print_and_stream_json() {
        let m = members(&["X:/dev/a"]);
        let opts = options(None, Some("sonnet"));
        let args = headless(&opts, &common(false), &m, "hello world");
        assert!(args.starts_with(&[
            "--print".to_string(),
            "--output-format".to_string(),
            "stream-json".to_string(),
            "--verbose".to_string(),
        ]));
        assert!(args.ends_with(&["-p".to_string(), "hello world".to_string()]));
        assert!(args.contains(&"--model".to_string()));
    }

    #[test]
    fn headless_workspace_emits_add_dir_and_prelude() {
        let m = members(&["X:/dev/a", "X:/dev/b"]);
        let opts = options(None, None);
        let args = headless(&opts, &common(false), &m, "go");
        assert!(args.windows(2).any(|w| w == ["--add-dir", "X:/dev/b"]));
        assert!(args.iter().any(|a| a == "--append-system-prompt"));
    }

    #[test]
    fn default_model_names_deepseek_flash_for_deepseek_only() {
        assert_eq!(
            default_model(ClaudeProvider::Deepseek),
            Some("deepseek-flash")
        );
        assert_eq!(default_model(ClaudeProvider::Anthropic), None);
        assert_eq!(default_model(ClaudeProvider::Unknown), None);
    }

    mod headless {
        use super::super::*;

        fn parse(line: &str) -> Vec<HeadlessEvent> {
            ClaudePlugin.parse_headless_line(line)
        }

        #[test]
        fn system_line_sets_working_and_records_the_subtype() {
            assert_eq!(
                parse(r#"{"type":"system","subtype":"init","session_id":"s1"}"#),
                vec![
                    HeadlessEvent::Status(SessionStatus::Working),
                    HeadlessEvent::RecentAction("system: init".to_string()),
                    HeadlessEvent::SessionId("s1".to_string()),
                ]
            );
        }

        #[test]
        fn system_hook_and_thinking_events_add_no_recent_action() {
            let cases = [
                (
                    r#"{"type":"system","subtype":"hook_started","session_id":"s1"}"#,
                    vec![
                        HeadlessEvent::Status(SessionStatus::Working),
                        HeadlessEvent::SessionId("s1".to_string()),
                    ],
                ),
                (
                    r#"{"type":"system","subtype":"hook_response"}"#,
                    vec![HeadlessEvent::Status(SessionStatus::Working)],
                ),
                (
                    r#"{"type":"system","subtype":"hook_progress"}"#,
                    vec![HeadlessEvent::Status(SessionStatus::Working)],
                ),
                (
                    r#"{"type":"system","subtype":"thinking_tokens","session_id":"s2"}"#,
                    vec![
                        HeadlessEvent::Status(SessionStatus::Working),
                        HeadlessEvent::SessionId("s2".to_string()),
                    ],
                ),
                (
                    r#"{"type":"system","subtype":"task_started"}"#,
                    vec![HeadlessEvent::Status(SessionStatus::Working)],
                ),
            ];
            for (line, expected) in cases {
                assert_eq!(parse(line), expected, "{line}");
            }
        }

        #[test]
        fn system_init_line_yields_the_session_id() {
            assert_eq!(
                parse(r#"{"type":"system","subtype":"init","session_id":"abc-123"}"#),
                vec![
                    HeadlessEvent::Status(SessionStatus::Working),
                    HeadlessEvent::RecentAction("system: init".to_string()),
                    HeadlessEvent::SessionId("abc-123".to_string()),
                ]
            );
            assert_eq!(
                parse(r#"{"type":"system","subtype":"init"}"#),
                vec![
                    HeadlessEvent::Status(SessionStatus::Working),
                    HeadlessEvent::RecentAction("system: init".to_string()),
                ],
                "a system line without a session id yields no SessionId"
            );
        }

        #[test]
        fn assistant_line_records_each_block_in_order() {
            let long = format!("{}{}", "a".repeat(120), "b".repeat(10));
            let line = serde_json::json!({
                "type": "assistant",
                "message": {"content": [
                    {"type": "text", "text": format!("  {long}  ")},
                    {"type": "text", "text": "   "},
                    {"type": "tool_use", "id": "t1", "name": "Read", "input": {}},
                    {"type": "thinking", "thinking": "hmm"},
                ]},
            })
            .to_string();
            assert_eq!(
                parse(&line),
                vec![
                    HeadlessEvent::RecentAction(format!("assistant: {}", "a".repeat(120))),
                    HeadlessEvent::RecentAction("tool: Read".to_string()),
                ]
            );
        }

        #[test]
        fn result_line_with_usage_reports_cost_and_tokens() {
            let line = r#"{"type":"result","subtype":"success","total_cost_usd":0.25,
                "usage":{"input_tokens":1200,"output_tokens":340}}"#;
            assert_eq!(
                parse(line),
                vec![
                    HeadlessEvent::Metrics {
                        cost_usd: Some(0.25),
                        input_tokens: Some(1200),
                        output_tokens: Some(340),
                    },
                    HeadlessEvent::Status(SessionStatus::Stopped),
                    HeadlessEvent::RecentAction("result: success".to_string()),
                ]
            );
        }

        #[test]
        fn result_line_without_usage_reports_no_tokens() {
            assert_eq!(
                parse(r#"{"type":"result","subtype":"error_max_turns","total_cost_usd":0.5}"#),
                vec![
                    HeadlessEvent::Metrics {
                        cost_usd: Some(0.5),
                        input_tokens: None,
                        output_tokens: None,
                    },
                    HeadlessEvent::Status(SessionStatus::Stopped),
                    HeadlessEvent::RecentAction("result: error_max_turns".to_string()),
                ]
            );
        }

        #[test]
        fn user_line_yields_nothing() {
            assert_eq!(
                parse(r#"{"type":"user","message":{"content":[]}}"#),
                Vec::new()
            );
        }

        #[test]
        fn garbage_yields_nothing() {
            assert_eq!(parse("not json at all"), Vec::new());
        }
    }
}
