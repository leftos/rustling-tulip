//! The sidebar's model: the repos view's containers and session leaves built
//! from the daemon's registry, the attention set, and the persisted sidebar
//! layout. Plain Rust, so every rule is unit-tested; `sidebar_view` renders it.

mod host_slice;
mod labels;
mod lenient;
mod model;
mod order;
mod persist;
mod rows;
mod session_views;
mod settings;
mod tab_tree;
#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
pub(crate) mod tests;
mod tree;
mod ui_state;
mod view_prefs;

pub use host_slice::host_label;
pub(crate) use labels::{agent_exited, agent_up, session_title};
pub use labels::{
    agent_is_up, can_attach, chip_tip, display_label, label_tooltip, launch_summary,
    move_row_focus, resume_all_label, runtime_label, shown_hovered_row,
};
pub use model::{HostGroup, SavedKeyClash, SidebarModel};
pub(crate) use order::{deepest_repo_for_cwd, normalize_fs_path, own_member_holds};
pub use order::{find_container_for_cwd, sort_containers};
pub use persist::{load_ui_state, load_unc_hosts, save_ui_state};
pub use rows::{Container, ContainerKind, DETACHED_BANNER, Leaf, LeafKind, LeafState};
pub use session_views::{LOCAL_HOST_KEY, session_view_key};
pub use settings::{
    CountMode, DashboardView, GeneralSettings, NotificationSettings, NotifySkip, TitleSettings,
    ToastSound, ToastStyle,
};
pub(crate) use settings::{
    DEFAULT_FINISHED_GRACE_SECS, FINISHED_GRACE_CHOICES, read_choice, trusted_move_key,
};
pub use tree::{fold_all_target, session_fold_states};
pub(crate) use ui_state::SavedAppearance;
pub use ui_state::UiState;
pub use view_prefs::{
    Activity, LeafDensity, PhoneOrder, RepoFilter, RepoSort, SessionsUnderRepos, SidebarView,
    SubagentRows,
};

pub const MIN_WIDTH: f32 = 200.0;
pub const DEFAULT_WIDTH: f32 = 280.0;
