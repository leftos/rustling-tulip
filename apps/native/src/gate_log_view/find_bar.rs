//! A gate log tab's find bar: its header button, the bar between the header
//! and the log, its keys, and the keyboard of the tab, which the bar's field
//! borrows. The search itself is [`crate::gate_log`]'s.

use gpui::{
    AnyElement, App, ClickEvent, Context, Div, Entity, Focusable as _, Keystroke, Stateful,
    Subscription, Window, WindowId, canvas, div, prelude::*, px,
};

use super::lead_row;
use crate::buttons::{ButtonSize, Layer, outlined_button};
use crate::driver_id::DriverId as _;
use crate::follow_tab_view::{PAD_X, line_size};
use crate::fonts::{self, ui_px_at};
use crate::gate_log::{Find, FindPage};
use crate::gates::RunKey;
use crate::popouts::PopoutKey;
use crate::target::HostKey;
use crate::text_input::{SelectAll, TextChanged, TextInput, TextInputEvent};
use crate::ui_theme::theme;
use crate::viewer_tab_view::{
    FIND_BAR_HEIGHT, FIND_COUNT_WIDTH, FIND_FIELD_WIDTH, FIND_PLACEHOLDER, FindAction, row_in_view,
};
use crate::{RootView, UI_TEXT_SIZE, new_request_id, tooltip};

/// The field of a tab's find bar, kept with its text while the bar is closed.
#[derive(Debug)]
pub(super) struct FindField {
    input: Entity<TextInput>,
    /// Whether the next draw of the bar selects the field's text: only a
    /// field already drawn takes an action.
    select: bool,
    _events: [Subscription; 2],
}

impl RootView {
    /// Whether gate log tab `tab_id` reads a view that find can search.
    fn gate_log_findable(&self, tab_id: &str) -> bool {
        let view = self.gate_logs.tab(tab_id);
        view.is_some_and(|view| view.refusal().is_none())
    }

    /// The window that draws tab `tab_id`: its pop-out's, else the main one.
    fn gate_log_window(&self, tab_id: &str) -> WindowId {
        let key = PopoutKey::Tab {
            tab_id: tab_id.to_owned(),
        };
        self.popout_windows
            .get(&key)
            .map_or(self.layouts.main(), |popout| {
                gpui::AnyWindowHandle::from(popout.handle).window_id()
            })
    }

    /// Opens tab `tab_id`'s find bar, drawn in `window`, and gives its field
    /// the keyboard, the text in it selected.
    fn open_gate_log_find(&mut self, tab_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.gate_log_findable(tab_id) {
            return;
        }
        let Some(tab) = self.gate_log_tabs_ui.get_mut(tab_id) else {
            return;
        };
        let field = tab.find.get_or_insert_with(|| {
            let input = cx.new(|cx| TextInput::new(String::new(), FIND_PLACEHOLDER, cx));
            let events = Self::watch_gate_log_find(tab_id, &input, cx);
            FindField {
                input,
                select: false,
                _events: events,
            }
        });
        field.select = true;
        let input = field.input.read(cx);
        let (query, focus) = (input.text().to_owned(), input.focus_handle(cx));
        focus.focus(window, cx);
        self.gate_logs.open_find(tab_id, &query);
        self.ask_gate_log_finds();
        cx.notify();
    }

    /// Enter in the field goes to the next match, Esc closes what lies over
    /// the log, and every edit searches again. The tab can move to another
    /// window, so Esc acts in the one that draws it then.
    fn watch_gate_log_find(
        tab_id: &str,
        input: &Entity<TextInput>,
        cx: &mut Context<Self>,
    ) -> [Subscription; 2] {
        let (key_tab, edit_tab) = (tab_id.to_owned(), tab_id.to_owned());
        let keys = cx.subscribe(
            input,
            move |this, _, event: &TextInputEvent, cx| match event {
                TextInputEvent::Submit => this.step_gate_log_find(&key_tab, true, cx),
                TextInputEvent::Cancel => {
                    let tab_id = key_tab.clone();
                    Self::in_window(
                        this.gate_log_window(&tab_id),
                        cx,
                        move |root, window, cx| {
                            root.escape_gate_log(&tab_id, window, cx);
                        },
                    );
                }
            },
        );
        let edits = cx.subscribe(input, move |this, input, _: &TextChanged, cx| {
            let query = input.read(cx).text().to_owned();
            this.gate_logs.set_find_query(&edit_tab, &query);
            this.ask_gate_log_finds();
            cx.notify();
        });
        [keys, edits]
    }

    /// Esc on tab `tab_id`, drawn in `window`: closes the outline over its
    /// log, else its find bar. Returns whether either was open.
    fn escape_gate_log(
        &mut self,
        tab_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let here = window.window_handle().window_id();
        if self.gate_log_outline_open(here) {
            self.close_gate_log_outline(here, cx);
            return true;
        }
        self.close_gate_log_find(tab_id, window, cx)
    }

    /// Closes tab `tab_id`'s find bar and gives the keyboard back to the tab;
    /// returns whether it was open.
    fn close_gate_log_find(
        &mut self,
        tab_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.gate_logs.close_find(tab_id) {
            return false;
        }
        if let Some(tab) = self.gate_log_tabs_ui.get_mut(tab_id) {
            tab.reveal = None;
        }
        self.gate_log_focus.focus(window, cx);
        cx.notify();
        true
    }

    /// Tab `tab_id`'s find bar goes to the next match, or the previous one when
    /// not `forward`, scrolled to.
    fn step_gate_log_find(&mut self, tab_id: &str, forward: bool, cx: &mut Context<Self>) {
        if let Some(line) = self.gate_logs.step_find(tab_id, forward) {
            self.show_gate_log_match(tab_id, line, cx);
        }
    }

    /// Scrolls tab `tab_id` to the match on `line`, unless its row is wholly in
    /// view, and its text sideways once the line is held. The tab stops
    /// following.
    fn show_gate_log_match(&mut self, tab_id: &str, line: u64, cx: &mut Context<Self>) {
        self.gate_logs.scrolled(tab_id, false);
        let (_, height) = line_size(cx);
        let Some(tab) = self.gate_log_tabs_ui.get_mut(tab_id) else {
            return;
        };
        // A scroll still to be drawn leaves the rows in view unknown.
        let moving = tab.scroll.0.borrow().deferred_scroll_to_item.is_some();
        let row = usize::try_from(line).unwrap_or(usize::MAX);
        if moving || !row_in_view(&tab.scroll, height, row) {
            let strategy = gpui::ScrollStrategy::Top;
            tab.scroll.scroll_to_item_strict(lead_row(line), strategy);
        }
        tab.reveal = Some(line);
        cx.notify();
    }

    /// What `host` found in `run`'s log for request `request_id`.
    pub(crate) fn on_gate_log_matches(
        &mut self,
        host: &HostKey,
        run: RunKey,
        request_id: &str,
        page: FindPage,
        cx: &mut Context<Self>,
    ) {
        let went = self.gate_logs.on_matches(host, run, request_id, page);
        if let Some((tab_id, line)) = went {
            self.show_gate_log_match(&tab_id, line, cx);
        }
        self.ask_gate_log_finds();
        cx.notify();
    }

    /// Sends the searches the gate logs owe.
    pub(crate) fn ask_gate_log_finds(&mut self) {
        for (host, ask) in self.gate_logs.find_asks(new_request_id) {
            self.send_to(&host, ask);
        }
    }

    /// The find keys of the gate log tab `window` draws: Ctrl+F opens the bar
    /// or gives it the keyboard again; while it is open F3 and Enter go to the
    /// next match, with Shift the previous one, and Esc closes it (a plain
    /// Enter and Esc in the field come as its own events). Returns whether the
    /// key was find's.
    pub(crate) fn on_gate_log_find_key(
        &mut self,
        ks: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let here = window.window_handle().window_id();
        let Some(tab_id) = self.window_tab(here).map(|tab| tab.id.clone()) else {
            return false;
        };
        let typed_elsewhere = self.is_main_window(window) && !self.outside_terminal(window, cx);
        if typed_elsewhere || !self.gate_log_findable(&tab_id) {
            return false;
        }
        let mods = ks.modifiers;
        if ks.key == "f" && mods.control && !mods.shift && !mods.alt && !mods.platform {
            self.open_gate_log_find(&tab_id, window, cx);
            return true;
        }
        let plain = !mods.control && !mods.alt && !mods.platform;
        if !plain || self.gate_logs.find(&tab_id).is_none() {
            return false;
        }
        let steps = match ks.key.as_str() {
            "escape" if !mods.shift => return self.close_gate_log_find(&tab_id, window, cx),
            "f3" => true,
            "enter" => {
                self.gate_log_focus.is_focused(window)
                    || (mods.shift && self.gate_log_find_focused(&tab_id, window, cx))
            }
            _ => false,
        };
        if steps {
            self.step_gate_log_find(&tab_id, !mods.shift, cx);
        }
        steps
    }

    /// Gives the keyboard to the active tab when it is a gate log tab; returns
    /// whether it was. A popped one draws in its pop-out, so the main window
    /// keeps the keyboard to itself.
    pub(crate) fn focus_active_gate_log_tab(&self, window: &mut Window, cx: &mut App) -> bool {
        let Some(tab_id) = self.tabs.active_id() else {
            return false;
        };
        if self.gate_run_of(tab_id).is_none() {
            return false;
        }
        if self.is_tab_popped(tab_id) && self.is_main_window(window) {
            self.root_focus.focus(window, cx);
        } else {
            self.gate_log_focus.focus(window, cx);
        }
        true
    }

    /// The main window's active tab changed to one that is no diff or viewer
    /// tab: a gate log tab takes the keyboard, and one left behind or closed
    /// hands it on. A closed tab's field may be dropped already, so the last
    /// frame drawn says whether the tab had the keyboard.
    pub(crate) fn pass_gate_log_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.focus_active_gate_log_tab(window, cx) {
            return;
        }
        let in_tab = self.gate_log_focus.contains_focused(window, cx);
        // A bar opened since that frame.
        let in_field = self
            .gate_log_tabs_ui
            .keys()
            .any(|tab_id| self.gate_log_find_focused(tab_id, window, cx));
        if in_tab || in_field || window.focused(cx).is_none() {
            self.focus_active_pane(window, cx);
        }
    }

    /// What takes the keyboard in the pop-out of gate log tab `tab_id`; none
    /// for another tab.
    pub(crate) fn gate_log_popout_focus(&self, tab_id: &str) -> Option<gpui::FocusHandle> {
        self.gate_run_of(tab_id)?;
        Some(self.gate_log_focus.clone())
    }

    /// Whether gate log tab `tab_id`, or the field of its find bar, has
    /// `window`'s keyboard.
    pub(crate) fn gate_log_has_keyboard(&self, tab_id: &str, window: &Window, cx: &App) -> bool {
        self.gate_log_tab_focused(tab_id, window) || self.gate_log_find_focused(tab_id, window, cx)
    }

    /// Whether gate log tab `tab_id` is the one `window` shows and has its
    /// keyboard.
    #[must_use]
    pub fn gate_log_tab_focused(&self, tab_id: &str, window: &Window) -> bool {
        let shown = !self.is_main_window(window) || self.tabs.active_id() == Some(tab_id);
        shown && self.gate_run_of(tab_id).is_some() && self.gate_log_focus.is_focused(window)
    }

    /// Whether the find field of gate log tab `tab_id` has `window`'s keyboard.
    #[must_use]
    pub fn gate_log_find_focused(&self, tab_id: &str, window: &Window, cx: &App) -> bool {
        self.gate_log_tabs_ui
            .get(tab_id)
            .and_then(|tab| tab.find.as_ref())
            .is_some_and(|field| field.input.read(cx).focus_handle(cx).is_focused(window))
    }

    /// What the count of gate log tab `tab_id`'s find bar says; none while the
    /// bar does not show.
    #[must_use]
    pub fn gate_log_find_count(&self, tab_id: &str) -> Option<String> {
        self.gate_logs.find(tab_id).map(Find::label)
    }

    /// The texts find tints in line `number` of gate log tab `tab_id`, in
    /// order, and whether the bar is on that line.
    #[must_use]
    pub fn gate_log_find_tints(&self, tab_id: &str, number: u64) -> (Vec<String>, bool) {
        let line = self.gate_logs.tab(tab_id);
        let line = line.and_then(|view| view.line(number));
        let Some((find, line)) = self.gate_logs.find(tab_id).zip(line) else {
            return (Vec::new(), false);
        };
        let places = find.places(&line.text).into_iter();
        let texts = places.filter_map(|at| line.text.get(at).map(str::to_owned));
        (texts.collect(), find.line() == Some(number))
    }

    /// `element`, which draws follow tab `tab_id`, taking the keyboard of the
    /// window when the tab is a gate log's.
    pub(crate) fn gate_log_keyboard(
        &self,
        tab_id: &str,
        element: AnyElement,
        cx: &Context<Self>,
    ) -> AnyElement {
        if self.gate_run_of(tab_id).is_none() {
            return element;
        }
        div()
            .relative()
            .size_full()
            .track_focus(&self.gate_log_focus)
            .child(element)
            .children(self.find_field_watch(tab_id, cx))
            .into_any_element()
    }

    /// An empty layer that, once the frame it is in is drawn, selects the text
    /// of a find field just opened, and takes the keyboard back from a field
    /// whose bar no longer shows.
    fn find_field_watch(&self, tab_id: &str, cx: &Context<Self>) -> Option<impl IntoElement> {
        let field = self.gate_log_tabs_ui.get(tab_id)?.find.as_ref()?;
        let shows = self.gate_logs.find(tab_id).is_some();
        if shows && !field.select {
            return None;
        }
        let (root, tab_id) = (cx.weak_entity(), tab_id.to_owned());
        let (input, tab_focus) = (
            field.input.read(cx).focus_handle(cx),
            self.gate_log_focus.clone(),
        );
        let watch = canvas(
            move |_, window, cx| {
                // Fails only when the root view is gone, and the tab with it.
                root.update(cx, |root, _| {
                    let tab = root.gate_log_tabs_ui.get_mut(&tab_id);
                    if let Some(field) = tab.and_then(|tab| tab.find.as_mut()) {
                        field.select = false;
                    }
                })
                .ok();
                if !input.is_focused(window) {
                    return;
                }
                window.defer(cx, move |window, cx| {
                    if shows {
                        window.dispatch_action(Box::new(SelectAll), cx);
                    } else {
                        tab_focus.focus(window, cx);
                    }
                });
            },
            |_, (), _, _| {},
        );
        Some(watch.absolute().top_0().left_0().size_0())
    }

    /// The header's Find button (tagged `gate-log-find-open-<id>`) of a tab
    /// that reads a view: a click opens the find bar, or closes it.
    pub(super) fn find_button(
        &self,
        tab_id: &str,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        if !self.gate_log_findable(tab_id) {
            return None;
        }
        let tab = tab_id.to_owned();
        let button = compact_button(&format!("gate-log-find-open-{tab_id}"), cx)
            .child("Find")
            .tooltip(tooltip("Find (Ctrl+F)"))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                if !this.close_gate_log_find(&tab, window, cx) {
                    this.open_gate_log_find(&tab, window, cx);
                }
            }));
        Some(button)
    }

    /// The find bar (tagged `gate-log-find-<id>`) of tab `tab_id` while it is
    /// open: the field, the count, and the previous and next buttons.
    pub(super) fn gate_log_find_bar(&self, tab_id: &str, cx: &mut Context<Self>) -> Option<Div> {
        let find = self.gate_logs.find(tab_id)?;
        let input = self.gate_log_tabs_ui.get(tab_id)?.find.as_ref()?;
        let input = input.input.clone();
        let t = theme(cx);
        let bar = format!("gate-log-find-{tab_id}");
        let count = format!("gate-log-find-count-{tab_id}");
        let buttons = [(FindAction::Prev, "prev"), (FindAction::Next, "next")];
        let buttons = buttons.map(|(action, name)| step_button(tab_id, action, name, cx));
        Some(
            div()
                .driver_id(move || bar)
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.0))
                .h(fonts::ui_px(cx, FIND_BAR_HEIGHT))
                .px(px(PAD_X))
                .bg(gpui::rgb(t.surface))
                .border_b_1()
                .border_color(gpui::rgb(t.line))
                .text_size(ui_px_at(fonts::ui_text_size(cx), UI_TEXT_SIZE))
                .text_color(gpui::rgb(t.text))
                .child(
                    div()
                        .flex_none()
                        .w(px(FIND_FIELD_WIDTH))
                        .px(px(6.0))
                        .py(px(3.0))
                        .rounded(px(4.0))
                        .border_1()
                        .border_color(gpui::rgb(t.line_strong))
                        .child(input),
                )
                .child(
                    div()
                        .driver_id(move || count)
                        .flex_none()
                        .min_w(px(FIND_COUNT_WIDTH))
                        .text_color(gpui::rgb(t.muted))
                        .child(find.label()),
                )
                .children(buttons),
        )
    }
}

/// An outlined button tagged `selector`, as the header's others.
fn compact_button(selector: &str, cx: &App) -> Stateful<Div> {
    outlined_button(
        fonts::ui_text_size(cx),
        fonts::ui_weight_shift(cx),
        selector,
        ButtonSize::Compact,
        true,
        Layer::Base,
        &theme(cx),
    )
    .flex_none()
}

/// The bar's Previous or Next button (tagged `gate-log-find-<name>-<id>`).
fn step_button(
    tab_id: &str,
    action: FindAction,
    name: &str,
    cx: &mut Context<RootView>,
) -> Stateful<Div> {
    let tab = tab_id.to_owned();
    compact_button(&format!("gate-log-find-{name}-{tab_id}"), cx)
        .child(action.label())
        .tooltip(tooltip(action.tooltip()))
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.step_gate_log_find(&tab, action == FindAction::Next, cx);
        }))
}
