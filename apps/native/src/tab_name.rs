//! The name a tab shows: a tab nobody named reads the repo and workspace
//! names of the sessions it holds; a tab the user (or a preset) named keeps
//! that name. Display only: the derived name is never stored or sent.

/// Whether `name` is one the daemon gives a tab nobody named: blank, `Tab`,
/// or `Tab {n}` with `n` one or more ASCII digits.
#[must_use]
pub fn is_default_tab_name(name: &str) -> bool {
    name.trim().is_empty()
        || name == "Tab"
        || name
            .strip_prefix("Tab ")
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// The name a tab stored as `stored` shows: a real name as it is; a default
/// one as the `Some` names of `group_names` (its sessions' repos and
/// workspaces, in pane order), each once, first seen kept, joined with
/// `", "`; `stored` again when none of them names anything.
#[must_use]
pub fn display_name<'a>(
    stored: &str,
    group_names: impl IntoIterator<Item = Option<&'a str>>,
) -> String {
    if !is_default_tab_name(stored) {
        return stored.to_owned();
    }
    let mut shown: Vec<&str> = Vec::new();
    for name in group_names
        .into_iter()
        .flatten()
        .filter(|name| !name.trim().is_empty())
    {
        if !shown.contains(&name) {
            shown.push(name);
        }
    }
    if shown.is_empty() {
        stored.to_owned()
    } else {
        shown.join(", ")
    }
}

/// One tab as [`disambiguate`] reads it: the title [`display_name`] gives it,
/// whether its stored name is a default one, and a hint that tells it apart
/// from another tab of the same title (its first session's label, else its
/// first member's branch).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TabTitleInput<'a> {
    pub derived: &'a str,
    pub is_default: bool,
    pub hint: Option<&'a str>,
}

/// The titles `titles` show, in order. A default-named tab whose derived
/// title another default-named tab shares reads `{derived} · {hint}`, when
/// its hint is not blank, differs from the derived title and no other such
/// tab has the same one; colliding tabs that still read the same are
/// numbered in tab order, the first kept and the next ` 2`, ` 3`, ….
/// Every other tab keeps its derived title.
#[must_use]
pub fn disambiguate(titles: &[TabTitleInput<'_>]) -> Vec<String> {
    let candidates: Vec<Option<String>> = titles
        .iter()
        .enumerate()
        .map(|(at, title)| collides(titles, at, title).then(|| hinted(titles, at, title)))
        .collect();
    titles
        .iter()
        .zip(&candidates)
        .enumerate()
        .map(|(at, (title, candidate))| {
            let Some(candidate) = candidate else {
                return title.derived.to_owned();
            };
            let earlier = candidates
                .iter()
                .take(at)
                .flatten()
                .filter(|other| *other == candidate)
                .count();
            if earlier == 0 {
                candidate.clone()
            } else {
                format!("{candidate} {}", earlier + 1)
            }
        })
        .collect()
}

/// The default-named tabs of `titles` other than the one at `at` whose
/// derived title is `title`'s.
fn rivals<'s, 'a>(
    titles: &'s [TabTitleInput<'a>],
    at: usize,
    title: &'s TabTitleInput<'a>,
) -> impl Iterator<Item = &'s TabTitleInput<'a>> {
    titles
        .iter()
        .enumerate()
        .filter(move |(other_at, other)| {
            *other_at != at && other.is_default && other.derived == title.derived
        })
        .map(|(_, other)| other)
}

/// Whether `title`, at `at` in `titles`, is a default-named tab another
/// default-named tab shares its derived title with.
fn collides(titles: &[TabTitleInput<'_>], at: usize, title: &TabTitleInput<'_>) -> bool {
    title.is_default && rivals(titles, at, title).next().is_some()
}

/// `title`'s hint, trimmed, when it is not blank and is not its derived title.
fn usable_hint<'a>(title: &TabTitleInput<'a>) -> Option<&'a str> {
    title
        .hint
        .map(str::trim)
        .filter(|hint| !hint.is_empty() && *hint != title.derived)
}

/// What colliding `title` reads before numbering: `{derived} · {hint}` when
/// its hint is usable and no rival has the same one, else its derived title.
fn hinted(titles: &[TabTitleInput<'_>], at: usize, title: &TabTitleInput<'_>) -> String {
    let shared =
        |hint: &str| rivals(titles, at, title).any(|other| usable_hint(other) == Some(hint));
    match usable_hint(title).filter(|hint| !shared(hint)) {
        Some(hint) => format!("{} · {hint}", title.derived),
        None => title.derived.to_owned(),
    }
}

/// What a session's display `label` adds to the derived title `derived` of
/// its tab, trimmed: the rest after `{derived}: ` (the daemon labels a repo
/// session `{repo}: {branch}`), else the label whole; `None` when that is
/// blank or the label is the derived title.
#[must_use]
pub fn label_hint<'a>(label: &'a str, derived: &str) -> Option<&'a str> {
    let hint = label
        .strip_prefix(derived)
        .and_then(|rest| rest.strip_prefix(": "))
        .unwrap_or(label)
        .trim();
    (!hint.is_empty() && hint != derived).then_some(hint)
}

/// The hint [`disambiguate`] tells a tab apart by, from its first session:
/// [`label_hint`] of the session's display `label` when it gives one, else
/// `branch`, its first member's, when that is not blank.
#[must_use]
pub fn session_hint(label: &str, branch: Option<&str>, derived: &str) -> Option<String> {
    label_hint(label, derived)
        .or_else(|| branch.filter(|branch| !branch.trim().is_empty()))
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::{
        TabTitleInput, disambiguate, display_name, is_default_tab_name, label_hint, session_hint,
    };

    #[test]
    fn a_session_hint_is_the_label_else_the_branch() {
        let cases = [
            ("api: fix/x", Some("main"), Some("fix/x")),
            ("Fix login", None, Some("Fix login")),
            ("api", Some("main"), Some("main")),
            ("", Some("main"), Some("main")),
            ("api", Some("  "), None),
            ("api", None, None),
        ];
        for (label, branch, expected) in cases {
            assert_eq!(
                session_hint(label, branch, "api").as_deref(),
                expected,
                "{label:?} {branch:?}"
            );
        }
    }

    #[test]
    fn blank_tab_and_numbered_tab_are_default_names() {
        for name in ["", "  ", "Tab", "Tab 2", "Tab 10", "Tab 007"] {
            assert!(is_default_tab_name(name), "{name:?} is a default name");
        }
    }

    #[test]
    fn preset_and_user_names_are_not_default() {
        for name in [
            "Tab 2 of 3",
            "Tabby",
            "Tab x",
            "My tab",
            "Tab ",
            "Tab -1",
            "tab 2",
        ] {
            assert!(!is_default_tab_name(name), "{name:?} is a real name");
        }
    }

    #[test]
    fn default_name_shows_group_names_in_order() {
        let names = [Some("repo-b"), None, Some("repo-a"), Some("ws")];
        assert_eq!(display_name("Tab 2", names), "repo-b, repo-a, ws");
    }

    #[test]
    fn group_names_are_deduplicated_first_seen() {
        let names = [Some("a"), Some("b"), Some("a"), Some("c"), Some("b")];
        assert_eq!(display_name("Tab", names), "a, b, c");
    }

    #[test]
    fn default_name_with_no_group_names_keeps_stored() {
        assert_eq!(display_name("Tab 3", [None, None]), "Tab 3");
        assert_eq!(display_name("Tab", []), "Tab");
        assert_eq!(
            display_name("Tab", [Some("")]),
            "Tab",
            "a blank name adds nothing"
        );
    }

    #[test]
    fn real_name_is_kept_whatever_the_sessions() {
        assert_eq!(display_name("work", [Some("repo-a")]), "work");
        assert_eq!(display_name("Tab 2 of 3", [Some("repo-a")]), "Tab 2 of 3");
    }
    fn tab<'a>(derived: &'a str, is_default: bool, hint: Option<&'a str>) -> TabTitleInput<'a> {
        TabTitleInput {
            derived,
            is_default,
            hint,
        }
    }

    #[test]
    fn colliding_default_tabs_are_told_apart() {
        let cases: [(&str, Vec<TabTitleInput<'_>>, &[&str]); 8] = [
            (
                "distinct hints",
                vec![
                    tab("tc3d", true, Some("fix-login")),
                    tab("tc3d", true, Some("main-work")),
                ],
                &["tc3d · fix-login", "tc3d · main-work"],
            ),
            (
                "no hints",
                vec![tab("tc3d", true, None), tab("tc3d", true, None)],
                &["tc3d", "tc3d 2"],
            ),
            (
                "three without hints",
                vec![
                    tab("tc3d", true, None),
                    tab("tc3d", true, None),
                    tab("tc3d", true, None),
                ],
                &["tc3d", "tc3d 2", "tc3d 3"],
            ),
            (
                "equal hints",
                vec![tab("tc3d", true, Some("x")), tab("tc3d", true, Some("x"))],
                &["tc3d", "tc3d 2"],
            ),
            (
                "a user-named tab of the same title",
                vec![tab("tc3d", true, Some("x")), tab("tc3d", false, Some("y"))],
                &["tc3d", "tc3d"],
            ),
            (
                "a hint equal to the derived title",
                vec![tab("tc3d", true, Some("tc3d")), tab("tc3d", true, None)],
                &["tc3d", "tc3d 2"],
            ),
            (
                "no collision",
                vec![tab("tc3d", true, Some("x")), tab("other", true, Some("y"))],
                &["tc3d", "other"],
            ),
            (
                "a title that only starts the same",
                vec![
                    tab("tc3d", true, Some("x")),
                    tab("tc3d, gate", true, Some("y")),
                ],
                &["tc3d", "tc3d, gate"],
            ),
        ];
        for (case, titles, shown) in cases {
            assert_eq!(disambiguate(&titles), shown, "{case}");
        }
    }
    #[test]
    fn tab_hint_takes_what_the_label_adds_to_the_title() {
        let cases = [
            ("tc3d: feat-a", Some("feat-a")),
            ("tc3d: ", None),
            ("tc3d", None),
            ("fix-login", Some("fix-login")),
            ("gate: x", Some("gate: x")),
        ];
        for (label, hint) in cases {
            assert_eq!(label_hint(label, "tc3d"), hint, "{label:?}");
        }
    }
}
