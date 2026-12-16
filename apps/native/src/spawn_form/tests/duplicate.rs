//! The dialog a Shift-duplicate or a pinned worktree opens, and the agent
//! provider it carries.

use super::*;

#[test]
fn a_duplicate_prefill_beats_the_agent_settings() {
    let claude = duplicated(stored_config(&json!({})));
    assert_eq!(
        claude.option_value("permission_mode"),
        Some(OptionValue::Null),
        "the source had no mode"
    );
    assert_eq!(claude.runtime(), Runtime::Agent(claude_id()));
    assert!(
        !claude.advanced_open(),
        "the approval-mode default is not the source's own setting"
    );
    let planned = duplicated(stored_config(&json!({
        "agent": { "agent": "claude", "options": { "permission_mode": "plan" } },
    })));
    assert!(
        planned.advanced_open(),
        "the source's own approval mode shows"
    );
    let (request, _, _) = planned.build_request();
    assert!(!request.dangerously_skip_permissions);
    assert_eq!(mode_of(&request).as_deref(), Some("plan"));
}

#[test]
fn a_duplicate_prefill_carries_model_env_and_agent() {
    let form = duplicated(stored_config(&json!({
        "mode": "interactive",
        "dangerously_skip_permissions": true,
        "agent": { "agent": "claude", "options": { "model": "sonnet" } },
        "extra_env": [["API_TOKEN", "${env:API_TOKEN}"], ["LEVEL", "3"]],
    })));
    assert_eq!(form.runtime(), Runtime::Agent(claude_id()));
    assert_eq!(
        form.option_value("permission_mode"),
        Some(OptionValue::Null),
        "the flag alone sets no mode: daemon configs arrive folded"
    );
    assert_eq!(form.option_value("model"), Some(text("sonnet")));
    assert!(form.advanced_open(), "the prefilled Advanced values show");
    assert_eq!(
        form.env_rows(),
        [
            EnvRow::prefilled("API_TOKEN", "${env:API_TOKEN}"),
            EnvRow::prefilled("LEVEL", "3"),
        ]
    );
    let shell = duplicated(stored_config(&json!({ "mode": "plain_shell" })));
    assert_eq!(shell.runtime(), Runtime::PlainShell);
}

#[test]
fn a_duplicate_prefill_shows_the_extra_args_joined_and_sends_them_back() {
    let form = duplicated(stored_config(&json!({ "extra_args": ["--x", "a b"] })));
    assert_eq!(form.args_text(), "--x 'a b'");
    assert!(form.advanced_open(), "the prefilled arguments show");
    assert_eq!(request_of(&form).extra_args, strings(&["--x", "a b"]));
}

/// A stored in-place launch on `r1`'s `dev`.
fn in_place_config() -> SpawnConfig {
    stored_config(&json!({
        "target": { "kind": "single", "repo_id": "r1", "branch_name": "dev",
            "base_branch": null, "use_worktree": false },
    }))
}

#[test]
fn a_duplicate_prefill_keeps_base_and_worktree_after_load_target() {
    let mut form = duplicated(stored_config(&json!({})));
    assert_eq!(form.base(), "origin/dev");
    assert!(form.use_worktree());
    form.on_message(
        &HostKey::Local,
        &branches("r1", Some("main"), &["main"], &["origin/main"]),
    );
    assert_eq!(form.base(), "origin/dev", "the branch list leaves it");
    let in_place = duplicated(in_place_config());
    assert!(!in_place.use_worktree());
    assert_eq!(
        in_place.branch(),
        "dev",
        "an in-place duplicate runs on the source's branch, as the daemon's does"
    );
}

#[test]
fn a_shift_duplicate_never_reuses_the_source_branch() {
    let mut form = duplicated(stored_config(&json!({})));
    assert_ne!(form.branch(), "feat/dup");
    form.on_suggestion(&Target::repo(&HostKey::Local, "r1"), "wt/fresh-owl");
    assert_eq!(
        form.branch(),
        "wt/fresh-owl",
        "the branch follows suggestions as a fresh spawn's does"
    );
    let (request, _, _) = form.build_request();
    assert!(
        matches!(&request.target, SpawnTarget::Single { branch_name, .. } if branch_name == "wt/fresh-owl"),
        "{:?}",
        request.target
    );
    let mut in_place_default = repo("r1");
    in_place_default.default_use_worktree = false;
    let (form, sent) = duplicate_on(
        &duplicate_setup(in_place_default),
        stored_config(&json!({})),
    );
    assert!(form.use_worktree());
    assert_ne!(form.branch(), "feat/dup");
    assert!(
        has(
            &sent,
            &ClientMessage::SuggestBranchName {
                target: SuggestTarget::Repo {
                    repo_id: "r1".to_owned()
                },
                request_id: None,
            }
        ),
        "the worktree the prefill turned on asks for a fresh branch: sent {sent:?}"
    );
}

#[test]
fn a_prefilled_worktree_toggle_does_not_change_the_repo_default() {
    let in_place = duplicated(in_place_config());
    let (_, _, change) = in_place.build_request();
    assert!(change.is_none(), "sent {change:?}");
    let mut toggled = duplicated(in_place_config());
    press(&mut toggled, &Control::UseWorktree);
    press(&mut toggled, &Control::UseWorktree);
    let (_, _, change) = toggled.build_request();
    assert!(
        matches!(&change, Some(ClientMessage::SetRepoWorktreeDefault { repo_id, value: false }) if repo_id == "r1"),
        "the user's own choice is saved: sent {change:?}"
    );
}

#[test]
fn pin_opens_existing_mode_on_the_pinned_worktree() {
    let lock = Lock::from_group(&HostKey::Local, &single_group("C:/wt/wt.feat/r1", "stale"))
        .expect("a lock");
    let (mut form, sent) = locked_setup(lock).open(&mut BranchCache::default());
    assert!(has(
        &sent,
        &ClientMessage::ListWorktrees {
            repo_id: "r1".to_owned()
        }
    ));
    assert_eq!(form.target(), &Target::repo(&HostKey::Local, "r1"));
    assert!(form.target_locked());
    assert!(form.use_worktree(), "on, though r1 defaults to in place");
    assert_eq!(form.mode(), WorktreeMode::Existing);
    assert_eq!(form.existing_selected(), Some("C:/wt/wt.feat/r1"));
    assert_eq!(
        form.focused(),
        Control::Existing("C:/wt/wt.feat/r1".to_owned())
    );
    assert!(form.can_submit(), "the pin is on offer before the list");
    form.on_message(
        &HostKey::Local,
        &DaemonMessage::Worktrees {
            repo_id: "r1".to_owned(),
            worktrees: vec![worktree("C:/wt/other", "o", RootWorktreeStatus::Stale)],
        },
    );
    let keys: Vec<&str> = form
        .existing_options()
        .iter()
        .map(|o| o.key.as_str())
        .collect();
    assert_eq!(
        keys,
        ["C:/wt/wt.feat/r1", "C:/wt/other"],
        "a pin the list lacks stays, first"
    );
    let spawn = submission(form.submit(&mut BranchCache::default()));
    let SpawnTarget::Single {
        existing_worktree,
        branch_name,
        ..
    } = spawn.request.target
    else {
        panic!("a single-repo spawn");
    };
    assert_eq!(existing_worktree.as_deref(), Some("C:/wt/wt.feat/r1"));
    assert_eq!(branch_name, "feat/x");
    assert!(
        spawn.default_change.is_none(),
        "the pin's worktree does not become r1's default"
    );
}

#[cfg(windows)]
#[test]
fn pin_adopts_the_lists_spelling_of_its_path() {
    let lock = Lock::from_group(&HostKey::Local, &single_group("C:/wt/wt.feat/r1", "active"))
        .expect("a lock");
    let mut form = locked_setup(lock).open(&mut BranchCache::default()).0;
    form.on_message(
        &HostKey::Local,
        &DaemonMessage::Worktrees {
            repo_id: "r1".to_owned(),
            worktrees: vec![worktree(
                r"c:\WT\wt.feat\r1",
                "feat/x",
                RootWorktreeStatus::Active,
            )],
        },
    );
    assert_eq!(form.existing_options().len(), 1, "no synthetic twin");
    assert_eq!(form.existing_selected(), Some(r"c:\WT\wt.feat\r1"));
    assert_eq!(
        form.focused(),
        Control::Existing(r"c:\WT\wt.feat\r1".to_owned())
    );
    assert!(same_key("C:/A/b", r"c:\a\B"));
    assert!(!same_key("C:/a/b", "C:/a/c"));
}

#[test]
fn workspace_pin_binds_the_groups_members() {
    let entry: RootWorktreeEntry = serde_json::from_value(json!({
        "path": "C:/wt/wt.feat/w1", "anchor": "w1", "branch_slug": "feat",
        "members": [], "status": { "kind": "detached" }, "session_id": "s1",
        "size_bytes": null, "last_modified_unix": null,
        "launch": { "kind": "workspace", "workspace_id": "w1", "branch": null,
            "members": [{ "repo_id": "r1", "path": "C:/wt/wt.feat/w1/r1" }] },
    }))
    .expect("root entry fixture");
    let mut setup = Setup::repos(vec![repo("r1"), repo("r2")]);
    setup.workspaces = vec![workspace("w1", &["r1", "r2"])];
    setup.lock = Lock::from_group(&HostKey::Local, &entry);
    let (form, sent) = setup.open(&mut BranchCache::default());
    assert!(has(&sent, &ClientMessage::InspectWorktreesRoot));
    assert_eq!(form.target(), &Target::workspace(&HostKey::Local, "w1"));
    assert_eq!(
        form.existing_note().as_deref(),
        Some("1 member bound; 1 to be created")
    );
    let mut unknown = entry;
    unknown.launch = Some(WorktreeLaunchTarget::Unknown);
    assert!(Lock::from_group(&HostKey::Local, &unknown).is_none());
}

/// A stored Claude spawn of `mode` routed to `DeepSeek`.
fn deepseek_config(mode: &str) -> SpawnConfig {
    serde_json::from_value(json!({
        "target": { "kind": "standalone" },
        "mode": mode,
        "dangerously_skip_permissions": false,
        "agent": { "agent": "claude", "options": { "provider": "deepseek" } },
    }))
    .expect("spawn config fixture")
}

/// Claude's provider in its Settings.
fn provider_setting(provider: &str) -> BTreeMap<AgentId, OptionValues> {
    claude_settings(&[("provider", provider)])
}

/// The provider the form's spawn request carries; `None` for the
/// default, which is not sent, and for a plain shell.
fn sent_provider(form: &SpawnForm) -> Option<String> {
    option_of(&form.build_request().0, "provider")
}

/// The provider the form shows.
fn provider_of(form: &SpawnForm) -> Option<OptionValue> {
    form.option_value("provider")
}

fn provider_stops(form: &SpawnForm) -> Vec<Control> {
    form.controls()
        .into_iter()
        .filter(
            |control| matches!(control, Control::FieldChoice { field, .. } if field == "provider"),
        )
        .collect()
}

#[test]
fn a_deepseek_duplicate_prefill_keeps_the_provider() {
    let form = duplicated(stored_config(&json!({
        "agent": { "agent": "claude", "options": { "permission_mode": null, "provider": "deepseek" } },
    })));
    assert_eq!(provider_of(&form), Some(text("deepseek")));
    assert_eq!(sent_provider(&form).as_deref(), Some("deepseek"));

    let mut r1 = repo("r1");
    r1.last_spawn_config = Some(deepseek_config("interactive"));
    let setup = duplicate_setup(r1).settings(provider_setting("deepseek"));
    let anthropic = duplicate_on(&setup, stored_config(&json!({}))).0;
    assert_eq!(
        provider_of(&anthropic),
        Some(text("anthropic")),
        "an Anthropic source beats the last spawn and the default"
    );
}

#[test]
fn the_default_seeds_the_form() {
    let form = Setup::repos(vec![repo("r1")])
        .settings(provider_setting("deepseek"))
        .open(&mut BranchCache::default())
        .0;
    assert_eq!(provider_of(&form), Some(text("deepseek")));
    assert_eq!(sent_provider(&form).as_deref(), Some("deepseek"));
    let ring = form.controls();
    let after_runtime = ring
        .iter()
        .position(|c| *c == Control::Runtime(Runtime::PlainShell))
        .map(|at| at + 1);
    assert_eq!(
        ring.iter()
            .position(|c| *c == choice("provider", "anthropic")),
        after_runtime,
        "the row's stops follow the runtime line"
    );
    assert_eq!(
        provider_stops(&form),
        [
            choice("provider", "anthropic"),
            choice("provider", "deepseek")
        ]
    );

    let unset = open_repo(repo("r1"));
    assert_eq!(provider_of(&unset), Some(text("anthropic")));
    let unknown = Setup::repos(vec![repo("r1")])
        .settings(provider_setting("bedrock"))
        .open(&mut BranchCache::default())
        .0;
    assert_eq!(
        provider_of(&unknown),
        Some(text("anthropic")),
        "an unknown default seeds Anthropic"
    );
}

#[test]
fn the_last_spawn_value_beats_the_agent_setting() {
    let mut r1 = repo("r1");
    let mut last = deepseek_config("interactive");
    if let Some(selection) = &mut last.agent {
        selection
            .options
            .insert("permission_mode".to_owned(), text("accept_edits"));
    }
    r1.last_spawn_config = Some(last);
    let settings = claude_settings(&[("permission_mode", "plan")]);
    let form = Setup::repos(vec![r1.clone()])
        .settings(settings.clone())
        .open(&mut BranchCache::default())
        .0;
    assert_eq!(provider_of(&form), Some(text("deepseek")));
    assert_eq!(
        form.option_value("permission_mode"),
        Some(text("accept_edits")),
        "every field of the agent follows its last spawn"
    );

    let mut form = Setup::repos(vec![repo("r0"), r1])
        .settings(settings)
        .open(&mut BranchCache::default())
        .0;
    assert_eq!(provider_of(&form), Some(text("anthropic")));
    assert_eq!(form.option_value("permission_mode"), Some(text("plan")));
    press(
        &mut form,
        &Control::Target(Target::repo(&HostKey::Local, "r1")),
    );
    assert_eq!(
        provider_of(&form),
        Some(text("deepseek")),
        "a target switch follows the new target's last spawn"
    );
    press(&mut form, &choice("provider", "anthropic"));
    press(
        &mut form,
        &Control::Target(Target::repo(&HostKey::Local, "r0")),
    );
    press(
        &mut form,
        &Control::Target(Target::repo(&HostKey::Local, "r1")),
    );
    assert_eq!(
        provider_of(&form),
        Some(text("anthropic")),
        "a chosen provider holds across target switches"
    );
}

/// The provider a dialog over `last` opens on, with a `DeepSeek`
/// Settings value.
fn seeded_over_deepseek_default(last: SpawnConfig) -> Option<OptionValue> {
    let mut r1 = repo("r1");
    r1.last_spawn_config = Some(last);
    let mut form = Setup::repos(vec![r1])
        .settings(provider_setting("deepseek"))
        .open(&mut BranchCache::default())
        .0;
    press(&mut form, &Control::Runtime(Runtime::Agent(claude_id())));
    provider_of(&form)
}

#[test]
fn a_plain_shell_duplicate_keeps_the_targets_last_spawn_values() {
    let mut r1 = repo("r1");
    let mut last = deepseek_config("interactive");
    if let Some(selection) = &mut last.agent {
        selection
            .options
            .insert("permission_mode".to_owned(), text("accept_edits"));
    }
    r1.last_spawn_config = Some(last);
    let mut form = duplicate_on(
        &duplicate_setup(r1),
        stored_config(&json!({ "mode": "plain_shell", "agent": null })),
    )
    .0;
    press(&mut form, &Control::Runtime(Runtime::Agent(claude_id())));
    assert_eq!(provider_of(&form), Some(text("deepseek")));
    assert_eq!(
        form.option_value("permission_mode"),
        Some(text("accept_edits")),
        "the last spawn's value, not the Settings value"
    );
}

#[test]
fn an_offline_groups_note_says_it_is_offline() {
    let offline = TargetGroup {
        host: HostKey::Remote("box".to_owned()),
        label: "lab".to_owned(),
        offline: true,
        targets: Vec::new(),
    };
    assert_eq!(offline.no_repos_note(), "lab is offline");

    let online = TargetGroup {
        offline: false,
        ..offline
    };
    assert_eq!(online.no_repos_note(), "No repos on lab yet.");
}

#[test]
fn a_target_switch_reseeds_the_fields_the_user_did_not_set() {
    let mut r1 = repo("r1");
    let mut last = deepseek_config("interactive");
    if let Some(selection) = &mut last.agent {
        selection
            .options
            .insert("permission_mode".to_owned(), text("plan"));
    }
    r1.last_spawn_config = Some(last);
    let mut form = Setup::repos(vec![repo("r0"), r1])
        .open(&mut BranchCache::default())
        .0;
    press(&mut form, &Control::AdvancedToggle);
    form.edit_option_text("model", "mine");
    press(
        &mut form,
        &Control::Target(Target::repo(&HostKey::Local, "r1")),
    );
    assert_eq!(provider_of(&form), Some(text("deepseek")));
    assert_eq!(form.option_value("permission_mode"), Some(text("plan")));
    assert_eq!(
        form.option_value("model"),
        Some(text("mine")),
        "the typed model stays"
    );
}

#[test]
fn a_plain_shell_duplicate_does_not_pin_the_provider() {
    let setup = duplicate_setup(repo("r1")).settings(provider_setting("deepseek"));
    let mut form = duplicate_on(
        &setup,
        stored_config(&json!({ "mode": "plain_shell", "agent": null })),
    )
    .0;
    assert_eq!(form.runtime(), Runtime::PlainShell);
    press(&mut form, &Control::Runtime(Runtime::Agent(claude_id())));
    assert_eq!(
        provider_of(&form),
        Some(text("deepseek")),
        "a plain shell's Anthropic options do not pin the provider"
    );
}

#[test]
fn a_last_anthropic_spawn_beats_a_deepseek_default() {
    assert_eq!(
        seeded_over_deepseek_default(config("claude", "interactive")),
        Some(text("anthropic")),
        "a Claude last spawn with no provider field went to Anthropic"
    );
    let mut unknown = config("claude", "interactive");
    unknown.agent = Some(AgentSelection {
        agent: claude_id(),
        options: OptionValues::from([("provider".to_owned(), text("bedrock"))]),
    });
    assert_eq!(
        seeded_over_deepseek_default(unknown),
        Some(text("anthropic")),
        "an unknown last provider counts as Anthropic"
    );
    assert_eq!(
        seeded_over_deepseek_default(config("claude", "plain_shell")),
        Some(text("deepseek")),
        "a plain-shell last spawn leaves the default"
    );
}

#[test]
fn a_plain_shell_sends_no_provider() {
    let mut form = Setup::repos(vec![repo("r1")])
        .settings(provider_setting("deepseek"))
        .open(&mut BranchCache::default())
        .0;
    press(&mut form, &Control::Runtime(Runtime::PlainShell));
    assert_eq!(provider_of(&form), None, "a plain shell hides the row");
    assert_eq!(provider_stops(&form), Vec::<Control>::new());
    assert_eq!(
        sent_provider(&form),
        None,
        "a plain shell carries no agent options"
    );
    press(&mut form, &Control::Runtime(Runtime::Agent(claude_id())));
    assert_eq!(sent_provider(&form).as_deref(), Some("deepseek"));
}

#[test]
fn switching_claude_shell_claude_keeps_the_choice() {
    let mut form = open_repo(repo("r1"));
    press(&mut form, &choice("provider", "deepseek"));
    press(&mut form, &Control::Runtime(Runtime::PlainShell));
    press(&mut form, &Control::Runtime(Runtime::Agent(claude_id())));
    assert_eq!(provider_of(&form), Some(text("deepseek")));
    assert_eq!(sent_provider(&form).as_deref(), Some("deepseek"));
}

#[test]
fn deepseek_hides_the_alias_chips_and_sets_the_placeholder() {
    let model = |form: &SpawnForm| {
        form.option_fields()
            .into_iter()
            .find(|field| field.id == "model")
            .map(|field| field.editor)
    };
    let mut form = open_repo(repo("r1"));
    press(&mut form, &Control::AdvancedToggle);
    assert_eq!(
        model(&form),
        Some(FieldEditor::Model {
            placeholder: Some("CLI default".to_owned()),
            suggestions: ["fable", "opus", "sonnet", "haiku"]
                .map(str::to_owned)
                .to_vec(),
        })
    );
    press(&mut form, &choice("provider", "deepseek"));
    assert_eq!(
        model(&form),
        Some(FieldEditor::Model {
            placeholder: Some("deepseek-flash".to_owned()),
            suggestions: Vec::new(),
        })
    );
    assert!(!form.controls().contains(&Control::FieldSuggestion {
        field: "model".to_owned(),
        value: "opus".to_owned(),
    }));
    press(&mut form, &Control::Runtime(Runtime::PlainShell));
    assert_eq!(model(&form), None, "a plain shell has no model field");
}
