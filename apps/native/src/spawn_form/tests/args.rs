//! The extra arguments, the permission mode and the model in the request.

use super::*;

#[test]
fn extra_args_split_by_shell_words_into_the_request() {
    let mut form = ready_form();
    assert!(form.args_shown() && form.args_supported());
    form.edit_args(r#"--a b "c d""#);
    assert_eq!(form.args_note(), None);
    assert_eq!(request_of(&form).extra_args, strings(&["--a", "b", "c d"]));
    form.edit_args("   ");
    assert_eq!(form.args_note(), None, "blank is no arguments");
    assert_eq!(request_of(&form).extra_args, Vec::<String>::new());
    assert!(form.can_submit());
}

#[test]
fn an_unclosed_quote_shows_the_note_and_blocks_spawn() {
    let mut form = ready_form();
    assert!(form.can_submit());
    form.edit_args(r#"--name "a b"#);
    assert_eq!(form.args_note(), Some(ArgsNote::UnclosedQuote));
    assert_eq!(
        ArgsNote::UnclosedQuote.text(),
        "The extra arguments have an unclosed quote."
    );
    assert!(!form.can_submit(), "Spawn waits for the quote to close");
    assert!(!form.controls().contains(&Control::Submit));
}

#[test]
fn a_plain_shell_hides_the_extra_args_and_sends_none() {
    let mut form = ready_form();
    form.edit_args("--debug");
    press(&mut form, &Control::AdvancedToggle);
    assert!(form.controls().contains(&Control::Args));
    press(&mut form, &Control::Runtime(Runtime::PlainShell));
    assert!(!form.args_shown());
    assert_eq!(form.args_note(), None, "a hidden field shows no note");
    assert!(form.can_submit(), "a hidden field blocks nothing");
    assert!(!form.controls().contains(&Control::Args));
    assert_eq!(request_of(&form).extra_args, Vec::<String>::new());
    press(&mut form, &Control::Runtime(Runtime::Agent(claude_id())));
    assert_eq!(form.args_text(), "--debug", "the text is kept");
}

#[test]
fn a_host_without_the_feature_disables_the_extra_args_and_sends_none() {
    let mut form = ready_form();
    for host in &mut form.hosts {
        host.extra_args = false;
    }
    form.edit_args("--debug");
    press(&mut form, &Control::AdvancedToggle);
    assert!(!form.args_supported());
    assert_eq!(form.args_note(), Some(ArgsNote::HostTooOld));
    assert_eq!(
        ArgsNote::HostTooOld.text(),
        "This host is too old for extra arguments."
    );
    assert!(form.can_submit(), "the note does not block Spawn");
    assert!(
        !form.controls().contains(&Control::Args),
        "nothing to type in"
    );
    assert_eq!(request_of(&form).extra_args, Vec::<String>::new());
}

#[test]
fn plain_shell_clears_to_interactive_and_sends_no_agent_extras() {
    let mut form = ready_form();
    form.edit_option_text("model", "opus");
    press(&mut form, &Control::AdvancedToggle);
    press(&mut form, &choice("permission_mode", "plan"));
    press(&mut form, &Control::EnvAdd);
    form.edit_env_key(0, "FOO");
    form.edit_env_value(0, "1");
    press(&mut form, &Control::Runtime(Runtime::PlainShell));
    let ring = form.controls();
    assert!(
        !ring.iter().any(|c| matches!(
            c,
            Control::FieldText(_) | Control::FieldSuggestion { .. } | Control::FieldChoice { .. }
        )),
        "no agent controls for a plain shell: {ring:?}"
    );
    assert!(ring.contains(&Control::EnvKey(0)), "env vars stay");
    let request = request_of(&form);
    assert_eq!(request.mode, SessionMode::PlainShell);
    assert_eq!(request.initial_prompt, None);
    assert_eq!(request.agent, None);
    assert_eq!(request.extra_env, env(&[("FOO", "1")]));

    press(&mut form, &Control::Runtime(Runtime::Agent(claude_id())));
    assert_eq!(
        request_of(&form).mode,
        SessionMode::Interactive,
        "an agent after a plain shell runs interactive"
    );
}

#[test]
fn a_bypass_choice_sends_the_derived_flag() {
    let mut form = ready_form();
    press(&mut form, &Control::AdvancedToggle);
    press(&mut form, &choice("permission_mode", "accept-edits"));
    assert!(
        !request_of(&form).dangerously_skip_permissions,
        "another mode sends no flag"
    );
    press(&mut form, &choice("permission_mode", "bypass-permissions"));
    let request = request_of(&form);
    assert_eq!(mode_of(&request).as_deref(), Some("bypass_permissions"));
    assert!(
        request.dangerously_skip_permissions,
        "the bypass choice sends the flag older daemons read"
    );
}

#[test]
fn model_trimmed_and_empty_is_none() {
    let mut form = ready_form();
    assert_eq!(model_of(&request_of(&form)), None);
    form.edit_option_text("model", "  claude-opus-4  ");
    assert_eq!(
        model_of(&request_of(&form)).as_deref(),
        Some("claude-opus-4")
    );
    form.edit_option_text("model", "   ");
    assert_eq!(model_of(&request_of(&form)), None);
}

#[test]
fn alias_chip_sets_model() {
    let mut form = ready_form();
    press(&mut form, &Control::AdvancedToggle);
    let ring = form.controls();
    let chip = |alias: &str| Control::FieldSuggestion {
        field: "model".to_owned(),
        value: alias.to_owned(),
    };
    for alias in ["opus", "sonnet", "haiku"] {
        assert!(ring.contains(&chip(alias)), "{alias} chip");
    }
    form.edit_option_text("model", "something");
    press(&mut form, &chip("haiku"));
    assert_eq!(form.option_value("model"), Some(text("haiku")));
    assert_eq!(model_of(&request_of(&form)).as_deref(), Some("haiku"));
    press(&mut form, &choice("provider", "deepseek"));
    assert!(
        !form
            .controls()
            .iter()
            .any(|c| matches!(c, Control::FieldSuggestion { .. })),
        "claude aliases only on Anthropic"
    );
    assert!(
        form.controls()
            .contains(&Control::FieldText("model".to_owned()))
    );
    assert_eq!(form.option_value("model"), Some(text("haiku")));
}
