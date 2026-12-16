//! The press that brings a window forward.

use gpui::ClickEvent;

/// Whether `event` is the mouse press that brought the window forward: the
/// platform marks the first click that activates a window behind another
/// app, and that click only raises the window and must press nothing on it.
pub(crate) fn raised_the_window(event: &ClickEvent) -> bool {
    event.first_focus()
}

#[cfg(test)]
mod tests {
    use super::raised_the_window;
    use gpui::{
        ClickEvent, KeyboardButton, KeyboardClickEvent, MouseButton, MouseClickEvent,
        MouseDownEvent, MouseUpEvent, TouchClickEvent,
    };

    fn mouse_click(first_mouse: bool) -> ClickEvent {
        ClickEvent::Mouse(MouseClickEvent {
            down: MouseDownEvent {
                button: MouseButton::Left,
                first_mouse,
                ..Default::default()
            },
            up: MouseUpEvent {
                button: MouseButton::Left,
                ..Default::default()
            },
        })
    }

    #[test]
    fn an_activating_mouse_press_raised_the_window() {
        assert!(raised_the_window(&mouse_click(true)));
    }

    #[test]
    fn an_ordinary_mouse_press_did_not() {
        assert!(!raised_the_window(&mouse_click(false)));
    }

    #[test]
    fn a_keyboard_click_did_not() {
        let click = ClickEvent::Keyboard(KeyboardClickEvent {
            button: KeyboardButton::Enter,
            ..Default::default()
        });
        assert!(!raised_the_window(&click));
    }

    #[test]
    fn a_touch_tap_did_not() {
        let click = ClickEvent::Touch(TouchClickEvent::default());
        assert!(!raised_the_window(&click));
    }
}
