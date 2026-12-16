//! The focus ring, and the Target list: its keys, query and highlight.

use super::*;

#[test]
fn focus_ring_wraps_both_ways() {
    let mut form = open_repo(repo("r1"));
    assert_eq!(form.focused(), Control::Branch, "the branch field first");
    let ring = form.controls();
    assert_eq!(
        ring,
        [
            Control::Close,
            Control::TargetField,
            Control::Runtime(Runtime::Agent(claude_id())),
            Control::Runtime(Runtime::PlainShell),
            choice("provider", "anthropic"),
            choice("provider", "deepseek"),
            Control::OpenIn(OpenChoice::CurrentTab),
            Control::OpenIn(OpenChoice::NewTab),
            Control::UseWorktree,
            Control::Mode(WorktreeMode::New),
            Control::Mode(WorktreeMode::Existing),
            Control::Branch,
            Control::Random,
            Control::Base,
            Control::AdvancedToggle,
            Control::Cancel,
        ]
    );
    form.move_focus(true);
    assert_eq!(form.focused(), Control::Random);
    form.set_focus(Control::Cancel);
    form.move_focus(true);
    assert_eq!(form.focused(), Control::Close, "wraps forward");
    form.move_focus(false);
    assert_eq!(form.focused(), Control::Cancel, "and back");
}

/// A form on This PC's `r0` of repos `r0`, `r1` and `r2`.
fn three_repos() -> SpawnForm {
    Setup::repos(vec![repo("r0"), repo("r1"), repo("r2")])
        .open(&mut BranchCache::default())
        .0
}

fn local(id: &str) -> Target {
    Target::repo(&HostKey::Local, id)
}

#[test]
fn the_target_list_opens_on_the_chosen_target_and_clamps_up_and_down() {
    let mut form = three_repos();
    assert!(!form.target_list_open(), "closed until pressed");
    assert_eq!(form.target_highlight(), None);

    press(&mut form, &Control::TargetField);
    assert!(form.target_list_open());
    assert_eq!(
        form.target_highlight(),
        Some(local("r0")),
        "on the chosen one"
    );
    form.target_list_nav(false);
    assert_eq!(
        form.target_highlight(),
        Some(local("r0")),
        "Up stops at the first"
    );
    form.target_list_nav(true);
    form.target_list_nav(true);
    form.target_list_nav(true);
    assert_eq!(
        form.target_highlight(),
        Some(local("r2")),
        "Down stops at the last"
    );
    assert_eq!(form.target(), &local("r0"), "moving picks nothing");

    press(&mut form, &Control::TargetField);
    assert!(!form.target_list_open(), "a second press closes it");
    form.target_list_nav(true);
    assert!(form.target_list_open(), "Down opens a closed list");
    assert_eq!(form.target_highlight(), Some(local("r0")));
}

#[test]
fn the_target_highlight_follows_its_target_when_the_list_changes() {
    let mut form = three_repos();
    let mut cache = BranchCache::default();
    press(&mut form, &Control::TargetField);
    form.target_list_nav(true);
    assert_eq!(form.target_highlight(), Some(local("r1")));

    let ahead = this_pc(
        vec![repo("a0"), repo("r0"), repo("r1"), repo("r2")],
        Vec::new(),
    );
    form.set_registry(ahead, &mut cache, Instant::now());
    assert_eq!(
        form.target_highlight(),
        Some(local("r1")),
        "a repo added ahead of it leaves the highlight on r1"
    );
    let picked = form
        .enter_target_list(&mut cache, Instant::now())
        .map(|_| form.target().clone());
    assert_eq!(
        picked,
        Some(local("r1")),
        "Enter picks what was highlighted"
    );
}

#[test]
fn a_highlighted_target_that_leaves_the_list_gives_way_to_the_chosen_one() {
    let mut form = three_repos();
    let mut cache = BranchCache::default();
    press(&mut form, &Control::TargetField);
    form.target_list_nav(true);
    form.target_list_nav(true);
    assert_eq!(form.target_highlight(), Some(local("r2")));

    let without = this_pc(vec![repo("r0"), repo("r1")], Vec::new());
    form.set_registry(without, &mut cache, Instant::now());
    assert_eq!(
        form.target_highlight(),
        Some(local("r0")),
        "back on the chosen target, not on whatever took r2's place"
    );
    form.target_list_nav(true);
    assert_eq!(form.target_highlight(), Some(local("r1")));
}

#[test]
fn enter_picks_the_highlighted_target_as_its_button_did() {
    let mut form = three_repos();
    let mut cache = BranchCache::default();
    assert!(
        form.enter_target_list(&mut cache, Instant::now()).is_none(),
        "Enter with the list closed is the dialog's"
    );
    press(&mut form, &Control::TargetField);
    form.target_list_nav(true);
    let messages = form
        .enter_target_list(&mut cache, Instant::now())
        .expect("Enter picks while the list shows");

    assert_eq!(form.target(), &local("r1"));
    assert!(!form.target_list_open(), "a pick closes the list");
    assert_eq!(
        form.focused(),
        Control::TargetField,
        "the field keeps the focus"
    );
    assert!(
        messages
            .iter()
            .any(|msg| matches!(msg, ClientMessage::ListBranches { repo_id } if repo_id == "r1")),
        "the new target's branches are asked for: {messages:?}"
    );

    press(&mut form, &Control::Target(local("r2")));
    assert_eq!(form.target(), &local("r2"), "a row press picks too");
    assert_eq!(form.focused(), Control::TargetField);
}

#[test]
fn esc_closes_the_target_list_and_keeps_the_target() {
    let mut form = three_repos();
    press(&mut form, &Control::TargetField);
    form.target_list_nav(true);
    assert!(form.escape_target_list(), "Esc closes the open list");
    assert!(!form.target_list_open());
    assert_eq!(
        form.target(),
        &local("r0"),
        "the highlighted row is not picked"
    );
    assert!(
        !form.escape_target_list(),
        "a closed list leaves Esc to the dialog"
    );
}

#[test]
fn the_target_list_steps_over_host_headers_and_offline_hosts() {
    let mut setup = Setup::repos(vec![repo("r1")]);
    let mut offline = box_inputs(&["r2"], agent_registry::descriptors(), BTreeMap::new());
    offline.offline = true;
    let mut lab = box_inputs(&["r3"], agent_registry::descriptors(), BTreeMap::new());
    lab.host = HostKey::Remote("lab".to_owned());
    lab.label = "lab".to_owned();
    setup.others = vec![offline, lab];
    let (mut form, _) = setup.open(&mut BranchCache::default());
    let lab_r3 = Target::repo(&HostKey::Remote("lab".to_owned()), "r3");

    press(&mut form, &Control::TargetField);
    form.target_list_nav(true);
    assert_eq!(
        form.target_highlight(),
        Some(lab_r3.clone()),
        "Down goes from This PC's repo past the headers and the offline host"
    );
    form.target_list_nav(true);
    assert_eq!(form.target_highlight(), Some(lab_r3));
    form.target_list_nav(false);
    assert_eq!(form.target_highlight(), Some(local("r1")));
}

/// A form on This PC's repos named `names`, its Target list open.
fn open_list_of(names: &[&str]) -> SpawnForm {
    let mut form = Setup::repos(names.iter().map(|name| repo(name)).collect())
        .open(&mut BranchCache::default())
        .0;
    press(&mut form, &Control::TargetField);
    assert!(form.target_list_open());
    form
}

#[test]
fn query_ya_finds_workspace_yaat() {
    let mut setup = Setup::repos(vec![repo("r0"), repo("r1")]);
    setup.workspaces = vec![workspace("yaat", &["r0", "r1"])];
    let (mut form, _) = setup.open(&mut BranchCache::default());
    press(&mut form, &Control::TargetField);

    form.edit_target_query("ya");
    let yaat = Target::workspace(&HostKey::Local, "yaat");
    assert_eq!(form.filtered_targets(), std::slice::from_ref(&yaat));
    assert_eq!(form.target_highlight(), Some(yaat));
    assert_eq!(form.target_query(), "ya");
    assert_eq!(
        form.targets().len(),
        3,
        "the unfiltered set keeps every target"
    );
}

#[test]
fn query_ignores_kind_tag_and_host_suffix() {
    let mut setup = Setup::repos(vec![repo("r0")]);
    setup.workspaces = vec![workspace("w1", &["r0"])];
    setup.others = vec![box_inputs(
        &["r2"],
        agent_registry::descriptors(),
        BTreeMap::new(),
    )];
    let (mut form, _) = setup.open(&mut BranchCache::default());
    press(&mut form, &Control::TargetField);
    assert_eq!(
        form.labelled(&Target::repo(&box_host(), "r2"), true),
        "[REPO]  r2 · box",
        "the label carries a tag and a host suffix"
    );

    for query in ["[", "repo", "ws", "repos", "(1", "·", "r2 ·"] {
        form.edit_target_query(query);
        assert!(
            form.filtered_targets().is_empty(),
            "{query:?} matches no name: {:?}",
            form.filtered_targets()
        );
    }
    form.edit_target_query("w1");
    assert_eq!(
        form.filtered_targets(),
        [Target::workspace(&HostKey::Local, "w1")],
        "the bare name matches"
    );
}

#[test]
fn query_matches_host_name_after_names() {
    let mut setup = Setup::repos(vec![repo("r0")]);
    setup.others = vec![box_inputs(
        &["r9", "boxer"],
        agent_registry::descriptors(),
        BTreeMap::new(),
    )];
    let (mut form, _) = setup.open(&mut BranchCache::default());
    press(&mut form, &Control::TargetField);

    form.edit_target_query("box");
    assert_eq!(
        form.filtered_targets(),
        [
            Target::repo(&box_host(), "boxer"),
            Target::repo(&box_host(), "r9")
        ],
        "the name's match first, then the target found by its host's name"
    );
    let groups = form.filtered_target_groups();
    assert_eq!(
        groups.iter().map(|g| g.label.as_str()).collect::<Vec<_>>(),
        ["box"],
        "This PC, with no match, is left out"
    );
}

#[test]
fn highlight_moves_to_best_match_after_edit() {
    let mut form = open_list_of(&["photo", "beta-tools", "tool"]);
    assert_eq!(form.target_highlight(), Some(local("photo")));

    form.edit_target_query("to");
    assert_eq!(
        form.filtered_targets(),
        [local("tool"), local("beta-tools"), local("photo")],
        "whole prefix, word prefix, substring"
    );
    assert_eq!(form.target_highlight(), Some(local("tool")));
    form.edit_target_query("ph");
    assert_eq!(form.target_highlight(), Some(local("photo")));
}

#[test]
fn nav_moves_through_filtered_list() {
    let mut form = open_list_of(&["a1", "b1", "a2", "a3"]);
    form.edit_target_query("a");
    assert_eq!(
        form.filtered_targets(),
        [local("a1"), local("a2"), local("a3")]
    );
    assert_eq!(form.target_highlight(), Some(local("a1")));
    form.target_list_nav(true);
    assert_eq!(form.target_highlight(), Some(local("a2")), "b1 is skipped");
    form.target_list_nav(true);
    form.target_list_nav(true);
    assert_eq!(form.target_highlight(), Some(local("a3")), "Down clamps");
    form.target_list_nav(false);
    form.target_list_nav(false);
    form.target_list_nav(false);
    assert_eq!(form.target_highlight(), Some(local("a1")), "Up clamps");
    assert!(form.hover_target(&local("a3")));
    assert_eq!(form.target_highlight(), Some(local("a3")));
    assert!(
        !form.hover_target(&local("b1")),
        "a target narrowed away is not hovered"
    );
}

#[test]
fn hover_after_query_edit_targets_the_hovered_row() {
    let mut form = open_list_of(&["a1", "b1", "a2"]);
    assert_eq!(form.filtered_targets()[2], local("a2"));
    form.edit_target_query("a");
    assert!(
        form.hover_target(&local("a2")),
        "a2's row, drawn third before the edit, is second now"
    );
    assert_eq!(form.target_highlight(), Some(local("a2")));
    assert!(
        !form.hover_target(&local("b1")),
        "b1's row, drawn before the edit, is no longer listed"
    );
    assert_eq!(form.target_highlight(), Some(local("a2")));
}

#[test]
fn enter_picks_filtered_highlight() {
    let mut form = open_list_of(&["a1", "b1", "a2"]);
    let mut cache = BranchCache::default();
    form.edit_target_query("a");
    form.target_list_nav(true);
    let messages = form
        .enter_target_list(&mut cache, Instant::now())
        .expect("Enter picks while the list shows");
    assert_eq!(form.target(), &local("a2"));
    assert!(!form.target_list_open());
    assert_eq!(form.target_query(), "", "a pick clears the query");
    assert!(
        messages
            .iter()
            .any(|msg| matches!(msg, ClientMessage::ListBranches { repo_id } if repo_id == "a2")),
        "{messages:?}"
    );
}

#[test]
fn escape_clears_query_then_closes() {
    let mut form = open_list_of(&["a1", "b1", "a2"]);
    form.edit_target_query("b");
    assert_eq!(form.target_highlight(), Some(local("b1")));

    assert!(form.escape_target_list(), "the first Esc is the list's");
    assert!(form.target_list_open(), "and keeps it open");
    assert_eq!(form.target_query(), "");
    assert_eq!(form.filtered_targets().len(), 3, "every target again");
    assert_eq!(form.target_highlight(), Some(local("a1")));

    assert!(form.escape_target_list(), "the second Esc closes it");
    assert!(!form.target_list_open());
    assert!(!form.escape_target_list(), "then Esc is the dialog's");

    press(&mut form, &Control::TargetField);
    form.edit_target_query("a");
    assert!(form.close_target_list());
    assert_eq!(form.target_query(), "", "closing clears the query");
    form.edit_target_query("b");
    assert_eq!(form.target_query(), "", "a closed list takes no query");
    press(&mut form, &Control::TargetField);
    assert_eq!(form.target_query(), "", "it reopens with none");
    assert_eq!(form.filtered_targets().len(), 3);
}

#[test]
fn query_letters_of_this_pc_do_not_match_local_targets() {
    let mut form = open_list_of(&["a1", "b1"]);
    for query in ["this", "pc", "This PC", "hi"] {
        form.edit_target_query(query);
        assert_eq!(
            form.filtered_targets(),
            [] as [Target; 0],
            "{query:?} is in This PC's name, not a target's"
        );
    }
}

#[test]
fn highlight_goes_to_best_match_across_hosts() {
    let mut setup = Setup::repos(vec![repo("my-yaat-tools")]);
    setup.others = vec![box_inputs(
        &["yaat"],
        agent_registry::descriptors(),
        BTreeMap::new(),
    )];
    let (mut form, _) = setup.open(&mut BranchCache::default());
    press(&mut form, &Control::TargetField);

    form.edit_target_query("yaat");
    let on_box = Target::repo(&box_host(), "yaat");
    assert_eq!(
        form.filtered_targets(),
        [local("my-yaat-tools"), on_box.clone()],
        "the groups keep their host order"
    );
    assert_eq!(
        form.target_highlight(),
        Some(on_box),
        "the whole prefix on box beats the word prefix on This PC"
    );
}

#[test]
fn whitespace_only_query_keeps_highlight() {
    let mut form = open_list_of(&["a1", "b1"]);
    form.target_list_nav(true);
    assert_eq!(form.target_highlight(), Some(local("b1")));

    form.edit_target_query("  ");
    assert_eq!(form.target_highlight(), Some(local("b1")), "no edit");
    assert_eq!(form.filtered_targets().len(), 2);
    assert!(form.escape_target_list());
    assert!(!form.target_list_open(), "one Esc closes the list");

    press(&mut form, &Control::TargetField);
    form.edit_target_query("b");
    form.edit_target_query("b ");
    assert_eq!(form.target_highlight(), Some(local("b1")));
    form.target_list_nav(false);
    form.edit_target_query(" b");
    assert_eq!(
        form.target_highlight(),
        Some(local("b1")),
        "the same trimmed query moves nothing"
    );
}

#[test]
fn no_match_has_no_pickable_row() {
    let mut form = open_list_of(&["a1", "b1"]);
    let mut cache = BranchCache::default();
    form.edit_target_query("zzz");
    assert_eq!(form.filtered_targets(), [] as [Target; 0]);
    assert_eq!(form.filtered_target_groups(), [] as [TargetGroup; 0]);
    assert_eq!(form.target_highlight(), None);
    form.target_list_nav(true);
    assert_eq!(form.target_highlight(), None, "Down finds nothing");
    assert!(!form.hover_target(&local("a1")));
    let entered = form.enter_target_list(&mut cache, Instant::now());
    assert!(
        entered.as_ref().is_some_and(Vec::is_empty),
        "Enter is the list's and picks nothing: {entered:?}"
    );
    assert!(form.target_list_open(), "the list stays");
    assert_eq!(form.target(), &local("a1"));
}
