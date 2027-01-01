//! A session's chat drawn in a pane: its rows in a scrolling column that
//! follows the bottom until the owner scrolls up, the Terminal / Chat
//! toggle's work (from the header, the pane menu or Ctrl+Shift+M) with each
//! session's remembered view, the `LoadChat` / `UnloadChat` bookkeeping, and the folds
//! of the daemon's chat messages, and the Tail boxes under tool cards with
//! their `TailFile` / `UntailFile` bookkeeping. The rows' model, which panes
//! show a chat and which chats are loaded live in [`crate::chat`]; the Tail
//! boxes' state in [`crate::chat_tail`].

mod actions;
mod body;
mod composer;
mod composer_row;
mod fold;
mod handles;
mod pane_view;
mod phone_chat;
mod queries;
mod rows;
mod state;
#[cfg(test)]
mod tests;
mod tool_rows;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use gpui::{App, Context, Entity, Pixels, Point, ScrollHandle, Subscription, Task};
use protocol::{AgentDescriptor, ComposerState, SessionMode, SessionSnapshot};

use crate::agent_options::descriptor_for;
use crate::answer_docs::AnswerDocs;
use crate::chat::{
    COMMAND_TRIGGER, ChatLoads, ChatLog, CommandCatalog, DraftClear, DraftPull,
    FILE_SEARCH_DEBOUNCE, FILE_TRIGGER, FileSearch, PaneViews, PromptStack, RunningWork,
    SendTracker,
};
use crate::chat_cards::{CardBoxes, CardState, GiveBack};
use crate::chat_full_result::FullResults;
use crate::chat_select::{Selection, TextPos};
use crate::chat_tail::ChatTails;
use crate::chat_waiting::WaitingGrace;
use crate::completion::{CompletionState, Token};
use crate::links::IssueContext;
use crate::scrollbar::Scrollbar;
use crate::sidebar::{agent_up, runtime_label};
use crate::summary::SummaryLog;
use crate::target::HostKey;
use crate::text_input::TextInput;
pub(crate) use crate::text_select::SelectDraw;
use crate::text_select::TextRegistry;
use crate::tool_links::ToolLinks;
use crate::{RootView, new_request_id};
pub(crate) use composer_row::{card_key, composer_line_disables};
use handles::HandleDrag;
pub(crate) use handles::{HandleAreas, HandleEnd, HandleSpots};
pub(crate) use rows::{
    COMPACT_TIP, ChatRows, RowLook, RowOwner, RowOwnerKey, chat_note, chat_row, chat_row_elements,
    compact_toggle, follow_bottom, view_segment,
};
pub(crate) use tool_rows::{file_name, muted_line};

/// What a pane whose chat the daemon refused says above its terminal.
pub(crate) const UNSUPPORTED_NOTE: &str = "This session offers no chat, so it shows its terminal";
/// What a pane whose chat failed to load says above its terminal, before
/// the daemon's message.
const LOAD_FAILED_NOTE: &str = "Could not load the chat: ";
/// What a chat pane says while its first rows are on their way.
pub(crate) const LOADING_NOTE: &str = "Loading the chat…";
/// What a chat pane says when the conversation has no rows yet.
const EMPTY_NOTE: &str = "No messages yet";

/// What an empty composer says.
const COMPOSER_PLACEHOLDER: &str = "Send a message (Ctrl+Enter)";
/// The name of the file type Attach's file picker offers: every file.
const ATTACH_FILTER: &str = "All files";
/// How many rows the composer grows between.
const COMPOSER_MIN_ROWS: usize = 2;
const COMPOSER_MAX_ROWS: usize = 6;

/// What the phone's empty composer says.
const PHONE_COMPOSER_PLACEHOLDER: &str = "Message";
/// How many rows the phone's composer grows between.
const PHONE_COMPOSER_MIN_ROWS: usize = 1;
const PHONE_COMPOSER_MAX_ROWS: usize = 5;

/// The characters that open the desktop composer's completion popup.
const COMPLETION_TRIGGERS: &[char] = &['/', '@'];

/// How a label names an agent the client has no descriptor for.
const GENERIC_AGENT: &str = "the agent";

const TOGGLE_TO_CHAT_TIP: &str = "Show this session's chat";
const TOGGLE_TO_TERMINAL_TIP: &str = "Show this session's terminal";
const TOGGLE_TO_SUMMARY_TIP: &str = "Show this session's summary";

/// The room between rows, and around the column.
pub(crate) const ROW_GAP: f32 = 8.0;
pub(crate) const BODY_PAD_X: f32 = 14.0;
pub(crate) const BODY_PAD_Y: f32 = 12.0;
/// A user message's bubble: its corners, padding and widest share of the
/// column.
const BUBBLE_RADIUS: f32 = 10.0;
const BUBBLE_PAD_X: f32 = 10.0;
const BUBBLE_PAD_Y: f32 = 6.0;
const BUBBLE_MAX_SHARE: f32 = 0.8;
/// How a message not yet in the transcript is dimmed.
const PENDING_OPACITY: f32 = 0.6;
/// A tool card's corners, padding and text size.
const CARD_RADIUS: f32 = 8.0;
const CARD_PAD_X: f32 = 8.0;
const CARD_PAD_Y: f32 = 5.0;
const CARD_TEXT_SIZE: f32 = 12.0;
/// The size of a muted row's text, and of the live answer's tag.
pub(crate) const SMALL_TEXT_SIZE: f32 = 12.0;
const TAG_TEXT_SIZE: f32 = 11.0;
/// The room right of a live answer's border, and its cursor block.
const LIVE_PAD: f32 = 8.0;
const CURSOR_WIDTH: f32 = 7.0;
const CURSOR_HEIGHT: f32 = 14.0;
/// A system row's pill padding.
const PILL_PAD_X: f32 = 10.0;
const PILL_PAD_Y: f32 = 2.0;
/// How many lines tall a Tail box is, and its line height over its text
/// size.
const TAIL_ROWS: f32 = 12.0;
const TAIL_LINE_RATIO: f32 = 1.4;

/// Whether `session` offers its chat: an interactive agent session, not a
/// plain shell or a headless run.
pub(crate) fn offers_chat(session: &SessionSnapshot) -> bool {
    session.mode == SessionMode::Interactive && session.agent.is_some()
}

/// The tooltip of a Chat or Summary control drawn disabled while its
/// session's agent is not running.
pub(crate) const AGENT_DOWN_TIP: &str = "The agent isn't running";

/// Whether `session` can show its chat and summary now: it offers a chat
/// and its agent is up in the pane (see [`agent_up`]), or its host's agents
/// (`agents`) do not name its agent yet, so nothing says it is down.
pub(crate) fn chat_available(session: &SessionSnapshot, agents: &[AgentDescriptor]) -> bool {
    let Some(agent) = session.agent.as_ref().filter(|_| offers_chat(session)) else {
        return false;
    };
    descriptor_for(agents, agent).is_none()
        || agent_up(session, runtime_label(session, agents).as_deref(), agents).is_some()
}

/// One session's loaded chat: its rows, its prompt cards, the `LoadChat`
/// whose reply is still awaited, and each answer's parsed Markdown.
#[derive(Default)]
pub(crate) struct SessionChat {
    log: ChatLog,
    stack: PromptStack,
    /// The wait its session is in, and when the waiting card may show it.
    waiting: WaitingGrace,
    request: Option<String>,
    /// Whether the rows are a dropped connection's, kept on screen until
    /// the reload's whole chat replaces them.
    stale: bool,
    /// By answer id, its parsed document and what it was parsed at.
    docs: AnswerDocs,
    /// The Linear context its answers link issue identifiers against, as its
    /// host last gave it.
    issues: IssueContext,
    /// The work running beside the chat, for its strip; a `Chat` reply
    /// leaves it as it is.
    work: RunningWork,
    /// The model the session's main agent answers with, as the daemon's last
    /// `ChatModel` named it: the id a later switch of the model uses.
    model: Option<String>,
    /// That model in the form a person reads, as the agent plugin formatted
    /// it; none while the daemon sent no label.
    label: Option<String>,
    /// The effort the session's main agent answers with, as the daemon's
    /// last `ChatModel` named it: shown verbatim, mapped by nothing.
    effort: Option<String>,
    /// The text the chat sends to open the agent's own model switcher, as
    /// the daemon's last `ChatModel` named it; none when the agent has none,
    /// and the model pill is then read-only.
    switch_command: Option<String>,
    /// The screen's last composer state; none until the chat loaded.
    composer_state: Option<ComposerState>,
    /// Esc was sent to interrupt the running turn; held until the next
    /// screen reading so a second press cannot open the agent's Rewind.
    interrupt_sent: bool,
    /// The cards' busy and "Answered elsewhere" marks.
    cards: CardState,
    /// The card the text box belongs to, and the box text answers took.
    boxes: CardBoxes,
    /// The current card's text box, while that card has an option that
    /// takes typed text; it lives with its card.
    card_box: Option<CardBox>,
    /// The chat send in flight.
    sends: SendTracker,
    /// The pull of the prompt box's draft awaiting its answer.
    pull: DraftPull,
    /// The last clear of the prompt box's draft, until a refusal names it.
    clear: DraftClear,
    /// Whether the draft's Clear was pressed and awaits its Confirm clear.
    clear_armed: bool,
    /// The composer, made once the chat has loaded.
    composer: Option<Composer>,
    /// The daemon's reason for refusing the last send.
    send_error: Option<String>,
    /// The phone's selection of the chat's text; it goes with the chat.
    selection: Option<Selection>,
    /// The (start, end) of the word the phone's latest hold picked, which
    /// the held finger widens the selection from.
    hold: Option<(TextPos, TextPos)>,
    /// The selection handle's drag in progress on the phone, if any.
    handle_drag: Option<HandleDrag>,
}

/// What one daemon refusal ended in a chat: the text of a send it refused
/// (empty for a draft sent as it stands), the box text a card answer took
/// and where it goes back, the refused answer's card, and whether it ended
/// the pending draft pull or named the last draft clear.
struct ChatRefusal {
    text: Option<String>,
    boxed: Option<(String, GiveBack)>,
    card: Option<crate::chat_cards::AnswerRefusal>,
    pull: bool,
    clear: bool,
}

impl ChatRefusal {
    /// Whether the refusal ended anything of the chat's.
    fn is_ours(&self) -> bool {
        self.text.is_some()
            || self.boxed.is_some()
            || self.card.is_some()
            || self.pull
            || self.clear
    }
}

/// A loaded chat's composer, its completion popup and its subscriptions.
pub(crate) struct Composer {
    input: Entity<TextInput>,
    completion: CompletionState,
    /// Whether the completion is the phone's tap-only strip: the input never
    /// enters the popup's key context, so Return stays a line break and Up,
    /// Down, Tab and Esc keep their own behaviour.
    tap_only: bool,
    /// The search of the session's files for the `@` token.
    files: FileSearch,
    /// The debounce timer of the next file search.
    file_timer: Option<Task<()>>,
    /// The session's commands and skills for the `/` token.
    commands: CommandCatalog,
    _subscriptions: [Subscription; 4],
}

impl Composer {
    /// The connection its file search and catalog request went to was
    /// replaced: both are forgotten, with the rows they gave.
    fn forget_requests(&mut self) {
        self.file_timer = None;
        self.files = FileSearch::default();
        self.commands = CommandCatalog::default();
        self.completion.set_items(Vec::new());
    }

    /// Tells the input whether the popup is open, so its keys go to it; the
    /// phone's tap-only strip never takes its keys.
    fn sync_completion(&self, cx: &mut App) {
        let open = self.completion.is_open() && !self.tap_only;
        self.input
            .update(cx, |input, cx| input.set_completion_open(open, cx));
    }

    /// The caret now sits in `token`, or none: an `@` token restarts the
    /// file search's debounce, which sends only on a host that offers file
    /// search (`searchable`); leaving it stops the timer, forgets the
    /// pending search and removes the rows it gave.
    fn follow_file_token(
        &mut self,
        session_id: &str,
        token: Option<&Token>,
        searchable: bool,
        cx: &mut Context<RootView>,
    ) {
        if token.is_some_and(|token| token.trigger == FILE_TRIGGER) {
            let generation = self.files.token_changed();
            if searchable {
                let id = session_id.to_owned();
                self.file_timer = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(FILE_SEARCH_DEBOUNCE).await;
                    // Fails only when the view is gone, and the composer with it.
                    this.update(cx, |this, _| this.send_file_search(&id, generation))
                        .ok();
                }));
            }
            return;
        }
        self.file_timer = None;
        if self.files.token_left() {
            self.completion.set_items(Vec::new());
        }
    }

    /// The caret now sits in `token`, or none: a `/` token on a host that
    /// offers the catalog (`offered`) shows the cached entries matching its
    /// query, or, with none cached and none awaited, returns the request id
    /// of the catalog request to send; leaving it removes the rows the
    /// catalog gave.
    fn follow_command_token(&mut self, token: Option<&Token>, offered: bool) -> Option<String> {
        let Some(token) = token.filter(|token| token.trigger == COMMAND_TRIGGER) else {
            if self.commands.token_left() {
                self.completion.set_items(Vec::new());
            }
            return None;
        };
        if !offered {
            return None;
        }
        if let Some(rows) = self.commands.rows_for(&token.query) {
            self.completion.set_items(rows);
            return None;
        }
        if !self.commands.wants_fetch() {
            return None;
        }
        let request_id = new_request_id();
        self.commands.sent(request_id.clone());
        Some(request_id)
    }
}

/// A card's single-line text box and its subscriptions.
pub(crate) struct CardBox {
    input: Entity<TextInput>,
    _subscriptions: [Subscription; 2],
}

/// The chat side of the panes: what each pane shows, the chats this
/// connection has loaded, each loaded session's chat, each chat pane's
/// scroll, the note a refused chat leaves on its pane, and the wall clock
/// the running-work strips read.
pub(crate) struct ChatPanes {
    views: PaneViews,
    loads: ChatLoads,
    sessions: HashMap<String, SessionChat>,
    /// By session id, the composer text its chat held when it unloaded,
    /// given back to the composer when the chat loads again.
    drafts: HashMap<String, String>,
    /// The summaries this connection has loaded, and each one's lines.
    summary_loads: ChatLoads,
    pub(crate) summaries: HashMap<String, SummaryLog>,
    /// Each chat or summary pane's scroll.
    pub(crate) scrolls: HashMap<String, Scrollbar>,
    notes: HashMap<String, String>,
    /// The request ids of loads forgotten when the session's other load was
    /// refused, whose own refusal is taken without a word.
    refused_loads: BTreeSet<String>,
    /// The host of each session with a chat or summary loaded, so its
    /// requests reach that host even once its list has dropped the session.
    hosts: HashMap<String, HostKey>,
    /// The followed files the Tail boxes under the chats' tool cards and
    /// the follow tabs read, and each box's scroll by session id and path.
    pub(crate) tails: ChatTails,
    /// The whole tool results the cut tool cards asked their hosts for, by
    /// session and tool id.
    pub(crate) full_results: FullResults,
    /// The links found in the tool cards' texts, so each is read once.
    pub(crate) tool_links: ToolLinks,
    tail_scrolls: HashMap<(String, String), ScrollHandle>,
    /// Repaints the running-work strips while one shows, so their ages and
    /// countdowns keep counting.
    work_strip_timer: Option<Task<()>>,
    /// Wakes the view when the next waiting card's grace ends.
    waiting_timer: Option<Task<()>>,
    /// How many times the strips' timer has repainted.
    work_strip_repaints: usize,
    /// The session the phone shows, and its host: its chat loads as a pane
    /// on it would ([`PHONE_PANE`]).
    phone: Option<(HostKey, String)>,
    /// The note the phone shows in place of its session's chat once the
    /// daemon refused to load it; it is not asked again until the phone
    /// shows a session again or its host reconnects.
    phone_refused: Option<String>,
    /// The phone chat's selectable texts as its last frame drew them.
    phone_text: Rc<RefCell<TextRegistry>>,
    /// The finger of the selection drag the phone has claimed, while one is
    /// under way: its session, its window point and what it drags. Only the
    /// edge scroll's tick reads it.
    drag_finger: Option<(String, Point<Pixels>, DragKind)>,
    /// Whether the edge scroll's tick runs ([`RootView::start_edge_tick`]).
    edge_ticking: bool,
    /// How many times the phone's chat body has been built, for specs.
    phone_chat_renders: Cell<usize>,
}

/// What a selection drag on the phone's chat moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DragKind {
    /// The held finger of a hold that picked a word.
    Hold,
    /// A selection handle.
    Handle,
}
