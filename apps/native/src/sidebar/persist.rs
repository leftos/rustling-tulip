//! Loads and saves `native-ui.json`, salvaging what it can of a file that does
//! not decode.

use serde::Deserialize;
use std::path::Path;

use super::ui_state::UiState;
use crate::start_guard::UI_FILE;

/// Moves v0.18.0-alpha's "Needs you first" order, saved as the order itself,
/// to Manual with the switch on; a file that already saved the switch keeps
/// its value.
fn migrate_needs_you_first_order(file: &mut serde_json::Map<String, serde_json::Value>) {
    let saved = file.get("phone_order").and_then(serde_json::Value::as_str);
    if saved != Some("needs_you_first") {
        return;
    }
    file.insert(
        "phone_order".to_owned(),
        serde_json::Value::String("manual".to_owned()),
    );
    if !file.contains_key("phone_needs_you_first") {
        file.insert(
            "phone_needs_you_first".to_owned(),
            serde_json::Value::Bool(true),
        );
    }
}

/// The persisted layout in `dir`; the defaults when the file is missing or
/// unreadable. A file that does not parse keeps a copy beside it and what still
/// reads, and the salvaged state is saved back.
pub fn load_ui_state(dir: &Path) -> UiState {
    let path = dir.join(UI_FILE);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return UiState::default(),
        Err(err) => {
            tracing::warn!(
                "reading {}: {err}; using the default sidebar layout",
                path.display()
            );
            return UiState::default();
        }
    };
    let text = match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(err) => {
            tracing::warn!(
                "{} is not valid UTF-8; keeping a copy and what still reads",
                path.display()
            );
            return keep_and_salvage(dir, &String::from_utf8_lossy(err.as_bytes()));
        }
    };
    let mut parsed = match serde_json::from_str::<serde_json::Value>(&text) {
        Ok(parsed) => parsed,
        Err(err) => {
            tracing::warn!(
                "{} is not valid at line {}; keeping a copy and what still reads",
                path.display(),
                err.line()
            );
            return keep_and_salvage(dir, &text);
        }
    };
    if let Some(file) = parsed.as_object_mut() {
        migrate_needs_you_first_order(file);
    }
    serde_json::from_value(parsed).unwrap_or_else(|err| {
        tracing::warn!(
            "{} does not read ({err}); keeping a copy and what still reads",
            path.display()
        );
        keep_and_salvage(dir, &text)
    })
}

/// What the unparsable `text` of the layout file in `dir` still holds, saved
/// back once a copy of the file is kept. Without a copy the file stays as it
/// is.
fn keep_and_salvage(dir: &Path, text: &str) -> UiState {
    let path = dir.join(UI_FILE);
    let kept = crate::start_guard::keep_copy(
        &path,
        crate::start_guard::UI_COPY_PREFIX,
        chrono::Utc::now(),
    );
    if let Err(err) = kept {
        tracing::warn!("keeping a copy of {}: {err:#}", path.display());
        return salvage_ui_state(text);
    }
    let state = salvage_ui_state(text);
    if let Err(err) = save_ui_state(dir, &state) {
        tracing::warn!("saving the salvaged sidebar layout: {err:#}");
    }
    state
}

/// Every top-level field of `text` that still parses, the others at their
/// defaults. A field that fails is named in the log, its value never is.
fn salvage_ui_state(text: &str) -> UiState {
    let Ok(serde_json::Value::Object(mut file)) = serde_json::from_str::<serde_json::Value>(text)
    else {
        return UiState::default();
    };
    migrate_needs_you_first_order(&mut file);
    let mut kept = serde_json::Map::new();
    for (key, value) in file {
        kept.insert(key.clone(), value);
        if serde_json::from_value::<UiState>(serde_json::Value::Object(kept.clone())).is_err() {
            tracing::warn!(%key, "a saved setting did not read; using its default");
            kept.remove(&key);
        }
    }
    serde_json::from_value(serde_json::Value::Object(kept)).unwrap_or_default()
}

/// The key in the layout file listing the network hosts a terminal link may
/// open a `\\host\…` path on besides those behind a mapped drive. The user
/// edits it by hand; the client reads it afresh on each use and never writes
/// its own copy.
const UNC_HOSTS_KEY: &str = "unc_hosts";

/// The hosts listed under `unc_hosts` in `dir`'s layout file right now;
/// none when the file or the key is missing or unreadable.
pub fn load_unc_hosts(dir: &Path) -> Vec<String> {
    #[derive(Deserialize)]
    struct Listed {
        #[serde(default)]
        unc_hosts: Vec<String>,
    }
    let path = dir.join(UI_FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(err) => {
            tracing::warn!(
                "reading {}: {err}; no network host is listed",
                path.display()
            );
            return Vec::new();
        }
    };
    serde_json::from_str::<Listed>(&text).map_or_else(
        |err| {
            tracing::warn!(
                "{} has no valid {UNC_HOSTS_KEY}: {err}; no network host is listed",
                path.display()
            );
            Vec::new()
        },
        |listed| listed.unc_hosts,
    )
}

/// Whatever `unc_hosts` the layout file at `path` holds right now, as it is.
fn file_unc_hosts(path: &Path) -> Option<serde_json::Value> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
        Err(err) => {
            tracing::warn!(
                "reading {}: {err}; its {UNC_HOSTS_KEY} is not kept",
                path.display()
            );
            return None;
        }
    };
    let mut file: serde_json::Value = serde_json::from_str(&text)
        .inspect_err(|err| {
            tracing::warn!(
                "{} is not valid: {err}; its {UNC_HOSTS_KEY} is not kept",
                path.display()
            );
        })
        .ok()?;
    file.as_object_mut()?.remove(UNC_HOSTS_KEY)
}

/// Write the layout to `dir` through a temporary file, so a crash mid-write
/// never leaves a torn file. The `unc_hosts` the file holds is written back
/// as it is; a file without one gets none.
pub fn save_ui_state(dir: &Path, state: &UiState) -> anyhow::Result<()> {
    use anyhow::Context as _;
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let path = dir.join(UI_FILE);
    let tmp = dir.join(format!("{UI_FILE}.tmp"));
    let mut layout = serde_json::to_value(state).context("serializing the sidebar layout")?;
    if let Some(hosts) = file_unc_hosts(&path)
        && let Some(object) = layout.as_object_mut()
    {
        object.insert(UNC_HOSTS_KEY.to_owned(), hosts);
    }
    let json = serde_json::to_vec_pretty(&layout).context("serializing the sidebar layout")?;
    std::fs::write(&tmp, json).with_context(|| format!("writing {}", tmp.display()))?;
    std::fs::rename(&tmp, &path).with_context(|| format!("replacing {}", path.display()))
}
