//! Targets on two hosts, and a host whose registry or agents change.

use super::*;

#[test]
fn two_hosts_holding_one_repo_id_give_two_targets_and_two_cache_entries() {
    let mut setup = Setup::repos(vec![repo("r1")]);
    setup.others = vec![box_inputs(
        &["r1"],
        agent_registry::descriptors(),
        BTreeMap::new(),
    )];
    let (form, _) = setup.open(&mut BranchCache::default());
    let (local, remote) = (
        Target::repo(&HostKey::Local, "r1"),
        Target::repo(&box_host(), "r1"),
    );
    assert_eq!(form.targets(), [local.clone(), remote.clone()]);
    assert_ne!(
        Control::Target(local.clone()).selector(),
        Control::Target(remote.clone()).selector(),
        "each picker button has its own selector"
    );
    assert_eq!(form.target_label(&local), "[REPO]  r1");
    assert_eq!(
        form.target_label(&remote),
        "[REPO]  r1",
        "the group's header names the host"
    );
    let mut cache = BranchCache::default();
    cache.insert(local.clone(), "here".to_owned());
    cache.insert(remote.clone(), "there".to_owned());
    assert_eq!(cache.get(&local), Some("here"));
    assert_eq!(cache.get(&remote), Some("there"));
}

#[test]
fn a_branches_reply_from_another_host_is_ignored() {
    let mut setup = Setup::repos(vec![repo("r1")]);
    setup.others = vec![box_inputs(
        &["r1"],
        agent_registry::descriptors(),
        BTreeMap::new(),
    )];
    let (mut form, _) = setup.open(&mut BranchCache::default());
    assert_eq!(form.host(), &HostKey::Local);
    let reply = branches("r1", Some("feature"), &["feature"], &[]);
    assert!(
        form.on_message(&box_host(), &reply).is_none(),
        "the remote host's r1 is not the dialog's r1"
    );
    assert_eq!(form.current_branch(), None);
    assert!(form.on_message(&HostKey::Local, &reply).is_some());
    assert_eq!(form.current_branch(), Some("feature"));
}

#[test]
fn moving_the_target_to_another_host_takes_its_agents_and_drops_secret_rows() {
    let mut box_agent = agent_registry::descriptors()
        .into_iter()
        .next()
        .expect("the registry lists an agent");
    box_agent.id = AgentId("box-agent".to_owned());
    let remote_agents = vec![box_agent];
    let mut setup =
        Setup::repos(vec![repo("r1")]).settings(claude_settings(&[("model", "here-model")]));
    setup.others = vec![box_inputs(&["r2"], remote_agents.clone(), BTreeMap::new())];
    let (mut form, _) = setup.open(&mut BranchCache::default());
    press(&mut form, &Control::Runtime(Runtime::Agent(claude_id())));
    press(&mut form, &Control::EnvAdd);
    form.edit_env_key(0, "PLAIN");
    form.edit_env_value(0, "1");
    press(&mut form, &Control::EnvAdd);
    form.edit_env_key(1, "TOKEN");
    form.edit_env_value(1, "${secret:0123456789abcdef0123456789abcdef}");
    assert_eq!(form.env_section_note(), None);

    press(&mut form, &Control::Target(Target::repo(&box_host(), "r2")));

    assert_eq!(form.host(), &box_host());
    let runtimes: Vec<Runtime> = remote_agents
        .iter()
        .map(|d| Runtime::Agent(d.id.clone()))
        .chain([Runtime::PlainShell])
        .collect();
    assert_eq!(form.runtimes(), runtimes, "the remote host's agents");
    assert_eq!(
        form.runtime(),
        Runtime::Agent(remote_agents[0].id.clone()),
        "an agent the remote host does not list falls back to its first"
    );
    let rows: Vec<(&str, &str)> = form
        .env_rows()
        .iter()
        .map(|row| (row.key.as_str(), row.value.as_str()))
        .collect();
    assert_eq!(rows, [("PLAIN", "1")], "the plain row stays");
    assert_eq!(
        form.env_section_note(),
        Some("Secret rows were removed: they are sealed on This PC.")
    );
    form.edit_env_value(0, "2");
    assert_eq!(form.env_section_note(), None, "gone after the next edit");

    press(&mut form, &Control::EnvAdd);
    form.edit_env_key(1, "TOKEN");
    form.edit_env_value(1, "${secret:0123456789abcdef0123456789abcdef}");
    press(
        &mut form,
        &Control::Target(Target::repo(&HostKey::Local, "r1")),
    );

    assert_eq!(form.host(), &HostKey::Local);
    assert_eq!(
        form.env_section_note(),
        Some("Secret rows were removed: they are sealed on box."),
        "the note names the host the rows were sealed on"
    );
}

#[test]
fn a_known_hosts_registry_refreshes_its_agents() {
    let mut box_agent = agent_registry::descriptors()
        .into_iter()
        .next()
        .expect("the registry lists an agent");
    box_agent.id = AgentId("box-agent".to_owned());
    let remote_agents = vec![box_agent];
    let remote_runtimes: Vec<Runtime> = remote_agents
        .iter()
        .map(|d| Runtime::Agent(d.id.clone()))
        .chain([Runtime::PlainShell])
        .collect();
    let mut setup = Setup::repos(vec![repo("r1")]);
    setup.others = vec![box_inputs(&["r2"], Vec::new(), BTreeMap::new())];
    let (mut form, _) = setup.open(&mut BranchCache::default());
    press(&mut form, &Control::Target(Target::repo(&box_host(), "r2")));
    assert_eq!(
        form.runtimes(),
        [Runtime::PlainShell],
        "the host listed none when the dialog opened"
    );

    let cache = &mut BranchCache::default();
    form.set_registry(
        box_inputs(&["r2"], remote_agents.clone(), BTreeMap::new()),
        cache,
        Instant::now(),
    )
    .expect("the target stays, so the dialog stays");
    assert_eq!(
        form.runtimes(),
        remote_runtimes,
        "the target's own host lists its agents now"
    );

    press(
        &mut form,
        &Control::Target(Target::repo(&HostKey::Local, "r1")),
    );
    form.set_registry(
        box_inputs(&["r2"], Vec::new(), BTreeMap::new()),
        cache,
        Instant::now(),
    )
    .expect("the target stays, so the dialog stays");
    press(&mut form, &Control::Target(Target::repo(&box_host(), "r2")));
    assert_eq!(
        form.runtimes(),
        [Runtime::PlainShell],
        "the other host's refresh took its agents away"
    );

    form.set_registry(
        box_inputs(&["r2"], remote_agents.clone(), BTreeMap::new()),
        cache,
        Instant::now(),
    )
    .expect("the target stays, so the dialog stays");
    press(
        &mut form,
        &Control::Target(Target::repo(&HostKey::Local, "r1")),
    );
    press(&mut form, &Control::Target(Target::repo(&box_host(), "r2")));
    assert_eq!(
        form.runtimes(),
        remote_runtimes,
        "a host that reconnects while it is not the target lists its agents once picked"
    );
}

#[test]
fn set_offline_flips_only_the_flag() {
    let mut setup = Setup::repos(vec![repo("r1")]);
    setup.others = vec![box_inputs(&["r2"], Vec::new(), BTreeMap::new())];
    let (mut form, _) = setup.open(&mut BranchCache::default());
    press(&mut form, &Control::Target(Target::repo(&box_host(), "r2")));
    let target = form.target().clone();
    let slots = form.hosts.len();
    let agents = form.hosts[1].agents.clone();

    assert!(form.set_offline(&box_host(), true), "the flag changed");
    assert!(form.hosts[1].offline, "the host is marked offline");
    assert!(
        !form.set_offline(&box_host(), true),
        "a host already offline changes nothing"
    );
    assert_eq!(form.hosts.len(), slots, "no slot is added");
    assert_eq!(form.target(), &target, "the target stays");
    assert_eq!(form.hosts[1].agents, agents, "the host's agents stay");

    assert!(
        !form.set_offline(&HostKey::Remote("other".to_owned()), true),
        "an unknown host changes nothing"
    );
    assert_eq!(form.hosts.len(), slots, "and adds no slot");
    assert!(
        form.hosts
            .iter()
            .all(|h| h.host != HostKey::Remote("other".to_owned())),
        "the unknown host is still not listed"
    );
    assert!(
        form.set_offline(&box_host(), false),
        "and the flag flips back"
    );
}

#[test]
fn a_refreshed_agent_can_be_spawned() {
    let mut box_agent = agent_registry::descriptors()
        .into_iter()
        .next()
        .expect("the registry lists an agent");
    box_agent.id = AgentId("box-agent".to_owned());
    let remote_agents = vec![box_agent];
    let agent_id = AgentId("box-agent".to_owned());
    let mut setup = Setup::repos(vec![repo("r1")]);
    setup.others = vec![box_inputs(&["r2"], Vec::new(), BTreeMap::new())];
    let (mut form, _) = setup.open(&mut BranchCache::default());
    press(&mut form, &Control::Target(Target::repo(&box_host(), "r2")));
    assert_eq!(form.runtime(), Runtime::PlainShell, "the host lists none");

    form.set_registry(
        box_inputs(&["r2"], remote_agents, BTreeMap::new()),
        &mut BranchCache::default(),
        Instant::now(),
    )
    .expect("the target stays, so the dialog stays");

    assert_eq!(
        form.runtime(),
        Runtime::Agent(agent_id.clone()),
        "an untouched runtime takes the first agent the host now lists"
    );
    assert!(
        !form.option_fields().is_empty(),
        "the agent's fields are listed"
    );
    assert_eq!(
        form.build_request()
            .0
            .agent
            .map(|selection| selection.agent),
        Some(agent_id.clone()),
        "the spawn names the agent"
    );

    press(
        &mut form,
        &Control::Runtime(Runtime::Agent(agent_id.clone())),
    );
    form.set_registry(
        box_inputs(&["r2"], Vec::new(), BTreeMap::new()),
        &mut BranchCache::default(),
        Instant::now(),
    )
    .expect("the target stays, so the dialog stays");
    assert_eq!(
        form.runtime(),
        Runtime::PlainShell,
        "a chosen agent the host no longer lists is not left chosen"
    );
}
