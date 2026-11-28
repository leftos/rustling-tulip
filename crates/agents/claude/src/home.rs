//! Claude Code's config home as a spawn's child sees it: the environment the child runs with, from its resolved rows
//! and the daemon's own variables, and the OS home the resolver falls back on.

use crate::transcripts::CONFIG_DIR_VAR;
use agent_api::ResolvedRows;
use directories::UserDirs;
use std::ffi::OsString;
use std::path::PathBuf;

/// Where a spawn's Claude Code keeps its home, by the child's own rule.
#[derive(Debug, PartialEq, Eq)]
enum ConfigDir {
    /// `CLAUDE_CONFIG_DIR` unset or empty: `<user home>/.claude`, with the global config at
    /// `<user home>/.claude.json`, or `<user home>/.claude/.config.json` by Claude Code's rule
    /// ([`claude_accounts::resolve_claude_paths`]).
    Default,
    /// An absolute `CLAUDE_CONFIG_DIR`, holding the config (`.claude.json` by default).
    Dir(PathBuf),
    /// A relative `CLAUDE_CONFIG_DIR`, which the daemon does not resolve.
    Relative,
}

/// The `CLAUDE_CONFIG_DIR` the child sees: the spawn's `row` when there is one,
/// since a row replaces the daemon's variable in the child's environment even
/// when it is empty, else the daemon's own `process` value. Empty means unset.
fn config_dir(row: Option<&str>, process: Option<OsString>) -> ConfigDir {
    let value = match (row, process) {
        (Some(row), _) => OsString::from(row),
        (None, Some(process)) => process,
        (None, None) => return ConfigDir::Default,
    };
    if value.is_empty() {
        return ConfigDir::Default;
    }
    let dir = PathBuf::from(value);
    if dir.is_absolute() {
        ConfigDir::Dir(dir)
    } else {
        ConfigDir::Relative
    }
}

/// The child's `CLAUDE_CONFIG_DIR` is relative, which the daemon does not resolve.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Relative;

/// The environment a spawn's child with resolved rows `rows` sees, over the daemon's `process` environment: its
/// `CLAUDE_CONFIG_DIR` by [`config_dir`] (unset when empty), and every other variable the spawn's row when there is
/// one, else the daemon's own.
///
/// # Errors
///
/// [`Relative`] when the child's `CLAUDE_CONFIG_DIR` is relative.
pub(crate) fn child_env_with<'a>(
    rows: &'a ResolvedRows,
    process: impl Fn(&str) -> Option<OsString> + 'a,
) -> Result<impl Fn(&str) -> Option<OsString> + 'a, Relative> {
    let dir = match config_dir(rows.get(CONFIG_DIR_VAR), process(CONFIG_DIR_VAR)) {
        ConfigDir::Dir(dir) => Some(dir.into_os_string()),
        ConfigDir::Relative => return Err(Relative),
        ConfigDir::Default => None,
    };
    Ok(move |name: &str| {
        if name == CONFIG_DIR_VAR {
            return dir.clone();
        }
        rows.get(name).map(OsString::from).or_else(|| process(name))
    })
}

/// [`child_env_with`] over this process's environment.
///
/// # Errors
///
/// [`Relative`] when the child's `CLAUDE_CONFIG_DIR` is relative.
pub(crate) fn child_env(
    rows: &ResolvedRows,
) -> Result<impl Fn(&str) -> Option<OsString> + '_, Relative> {
    child_env_with(rows, |name: &str| std::env::var_os(name))
}

/// The OS's home folder for this user.
pub(crate) fn os_home() -> Option<PathBuf> {
    UserDirs::new().map(|dirs| dirs.home_dir().to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::{ConfigDir, config_dir};
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};

    /// An absolute folder on this platform.
    fn absolute(name: &str) -> PathBuf {
        let root = if cfg!(windows) { r"X:\" } else { "/" };
        Path::new(root).join(name)
    }

    #[test]
    fn config_dir_follows_the_childs_rule() {
        let row = absolute("row");
        let process = absolute("process");
        let row_str = row.to_string_lossy().into_owned();
        let cases: [(Option<&str>, Option<OsString>, ConfigDir); 6] = [
            (
                Some(&row_str),
                Some(process.clone().into()),
                ConfigDir::Dir(row.clone()),
            ),
            (Some(""), Some(process.clone().into()), ConfigDir::Default),
            (
                None,
                Some(process.clone().into()),
                ConfigDir::Dir(process.clone()),
            ),
            (None, None, ConfigDir::Default),
            (Some("relative"), None, ConfigDir::Relative),
            (None, Some(OsString::from("relative")), ConfigDir::Relative),
        ];
        for (row, process, expected) in cases {
            assert_eq!(
                config_dir(row, process.clone()),
                expected,
                "{row:?} {process:?}"
            );
        }
    }
}
