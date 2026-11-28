//! The ⋯ menu of a narrow viewer header: the actions the header folded out
//! of its row (Open in default app, Reveal, Copy path, Copy all), each doing
//! what its button does, a row whose button would be disabled drawn
//! disabled.

use gpui::{
    AnyElement, ClickEvent, Context, Keystroke, MouseDownEvent, Pixels, Point, Window, anchored,
    deferred, div, prelude::*,
};

use crate::RootView;
use crate::remote_mode::LOCAL_FILES_REASON;
use crate::session_menu::{MENU_MAX_SHARE, disabled_row, menu_frame, menu_item};
use crate::ui_theme::theme;
use crate::viewer_tab_view::{HeaderAction, action_enabled};

/// The menu frame's selector.
const VIEWER_MENU: &str = "viewer-menu";

/// A disabled Copy all row's tooltip.
const NOT_LOADED_TIP: &str = "The file's text has not loaded";

/// The open ⋯ menu of a viewer tab's header.
pub(crate) struct ViewerMenu {
    tab_id: String,
    /// Its top right corner, just under the ⋯ button, in window
    /// coordinates.
    at: Point<Pixels>,
    /// The most height its frame may take, from the window it opened in.
    max_height: Pixels,
}

/// The selector of `action`'s row in the menu of tab `tab_id`:
/// `viewer-menu-` and the name its button's selector carries.
fn row_selector(action: HeaderAction, tab_id: &str) -> String {
    action
        .selector(tab_id)
        .replacen("viewer-", "viewer-menu-", 1)
}

/// Why `action`'s row cannot be pressed.
fn disabled_tip(action: HeaderAction) -> &'static str {
    match action {
        HeaderAction::OpenDefault | HeaderAction::Reveal => LOCAL_FILES_REASON,
        HeaderAction::CopyPath | HeaderAction::CopyAll => NOT_LOADED_TIP,
    }
}

impl RootView {
    /// Opens the ⋯ menu of viewer tab `tab_id` with its top right corner at
    /// `at`, taking the keyboard so Esc reaches it. Every other menu gives
    /// way.
    pub(crate) fn open_viewer_menu(
        &mut self,
        tab_id: &str,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_session_menu(window, cx);
        self.close_shell_menu(window, cx);
        self.close_empty_pane_menu(window, cx);
        self.close_pane_overflow_menu(window, cx);
        self.close_tab_menu(window, cx);
        self.close_more_menu(window, cx);
        self.close_link_menu(window, cx);
        self.viewer_menu = Some(ViewerMenu {
            tab_id: tab_id.to_owned(),
            at,
            max_height: window.viewport_size().height * MENU_MAX_SHARE,
        });
        self.menu_focus.focus(window, cx);
        cx.notify();
    }

    /// Closes the ⋯ menu and hands the keyboard back to the viewer.
    pub(crate) fn close_viewer_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.viewer_menu.take().is_some() {
            self.viewer_focus.focus(window, cx);
            cx.notify();
        }
    }

    /// Drops the menu of a viewer tab that is gone.
    pub(crate) fn drop_stale_viewer_menu(&mut self) {
        let gone = self
            .viewer_menu
            .as_ref()
            .is_some_and(|menu| !self.viewer_tabs.contains_key(&menu.tab_id));
        if gone {
            self.viewer_menu = None;
        }
    }

    /// Esc in the main window, which draws the ⋯ menu, while it is open
    /// closes it; returns whether the key was taken. A key in a pop-out
    /// leaves the menu and the keyboard alone.
    pub(crate) fn on_viewer_menu_key(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.viewer_menu.is_none() || keystroke.key != "escape" || !self.is_main_window(window) {
            return false;
        }
        self.close_viewer_menu(window, cx);
        true
    }

    /// A press on `action`'s row: the menu closes, then the row does what
    /// its header button does.
    fn run_viewer_menu_row(
        &mut self,
        action: HeaderAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(menu) = &self.viewer_menu else {
            return;
        };
        let tab_id = menu.tab_id.clone();
        self.close_viewer_menu(window, cx);
        self.press_viewer_button(&tab_id, action, window, cx);
    }

    /// The open ⋯ menu over a layer that keeps a click outside it from
    /// reaching what lies beneath.
    pub(crate) fn viewer_menu_layer(&self, cx: &mut Context<Self>) -> Option<[AnyElement; 2]> {
        let menu = self.viewer_menu.as_ref()?;
        let tab = self.viewer_tabs.get(&menu.tab_id)?;
        let t = theme(cx);
        let rows: Vec<AnyElement> = HeaderAction::ALL
            .into_iter()
            .map(|action| {
                let selector = row_selector(action, &menu.tab_id);
                if action_enabled(action, tab) {
                    menu_item(&selector, action.label(), false, &t)
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.run_viewer_menu_row(action, window, cx);
                        }))
                        .into_any_element()
                } else {
                    disabled_row(&selector, action.label(), disabled_tip(action), &t)
                        .into_any_element()
                }
            })
            .collect();
        let frame = menu_frame(
            crate::fonts::ui_text_size(cx),
            VIEWER_MENU,
            &self.menu_focus,
            menu.max_height,
            cx.listener(|this, _: &MouseDownEvent, window, cx| {
                this.close_viewer_menu(window, cx);
                cx.stop_propagation();
            }),
            &t,
        )
        .children(rows);
        let backdrop = div().absolute().top_0().left_0().size_full().occlude();
        let panel = anchored()
            .anchor(gpui::Anchor::TopRight)
            .position(menu.at)
            .snap_to_window()
            .child(frame);
        Some([
            backdrop.into_any_element(),
            deferred(panel).with_priority(1).into_any_element(),
        ])
    }
}
