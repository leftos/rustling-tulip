//! The environment rows: keys, secrets, notes and the name list.

use super::*;

#[test]
fn env_rows_validate_key_and_duplicates() {
    let mut form = ready_form();
    press(&mut form, &Control::AdvancedToggle);
    for _ in 0..4 {
        press(&mut form, &Control::EnvAdd);
    }
    form.edit_env_key(0, " FOO ");
    form.edit_env_value(0, " a ");
    form.edit_env_key(1, "1BAD");
    form.edit_env_key(2, "FOO");
    form.edit_env_value(2, "b");
    form.edit_env_key(3, "FOO");
    assert_eq!(form.env_problem(0), None, "the first occurrence is fine");
    assert_eq!(form.env_problem(1), Some(EnvProblem::InvalidKey));
    assert_eq!(form.env_problem(2), Some(EnvProblem::Duplicate));
    assert_eq!(form.env_problem(3), Some(EnvProblem::Duplicate));
    assert_eq!(
        EnvProblem::InvalidKey.message(),
        "Key must match [A-Za-z_][A-Za-z0-9_]*"
    );
    assert_eq!(EnvProblem::Duplicate.message(), "Duplicate key");
    assert!(!form.can_submit());

    form.edit_env_key(1, "_OK1");
    form.edit_env_key(2, "BAR");
    form.edit_env_key(3, "baz");
    assert!(form.can_submit());
    assert_eq!(
        request_of(&form).extra_env,
        env(&[("FOO", " a "), ("_OK1", ""), ("BAR", "b"), ("baz", "")]),
        "keys trimmed, values as typed, in row order"
    );
    press(&mut form, &Control::EnvRemove(1));
    assert_eq!(
        request_of(&form).extra_env,
        env(&[("FOO", " a "), ("BAR", "b"), ("baz", "")])
    );
    assert_eq!(form.focused(), Control::EnvAdd);
}

/// A ready form with Advanced open and one env row per `(key, value)`.
fn env_form(rows: &[(&str, &str)]) -> SpawnForm {
    let mut form = ready_form();
    press(&mut form, &Control::AdvancedToggle);
    for (i, (key, value)) in rows.iter().enumerate() {
        press(&mut form, &Control::EnvAdd);
        form.edit_env_key(i, key);
        form.edit_env_value(i, value);
    }
    form
}

const SEALED: &str = "${secret:0123456789abcdef0123456789abcdef}";

#[test]
fn the_secret_toggle_follows_the_key_until_touched() {
    let mut form = env_form(&[("", "")]);
    assert!(!form.env_rows()[0].secret, "an empty key is not a secret");
    for (key, secret) in [
        ("API", false),
        ("API_TOKEN", true),
        (" db_password ", true),
        ("TOKENIZER_PATH", false),
        ("KEYBOARD", false),
    ] {
        form.edit_env_key(0, key);
        assert_eq!(form.env_rows()[0].secret, secret, "{key:?}");
    }
    form.edit_env_key(0, "API_TOKEN");
    assert!(form.env_secret_shown(0), "a literal row shows the toggle");
    assert!(form.controls().contains(&Control::EnvSecret(0)));
    press(&mut form, &Control::EnvSecret(0));
    assert!(!form.env_rows()[0].secret, "the press turns it off");
    form.edit_env_key(0, "API_TOKEN_2");
    assert!(!form.env_rows()[0].secret, "a touched toggle stays off");
    form.edit_env_key(0, "PLAIN");
    press(&mut form, &Control::EnvSecret(0));
    form.edit_env_key(0, "STILL_PLAIN");
    assert!(form.env_rows()[0].secret, "and stays on once ticked");
    assert_eq!(
        Control::EnvSecret(0).selector(),
        "spawn-env-secret-0",
        "its selector"
    );
}

#[test]
fn a_ticked_row_key_is_in_secret_env_keys() {
    let mut form = env_form(&[
        (" API_TOKEN ", "t0k"),
        ("GH_PAT", "ghp_x"),
        ("LEVEL", "3"),
        ("EMPTY_KEY", ""),
        ("REF_TOKEN", "${env:REF_TOKEN}"),
    ]);
    press(&mut form, &Control::EnvSecret(1));
    let request = request_of(&form);
    assert_eq!(
        request.secret_env_keys,
        ["API_TOKEN".to_owned(), "GH_PAT".to_owned()],
        "ticked non-empty literal rows only, keys trimmed, in row order"
    );
    assert_eq!(request.extra_env.len(), 5, "every row is still sent");
    press(&mut form, &Control::EnvSecret(1));
    assert_eq!(request_of(&form).secret_env_keys, ["API_TOKEN".to_owned()]);
}

#[test]
fn an_unticked_pattern_row_is_not_listed_but_warned() {
    let mut form = env_form(&[("EXAMPLE_API_KEY", "sk-example-x")]);
    assert_eq!(form.env_row_note(0), Some(EnvRowNote::Saved));
    press(&mut form, &Control::EnvSecret(0));
    assert!(request_of(&form).secret_env_keys.is_empty(), "not listed");
    assert_eq!(
        form.env_row_note(0),
        Some(EnvRowNote::PatternKeepsSecret),
        "the daemon still seals it by its name"
    );
    assert!(EnvRowNote::PatternKeepsSecret.is_warning());
    assert!(!form.env_value_masked(0), "a row turned off unmasks");
    assert!(!form.controls().contains(&Control::EnvReveal(0)));
    assert_eq!(form.env_problem(0), None, "a warning is not a problem");
    assert!(form.can_submit());
}

#[test]
fn env_row_notes_by_kind() {
    let mut form = env_form(&[
        ("API_TOKEN", "t0k"),
        ("DB_PASSWORD", "hunter2"),
        ("LEVEL", "3"),
        ("API_TOKEN_REF", "${env:API_TOKEN}"),
        ("SEALED_KEY", SEALED),
        ("MY_SECRET", ""),
        ("MY_SECRET_2", "x${env:A}"),
    ]);
    press(&mut form, &Control::EnvSecret(1));
    let notes: Vec<_> = (0..7).map(|i| form.env_row_note(i)).collect();
    assert_eq!(
        notes,
        [
            Some(EnvRowNote::Saved),
            Some(EnvRowNote::PatternKeepsSecret),
            None,
            None,
            None,
            None,
            Some(EnvRowNote::Saved),
        ],
        "a ticked literal, an un-ticked pattern literal, a plain literal, two \
         references, an empty value, an embedded reference (a literal)"
    );
    assert_eq!(
        EnvRowNote::Saved.text(),
        "Saved in the host's secure store; only a reference is kept."
    );
    assert_eq!(
        EnvRowNote::PatternKeepsSecret.text(),
        "Still saved securely: the name looks like a secret."
    );
    assert!(!EnvRowNote::Saved.is_warning(), "a muted note");
    assert_eq!(form.env_row_note(7), None, "no such row");
}

#[test]
fn a_secret_reference_counts_as_a_reference() {
    let form = duplicated(stored_config(&json!({
        "extra_env": [["API_TOKEN", SEALED], ["NAME", "${secret:short}"]],
    })));
    let row = &form.env_rows()[0];
    assert!(row.is_saved_secret());
    assert!(!form.env_secret_shown(0), "no Secret toggle");
    assert!(!form.env_value_masked(0));
    assert_eq!(form.env_row_note(0), None);
    assert_eq!(
        form.env_row_controls(0),
        [
            Control::EnvKey(0),
            Control::EnvReplace(0),
            Control::EnvRemove(0)
        ],
        "Replace in place of the value"
    );
    assert!(
        !form.env_rows()[1].is_saved_secret(),
        "a malformed id is a literal"
    );
    assert!(form.env_secret_shown(1));
    let request = request_of(&form);
    assert!(
        request.secret_env_keys.is_empty(),
        "{:?}",
        request.secret_env_keys
    );
    assert_eq!(
        request.extra_env[0],
        ("API_TOKEN".to_owned(), SEALED.to_owned()),
        "the reference goes unchanged"
    );
}

#[test]
fn a_typed_secret_reference_stays_an_editable_row() {
    let mut form = env_form(&[("API_TOKEN", "")]);
    form.edit_env_value(0, SEALED);
    let row = &form.env_rows()[0];
    assert_eq!(row.origin, EnvOrigin::Typed, "typed, not prefilled");
    assert!(!row.is_saved_secret());
    assert_eq!(
        form.env_row_controls(0),
        [
            Control::EnvKey(0),
            Control::EnvValue(0),
            Control::EnvRemove(0)
        ],
        "the value field stays; no toggle, no Show"
    );
    assert!(!form.env_value_masked(0), "a reference shows");
    assert_eq!(form.env_row_note(0), None);
    let request = request_of(&form);
    assert_eq!(
        request.extra_env,
        env(&[("API_TOKEN", SEALED)]),
        "sent verbatim"
    );
    assert_eq!(request.secret_env_keys, Vec::<String>::new());
    press(&mut form, &Control::EnvReplace(0));
    assert_eq!(
        form.env_rows()[0].value,
        SEALED,
        "Replace does nothing here"
    );
}

#[test]
fn a_key_edit_that_turns_secret_on_masks_again() {
    let mut form = env_form(&[("API_TOKEN", "t0k")]);
    press(&mut form, &Control::EnvReveal(0));
    assert!(!form.env_value_masked(0), "revealed");
    form.edit_env_key(0, "API_TOKENX");
    assert!(!form.env_rows()[0].secret, "the key turned it off");
    assert!(!form.env_rows()[0].revealed, "and the reveal with it");
    form.edit_env_key(0, "API_TOKEN");
    assert!(form.env_rows()[0].secret);
    assert!(form.env_value_masked(0), "back on, masked again");
    press(&mut form, &Control::EnvReveal(0));
    form.edit_env_key(0, "API_TOKEN ");
    assert!(
        !form.env_value_masked(0),
        "an edit that leaves the toggle as it was keeps the reveal"
    );
}

#[test]
fn replace_clears_a_saved_secret_row_to_a_secret_literal() {
    let mut form = duplicated(stored_config(&json!({
        "extra_env": [["NAME", SEALED]],
    })));
    assert!(form.env_rows()[0].is_saved_secret());
    assert!(!form.env_rows()[0].secret, "a plain name");
    press(&mut form, &Control::EnvReplace(0));
    let row = &form.env_rows()[0];
    assert_eq!(row.value, "", "the value empties");
    assert!(row.secret && row.secret_touched, "a secret literal now");
    assert_eq!(form.focused(), Control::EnvValue(0), "ready for typing");
    assert!(form.env_value_masked(0), "typed masked");
    assert_eq!(
        form.env_row_controls(0),
        [
            Control::EnvKey(0),
            Control::EnvValue(0),
            Control::EnvReveal(0),
            Control::EnvSecret(0),
            Control::EnvRemove(0),
        ]
    );
    form.edit_env_value(0, "new-value");
    assert_eq!(request_of(&form).secret_env_keys, ["NAME".to_owned()]);
    press(&mut form, &Control::EnvReveal(0));
    assert!(!form.env_value_masked(0), "Show unmasks");
    assert!(form.env_revealed(0));
    press(&mut form, &Control::EnvReveal(0));
    assert!(form.env_value_masked(0), "Hide masks again");
    press(&mut form, &Control::EnvReplace(0));
    assert_eq!(
        form.env_rows()[0].value,
        "new-value",
        "Replace does nothing on a literal"
    );
}

/// A ready form with one env row and the daemon's names answered.
fn env_names_form() -> SpawnForm {
    let mut form = ready_form();
    press(&mut form, &Control::EnvAdd);
    let reply = DaemonMessage::EnvNames {
        names: vec![
            EnvName {
                name: "DEEPSEEK_API_KEY".to_owned(),
                scopes: vec![EnvScope::User],
            },
            EnvName {
                name: "Path".to_owned(),
                scopes: vec![EnvScope::Process, EnvScope::User, EnvScope::System],
            },
            EnvName {
                name: "ProgramFiles(x86)".to_owned(),
                scopes: vec![EnvScope::System],
            },
        ],
        request_id: Some(form.env_names_request.clone()),
    };
    assert!(
        form.on_message(&HostKey::Local, &reply).is_some(),
        "the dialog's reply"
    );
    form
}

fn env_list_labels(form: &SpawnForm, index: usize) -> Vec<(String, String)> {
    form.list_rows(ListField::EnvValue(index))
        .iter()
        .map(|row| (row.label(), row.detail().unwrap_or_default().to_owned()))
        .collect()
}

#[test]
fn dollar_in_an_empty_env_value_opens_the_name_list() {
    let mut form = env_names_form();
    let field = ListField::EnvValue(0);
    assert!(!form.list_shown(field), "closed until asked");
    form.open_list(field);
    assert!(!form.list_shown(field), "a click opens nothing");
    form.edit_env_value(0, "x");
    form.edit_env_value(0, "x$");
    assert!(!form.list_shown(field), "`$` after text opens nothing");
    form.edit_env_value(0, "");
    form.edit_env_value(0, "$");
    assert!(form.list_shown(field), "`$` into an empty value opens it");
    assert_eq!(
        env_list_labels(&form, 0),
        [
            ("DEEPSEEK_API_KEY".to_owned(), "user".to_owned()),
            ("Path".to_owned(), "process · user · system".to_owned()),
        ],
        "every referable name, each with its scopes"
    );
    assert!(form.escape_list(field), "Esc closes the list");
    assert!(!form.list_shown(field));
    assert!(
        !form.escape_list(field),
        "a closed list leaves Esc to the dialog"
    );
    form.list_nav(field, true);
    assert!(form.list_shown(field), "Down opens it");
    let mut stale = env_names_form();
    let other = DaemonMessage::EnvNames {
        names: Vec::new(),
        request_id: Some("another-dialog".to_owned()),
    };
    assert!(
        stale.on_message(&HostKey::Local, &other).is_none(),
        "another request's reply"
    );
    stale.edit_env_value(0, "$");
    assert_eq!(env_list_labels(&stale, 0).len(), 2, "names kept");
}

#[test]
fn the_name_filter_strips_the_reference_prefix() {
    let mut form = env_names_form();
    form.edit_env_value(0, "$");
    for (typed, wanted) in [
        ("$", 2),
        ("$deep", 1),
        ("${dEeP", 1),
        ("${env:PATH", 1),
        ("${env:Path}", 1),
        ("${env:", 2),
        ("$zzz", 0),
    ] {
        form.edit_env_value(0, typed);
        form.list_edited(ListField::EnvValue(0));
        assert_eq!(env_list_labels(&form, 0).len(), wanted, "{typed}");
    }
    form.edit_env_value(0, "$path");
    assert_eq!(env_list_labels(&form, 0)[0].0, "Path");
    assert!(env_list_labels(&form, 1).is_empty(), "no row 1");
}

#[test]
fn picking_a_name_writes_an_env_reference() {
    let mut cache = BranchCache::default();
    let mut form = env_names_form();
    let field = ListField::EnvValue(0);
    form.edit_env_value(0, "$");
    form.list_nav(field, true);
    assert_eq!(form.list_highlight(field), 1);
    assert!(form.enter_list(field, &mut cache), "Enter commits");
    assert_eq!(form.env_rows()[0].value, "${env:Path}");
    assert!(!form.list_shown(field), "and closes the list");
    assert!(
        !form.enter_list(field, &mut cache),
        "then Enter is the dialog's"
    );
    form.edit_env_value(0, "");
    form.edit_env_value(0, "$");
    form.pick_list(field, 0, &mut cache);
    assert_eq!(form.env_rows()[0].value, "${env:DEEPSEEK_API_KEY}");
    assert!(!form.list_shown(field));
}

#[test]
fn down_in_another_row_starts_at_the_first_name() {
    let mut cache = BranchCache::default();
    let mut form = env_names_form();
    form.edit_env_value(0, "$");
    form.list_nav(ListField::EnvValue(0), true);
    form.list_nav(ListField::EnvValue(0), true);
    assert!(form.enter_list(ListField::EnvValue(0), &mut cache));
    assert_eq!(form.env_rows()[0].value, "${env:Path}");
    press(&mut form, &Control::EnvAdd);
    let field = ListField::EnvValue(1);
    form.list_nav(field, true);
    assert!(form.list_shown(field), "Down opens the list");
    assert_eq!(form.list_highlight(field), 0, "on the first name");
    assert!(form.enter_list(field, &mut cache));
    assert_eq!(form.env_rows()[1].value, "${env:DEEPSEEK_API_KEY}");
    let back = ListField::EnvValue(0);
    form.list_nav(back, true);
    let highlighted = form.list_rows(back)[form.list_highlight(back)].label();
    assert_eq!(
        highlighted, "Path",
        "reopened on the name the value references"
    );
}

#[test]
fn a_picked_row_is_a_reference_row() {
    let mut cache = BranchCache::default();
    let mut form = env_names_form();
    press(&mut form, &Control::AdvancedToggle);
    form.edit_env_key(0, "DEEPSEEK_API_KEY");
    form.edit_env_value(0, "$");
    assert!(form.env_value_masked(0), "a secret row masks the $ too");
    assert!(form.list_shown(ListField::EnvValue(0)), "the list opens");
    assert!(form.enter_list(ListField::EnvValue(0), &mut cache));
    assert_eq!(form.env_rows()[0].value, "${env:DEEPSEEK_API_KEY}");
    assert_eq!(form.env_row_note(0), None);
    assert_eq!(form.env_problem(0), None);
    assert!(!form.env_secret_shown(0), "no Secret toggle");
    assert!(!form.env_value_masked(0), "a reference shows");
    assert!(!form.controls().contains(&Control::EnvSecret(0)));
    assert_eq!(request_of(&form).secret_env_keys, Vec::<String>::new());
}

#[test]
fn env_value_without_key_is_invalid_and_empty_row_dropped() {
    let mut form = ready_form();
    press(&mut form, &Control::EnvAdd);
    press(&mut form, &Control::EnvAdd);
    form.edit_env_value(1, "x");
    assert_eq!(form.env_problem(0), None, "an empty row is no problem");
    assert_eq!(form.env_problem(1), Some(EnvProblem::InvalidKey));
    assert!(!form.can_submit());
    form.edit_env_value(1, "");
    form.edit_env_key(1, "   ");
    assert_eq!(form.env_problem(1), None);
    assert!(form.can_submit());
    assert!(request_of(&form).extra_env.is_empty(), "empty rows dropped");
}
