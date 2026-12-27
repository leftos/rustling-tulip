//! The chat pane's unit tests: its fonts, its answers' reparsing, the edge
//! scroll, the selection handles and Copy button, and the chat's model.

use std::sync::Arc;
use std::time::Instant;

use gpui::{Autocapitalize, Bounds, Pixels, Size, TextInputAction, point, px};
use protocol::{ChatEntry, DaemonMessage};

use super::SessionChat;
use super::composer_row::phone_composer_configuration;
use super::handles::{
    HandleEnd, HandleSpot, HandleSpots, copy_button_origin, copy_spots, in_handle_area,
};
use super::rows::{edge_step, leave_bottom};
use super::tool_rows::wants_terminal_font;
use crate::chat;
use crate::links::IssueContext;
use crate::viewer_md_view::MdDoc;

#[test]
fn box_drawing_text_wants_the_terminal_font() {
    for text in ["╔══╗\n║ok║\n╚══╝", "a ─ b", "▀"] {
        assert!(wants_terminal_font(text), "{text:?}");
    }
}

#[test]
fn plain_text_keeps_the_interface_font() {
    for text in ["hello", "naïve — dash", "→ arrow", ""] {
        assert!(!wants_terminal_font(text), "{text:?}");
    }
}

#[test]
fn an_answer_reparses_when_the_issue_context_arrives() {
    let mut chat = SessionChat::default();
    chat.log.load(
        vec![ChatEntry::Answer {
            id: "a1".to_owned(),
            text: "see RT-12 for it".to_owned(),
            live: false,
        }],
        0,
    );
    chat.refresh_docs();
    let doc = |chat: &SessionChat| chat.docs.get("a1").map(|answer| Arc::clone(&answer.doc));
    let same = |a: &Option<Arc<MdDoc>>, b: &Option<Arc<MdDoc>>| matches!((a, b), (Some(a), Some(b)) if Arc::ptr_eq(a, b));
    let before = doc(&chat);
    assert!(before.is_some(), "the answer is parsed");
    let context = IssueContext::new(&["RT".to_owned()], Some("ws"), true);
    chat.set_issue_context(context.clone());
    let reparsed = doc(&chat);
    assert!(
        reparsed.is_some() && !same(&before, &reparsed),
        "the answer parses again against the new context"
    );
    chat.set_issue_context(context);
    assert!(
        same(&reparsed, &doc(&chat)),
        "an unchanged context parses nothing"
    );
}

#[test]
fn the_phone_composer_keyboard_has_autocorrect_and_sentence_caps_without_predictions() {
    let config = phone_composer_configuration();
    assert!(config.autocorrect, "autocorrect");
    assert!(
        !config.suggestions,
        "no predictive text: its inline predictions arrive as marked text"
    );
    assert_eq!(config.autocapitalize, Autocapitalize::Sentences);
    assert_eq!(config.input_action, TextInputAction::Enter);
}

#[test]
fn a_moved_entry_of_the_sends_text_leaves_the_send_in_flight() {
    let now = Instant::now();
    let pending = |id: &str| ChatEntry::User {
        id: id.to_owned(),
        text: "continue".to_owned(),
        pending: true,
    };
    let append = |id: &str, removed: Vec<String>| DaemonMessage::ChatAppend {
        session_id: "s1".to_owned(),
        entries: vec![pending(id)],
        removed,
    };
    let mut chat = SessionChat::default();
    chat.log.load(vec![pending("pending:1")], 0);
    chat.sends.sent("r1".to_owned(), "continue".to_owned(), now);
    chat.apply(append("pending:1", vec!["pending:1".to_owned()]), now);
    assert!(
        chat.sends.in_flight(now),
        "the moved entry is an older send"
    );
    chat.apply(append("pending:2", Vec::new()), now);
    assert!(!chat.sends.in_flight(now), "a new entry is its arrival");
}

/// A scroll area from 100 to 700 px, as the edge scroll sees it.
const TOP: f32 = 100.0;
const BOTTOM: f32 = 700.0;

#[test]
fn edge_step_is_zero_in_the_middle() {
    assert_eq!(edge_step(400.0, TOP, BOTTOM, 0.5), 0.0);
}

#[test]
fn edge_step_is_zero_at_the_bands_inner_line() {
    assert_eq!(
        edge_step(TOP + 48.0, TOP, BOTTOM, 0.5),
        0.0,
        "48 px under the top"
    );
    assert_eq!(
        edge_step(BOTTOM - 48.0, TOP, BOTTOM, 0.5),
        0.0,
        "48 px over the bottom"
    );
}

#[test]
fn edge_step_scrolls_up_near_the_top_and_down_near_the_bottom() {
    assert!(
        edge_step(TOP + 20.0, TOP, BOTTOM, 0.5) < 0.0,
        "toward earlier rows"
    );
    assert!(
        edge_step(BOTTOM - 20.0, TOP, BOTTOM, 0.5) > 0.0,
        "toward later rows"
    );
}

#[test]
fn edge_step_is_full_speed_at_the_edge_and_past_it() {
    assert_eq!(edge_step(TOP, TOP, BOTTOM, 0.5), -300.0, "at the top");
    assert_eq!(
        edge_step(TOP - 30.0, TOP, BOTTOM, 0.5),
        -300.0,
        "over the top"
    );
    assert_eq!(edge_step(BOTTOM, TOP, BOTTOM, 0.5), 300.0, "at the bottom");
    assert_eq!(
        edge_step(BOTTOM + 30.0, TOP, BOTTOM, 0.5),
        300.0,
        "under the bottom"
    );
}

#[test]
fn edge_step_speed_grows_with_depth() {
    assert_eq!(
        edge_step(TOP + 36.0, TOP, BOTTOM, 1.0),
        -150.0,
        "12 px into the top band"
    );
    assert_eq!(
        edge_step(TOP + 12.0, TOP, BOTTOM, 1.0),
        -450.0,
        "36 px into the top band"
    );
    assert_eq!(
        edge_step(BOTTOM - 36.0, TOP, BOTTOM, 1.0),
        150.0,
        "12 px into the bottom band"
    );
    assert_eq!(
        edge_step(BOTTOM - 12.0, TOP, BOTTOM, 1.0),
        450.0,
        "36 px into the bottom band"
    );
}

#[test]
fn edge_step_up_from_the_bottom_clears_the_follow_slack() {
    let max = 1000.0;
    let left = leave_bottom(-0.5, max, max);
    assert!(left <= -2.0, "at least the slack and one more: {left}");
    assert!(
        !chat::follows_bottom(Some((max + left, max))),
        "the next layout does not snap it back to the bottom"
    );
    let nearly = leave_bottom(-0.5, max - 0.5, max);
    assert!(
        nearly <= -2.0,
        "within the slack is at the bottom: {nearly}"
    );
    assert_eq!(leave_bottom(-0.5, 500.0, max), -0.5, "away from the bottom");
    assert_eq!(leave_bottom(3.0, max, max), 3.0, "a step down");
    assert_eq!(
        leave_bottom(-5.0, max, max),
        -5.0,
        "a step already past the slack"
    );
}

#[test]
fn copy_spots_place_copy_by_the_start_when_the_dragged_end_is_below_the_rows() {
    let view = Bounds::new(point(px(0.0), px(100.0)), gpui::size(px(390.0), px(600.0)));
    let start = HandleSpot {
        caret: point(px(50.0), px(4.0)),
        line_height: px(20.0),
    };
    let below = HandleSpot {
        caret: point(px(80.0), px(700.0)),
        line_height: px(20.0),
    };
    let spots = HandleSpots {
        origin: view.origin,
        layer: view.size,
        start: Some(start),
        end: Some(below),
    };
    let pair = copy_spots(spots, Some(view));
    assert_eq!(
        pair,
        Some((start, start)),
        "the start stands in for the end"
    );
    let button = gpui::size(px(60.0), px(44.0));
    let origin = copy_button_origin(start, start, spots.layer, button);
    assert!(
        origin.y < px(100.0),
        "by the start near the top: {origin:?}"
    );
    let gone = HandleSpots {
        start: None,
        ..spots
    };
    assert_eq!(copy_spots(gone, Some(view)), None, "neither end in view");
}

#[test]
fn edge_step_over_no_time_is_zero() {
    assert_eq!(edge_step(TOP, TOP, BOTTOM, 0.0), 0.0);
    assert_eq!(edge_step(BOTTOM, TOP, BOTTOM, 0.0), 0.0);
}

#[test]
fn handle_knob_and_aim_for_a_caret() {
    let spot = HandleSpot {
        caret: point(px(100.0), px(200.0)),
        line_height: px(20.0),
    };
    assert_eq!(
        spot.caret.x,
        px(100.0),
        "the stem's left edge is the caret's x"
    );
    assert_eq!(spot.stem_middle(), point(px(101.0), px(210.0)));
    assert_eq!(
        spot.knob_centre(HandleEnd::Start),
        point(px(101.0), px(195.0)),
        "the start's knob sits above the stem"
    );
    assert_eq!(
        spot.knob_centre(HandleEnd::End),
        point(px(101.0), px(225.0)),
        "the end's knob sits below the stem"
    );
    let start_knob = spot.knob_centre(HandleEnd::Start);
    let end_knob = spot.knob_centre(HandleEnd::End);
    assert_eq!(spot.aim_offset(start_knob), point(px(0.0), px(15.0)));
    assert_eq!(spot.aim_offset(end_knob), point(px(0.0), px(-15.0)));
    assert_eq!(
        spot.aim_offset(point(px(90.0), px(180.0))),
        point(px(11.0), px(30.0)),
        "a grab off the knob aims from where the finger took the handle"
    );
}

#[test]
fn handle_hit_area_is_centred_on_the_knob() {
    let spot = HandleSpot {
        caret: point(px(100.0), px(200.0)),
        line_height: px(20.0),
    };
    assert_eq!(
        spot.hit_origin(HandleEnd::Start),
        point(px(79.0), px(173.0))
    );
    assert_eq!(spot.hit_origin(HandleEnd::End), point(px(79.0), px(203.0)));
}

/// Handles measured at window origin (10, 10): the start's caret at
/// (100, 200), the end's at (100, 300), each on a 20 px line.
fn two_handles() -> HandleSpots {
    HandleSpots {
        origin: point(px(10.0), px(10.0)),
        layer: LAYER,
        start: Some(spot_at(100.0, 200.0)),
        end: Some(spot_at(100.0, 300.0)),
    }
}

#[test]
fn handle_area_holds_a_release_inside_either_handle() {
    // The start's hit area spans (89, 183) to (133, 227) in the window,
    // the end's (89, 313) to (133, 357).
    let spots = Some(two_handles());
    assert!(
        in_handle_area(spots, point(px(90.0), px(184.0))),
        "inside the start's"
    );
    assert!(
        in_handle_area(spots, point(px(132.0), px(356.0))),
        "inside the end's"
    );
    assert!(
        !in_handle_area(spots, point(px(110.0), px(260.0))),
        "between them, outside both"
    );
    assert!(
        !in_handle_area(spots, point(px(140.0), px(200.0))),
        "beside the start's, outside both"
    );
}

#[test]
fn handle_area_holds_nothing_without_handles() {
    assert!(!in_handle_area(None, point(px(110.0), px(200.0))));
    let none_drawn = HandleSpots {
        start: None,
        end: None,
        ..two_handles()
    };
    assert!(!in_handle_area(
        Some(none_drawn),
        point(px(110.0), px(200.0))
    ));
}

/// A spot whose caret is at (`x`, `y`) on a 20 px line.
fn spot_at(x: f32, y: f32) -> HandleSpot {
    HandleSpot {
        caret: point(px(x), px(y)),
        line_height: px(20.0),
    }
}

const LAYER: Size<Pixels> = Size {
    width: px(390.0),
    height: px(600.0),
};
const BUTTON: Size<Pixels> = Size {
    width: px(60.0),
    height: px(44.0),
};

#[test]
fn copy_button_sits_above_the_start_in_a_wide_layer() {
    // The start's hit area tops out at 300 - 5 - 22 = 273.
    let origin = copy_button_origin(spot_at(200.0, 300.0), spot_at(250.0, 340.0), LAYER, BUTTON);
    assert_eq!(
        origin,
        point(px(170.0), px(225.0)),
        "centred on the start's caret, its bottom 4 px above the hit area"
    );
}

#[test]
fn copy_button_is_clamped_at_the_left_and_right_edges() {
    let end = spot_at(250.0, 340.0);
    assert_eq!(
        copy_button_origin(spot_at(10.0, 300.0), end, LAYER, BUTTON),
        point(px(0.0), px(225.0)),
        "kept inside the left edge"
    );
    assert_eq!(
        copy_button_origin(spot_at(380.0, 300.0), end, LAYER, BUTTON),
        point(px(330.0), px(225.0)),
        "kept inside the right edge"
    );
}

#[test]
fn copy_button_goes_below_the_end_when_the_start_is_near_the_top() {
    // The start's hit area tops out at 30 - 27 = 3: no room above it.
    // The end's hit area runs from 60 + 20 + 5 - 22 = 63 to 107.
    let origin = copy_button_origin(spot_at(200.0, 30.0), spot_at(100.0, 60.0), LAYER, BUTTON);
    assert_eq!(
        origin,
        point(px(170.0), px(111.0)),
        "its top 4 px below the end's hit area, centred on the start"
    );
}

#[test]
fn copy_button_is_clamped_inside_a_layer_with_no_room_above_or_below() {
    // No room above the start (as above); below the end's hit area it
    // would run from 111 to 155, past a 150 px layer's bottom.
    let short = Size {
        width: px(390.0),
        height: px(150.0),
    };
    let origin = copy_button_origin(spot_at(200.0, 30.0), spot_at(100.0, 60.0), short, BUTTON);
    assert_eq!(
        origin,
        point(px(170.0), px(106.0)),
        "its bottom on the layer's bottom, centred on the start"
    );
    let tiny = Size {
        width: px(390.0),
        height: px(30.0),
    };
    let origin = copy_button_origin(spot_at(200.0, 30.0), spot_at(100.0, 60.0), tiny, BUTTON);
    assert_eq!(
        origin.y,
        px(0.0),
        "never above the layer's top, even when it does not fit"
    );
}

#[test]
fn handle_area_holds_no_release_outside_the_layer() {
    // The layer spans window y 10 to 340; the end's square runs from
    // 313 to 357.
    let spots = HandleSpots {
        layer: Size {
            width: px(390.0),
            height: px(330.0),
        },
        ..two_handles()
    };
    assert!(
        in_handle_area(Some(spots), point(px(110.0), px(320.0))),
        "inside the end's square and the layer"
    );
    assert!(
        !in_handle_area(Some(spots), point(px(110.0), px(350.0))),
        "inside the end's square but below the layer, where it is clipped"
    );
}

/// A `ChatModel` for `s1` naming `model` and `label`.
fn model_report(model: Option<&str>, label: Option<&str>) -> DaemonMessage {
    DaemonMessage::ChatModel {
        session_id: "s1".to_owned(),
        model: model.map(str::to_owned),
        label: label.map(str::to_owned),
        effort: None,
        switch_command: None,
    }
}

#[test]
fn a_chat_model_message_sets_the_sessions_model() {
    let mut chat = SessionChat::default();
    assert!(chat.apply(
        model_report(Some("claude-opus-5-5"), Some("Opus 5.5")),
        Instant::now(),
    ));
    assert_eq!(chat.model.as_deref(), Some("claude-opus-5-5"));
    assert_eq!(chat.model_label(), Some("Opus 5.5"));
}

#[test]
fn a_cleared_chat_model_clears_it() {
    let mut chat = SessionChat::default();
    assert!(chat.apply(
        model_report(Some("claude-opus-5-5"), Some("Opus 5.5")),
        Instant::now(),
    ));
    assert!(chat.apply(model_report(None, None), Instant::now()));
    assert_eq!(chat.model, None);
    assert_eq!(chat.model_label(), None, "the pill draws nothing again");
}
