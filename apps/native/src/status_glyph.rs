//! The glyph a session's status shows in its leaf, pane header and Needs
//! You row: which glyph a status maps to, the tinted SVG layers that draw
//! it, and the element that stacks them.

use std::time::Duration;

use gpui::{AnyElement, TimedTransformation, Transformation, div, prelude::*, px, svg};
use protocol::{SessionMode, SessionStatus};

use crate::assets::{
    STATUS_ARC_ICON, STATUS_CORE_ICON, STATUS_CROSS_ICON, STATUS_DIAMOND_ICON, STATUS_DOT_ICON,
    STATUS_QUESTION_ICON, STATUS_RING_ICON, STATUS_TRACK_ICON,
};
use crate::driver_id::DriverId as _;
use crate::ui_theme::UiTheme;

/// The `×` on the error dot.
const CROSS_COLOR: u32 = 0x00ff_ffff;
/// A stopped session's idle dot is drawn this opaque.
const STOPPED_OPACITY: f32 = 0.55;
/// The idle dot's diameter against the glyph's size.
const IDLE_DOT_SCALE: f32 = 0.5;
/// One turn of the working arc.
const SPIN_PERIOD: Duration = Duration::from_millis(1000);
/// The most frames a second a status indicator that never stops moving asks
/// for. Such an indicator is a timed transformation, which only presents the
/// scene again; a repeating element animation redraws the whole window.
pub(crate) const REPEATING_MAX_FPS: f32 = 30.0;

/// Which glyph a status draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// A faint ring, a spinning arc and a filled core.
    Working,
    /// A diamond holding a `?`.
    Asking,
    /// A hollow ring: an agent's turn ended while this client looked away.
    Waiting,
    /// The hollow ring with the working arc spinning over it: the turn
    /// ended with background work still running.
    Background,
    /// A small dot.
    Idle,
    /// The hollow ring, faint.
    Spawning,
    /// The idle dot, dimmed.
    Stopped,
    /// A filled dot holding a `×`.
    Error,
}

impl Shape {
    /// The name the views' debug selectors end in.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::Asking => "asking",
            Self::Waiting => "waiting",
            Self::Background => "background",
            Self::Idle => "idle",
            Self::Spawning => "spawning",
            Self::Stopped => "stopped",
            Self::Error => "error",
        }
    }
}

/// A status glyph: its shape, its colour, how opaque it draws, and whether
/// its arc spins.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Glyph {
    pub shape: Shape,
    pub color: u32,
    pub opacity: f32,
    pub spins: bool,
}

/// One tinted SVG in a glyph's stack, drawn `scale` times the glyph's size
/// and centred in it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layer {
    pub icon: &'static str,
    pub color: u32,
    pub scale: f32,
    pub spins: bool,
}

/// The size a glyph draws at, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum GlyphSize {
    /// Sidebar leaves, pane headers and Needs You rows.
    Leaf = 12,
    /// A tab's busy pill.
    Pill = 9,
    /// The footer's status counts.
    Footer = 11,
}

impl GlyphSize {
    #[must_use]
    pub fn px(self) -> f32 {
        f32::from(self as u8)
    }
}

/// The mode a session's marker reads: an idle session shows the waiting ring
/// only while its agent is up, so a session whose agent has ended back into
/// its shell (`agent_up` false, by [`crate::sidebar::agent_is_up`]) reads as
/// a plain shell here, whatever its mode.
#[must_use]
pub fn marker_mode(mode: SessionMode, agent_up: bool) -> SessionMode {
    if agent_up {
        mode
    } else {
        SessionMode::PlainShell
    }
}

/// The glyph a session with `status` shows; `mode` is [`marker_mode`], so an
/// agent that has left its shell reads as a plain shell. An idle session
/// whose turn left `background` work running shows the background ring, seen
/// or not; `background` beside any other status is ignored. An idle agent
/// session whose turn this client has not seen (`unseen`) shows the waiting
/// ring; an idle plain shell otherwise shows the idle dot. Its colour comes
/// from `t`.
#[must_use]
pub fn glyph(
    status: SessionStatus,
    background: bool,
    mode: SessionMode,
    unseen: bool,
    t: &UiTheme,
) -> Glyph {
    let agent = mode != SessionMode::PlainShell;
    let (shape, color) = match status {
        SessionStatus::Working => (Shape::Working, t.working),
        SessionStatus::AwaitingInput => (Shape::Asking, t.asking),
        SessionStatus::Idle if background => (Shape::Background, t.working),
        SessionStatus::Idle if agent && unseen => (Shape::Waiting, t.waiting),
        SessionStatus::Idle => (Shape::Idle, t.faint),
        SessionStatus::Spawning => (Shape::Spawning, t.faint),
        SessionStatus::Stopped => (Shape::Stopped, t.faint),
        SessionStatus::Error => (Shape::Error, t.danger),
    };
    Glyph {
        shape,
        color,
        opacity: if shape == Shape::Stopped {
            STOPPED_OPACITY
        } else {
            1.0
        },
        spins: matches!(shape, Shape::Working | Shape::Background),
    }
}

impl Glyph {
    /// The SVGs the glyph stacks, bottom first; a mark drawn on the glyph
    /// takes its colour from `t`.
    #[must_use]
    pub fn layers(&self, t: &UiTheme) -> Vec<Layer> {
        let own = |icon| Layer {
            icon,
            color: self.color,
            scale: 1.0,
            spins: false,
        };
        match self.shape {
            Shape::Working => vec![
                own(STATUS_TRACK_ICON),
                Layer {
                    spins: self.spins,
                    ..own(STATUS_ARC_ICON)
                },
                own(STATUS_CORE_ICON),
            ],
            Shape::Asking => vec![
                own(STATUS_DIAMOND_ICON),
                Layer {
                    color: t.on_asking,
                    ..own(STATUS_QUESTION_ICON)
                },
            ],
            Shape::Background => vec![
                own(STATUS_RING_ICON),
                Layer {
                    spins: self.spins,
                    ..own(STATUS_ARC_ICON)
                },
            ],
            Shape::Waiting | Shape::Spawning => vec![own(STATUS_RING_ICON)],
            Shape::Idle | Shape::Stopped => vec![Layer {
                scale: IDLE_DOT_SCALE,
                ..own(STATUS_DOT_ICON)
            }],
            Shape::Error => vec![
                own(STATUS_DOT_ICON),
                Layer {
                    color: CROSS_COLOR,
                    ..own(STATUS_CROSS_ICON)
                },
            ],
        }
    }
}

/// Draws `glyph` at `size` in `t`, tagged `<id>-<shape>` for the specs.
pub fn glyph_view(glyph: Glyph, size: GlyphSize, id: &str, t: &UiTheme) -> AnyElement {
    let size = size.px();
    let selector = format!("{id}-{}", glyph.shape.name());
    div()
        .flex_none()
        .relative()
        .size(px(size))
        .opacity(glyph.opacity)
        .driver_id(move || selector)
        .children(
            glyph
                .layers(t)
                .into_iter()
                .map(|layer| layer_view(layer, size)),
        )
        .into_any_element()
}

/// One layer, centred in the glyph's box; a spinning layer turns once a
/// `SPIN_PERIOD`, forever.
fn layer_view(layer: Layer, size: f32) -> AnyElement {
    let icon = svg()
        .path(layer.icon)
        .size(px(size * layer.scale))
        .text_color(gpui::rgb(layer.color));
    let icon = if layer.spins {
        icon.with_timed_transformation(
            TimedTransformation::rotation(SPIN_PERIOD, Transformation::default())
                .with_max_fps(REPEATING_MAX_FPS),
        )
    } else {
        icon
    };
    div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .child(icon)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::palette::{ASKING, DANGER, FAINT, ON_ASKING, WAITING, WORKING};

    const T: &UiTheme = &UiTheme::CONTRAST;

    const STATUSES: [SessionStatus; 6] = [
        SessionStatus::Spawning,
        SessionStatus::Idle,
        SessionStatus::Working,
        SessionStatus::AwaitingInput,
        SessionStatus::Stopped,
        SessionStatus::Error,
    ];
    const MODES: [SessionMode; 3] = [
        SessionMode::Interactive,
        SessionMode::Headless,
        SessionMode::PlainShell,
    ];

    /// The shape a status with or without `background` work shows for a
    /// seen agent, an unseen agent, and a plain shell seen or not.
    fn expected(status: SessionStatus, background: bool) -> (Shape, Shape, Shape) {
        match status {
            SessionStatus::Spawning => (Shape::Spawning, Shape::Spawning, Shape::Spawning),
            SessionStatus::Idle if background => {
                (Shape::Background, Shape::Background, Shape::Background)
            }
            SessionStatus::Idle => (Shape::Idle, Shape::Waiting, Shape::Idle),
            SessionStatus::Working => (Shape::Working, Shape::Working, Shape::Working),
            SessionStatus::AwaitingInput => (Shape::Asking, Shape::Asking, Shape::Asking),
            SessionStatus::Stopped => (Shape::Stopped, Shape::Stopped, Shape::Stopped),
            SessionStatus::Error => (Shape::Error, Shape::Error, Shape::Error),
        }
    }

    #[test]
    fn every_status_mode_and_unseen_maps_to_its_shape() {
        for status in STATUSES {
            for background in [false, true] {
                let (seen_agent, unseen_agent, shell) = expected(status, background);
                for mode in MODES {
                    for unseen in [false, true] {
                        let want = match (mode, unseen) {
                            (SessionMode::PlainShell, _) => shell,
                            (_, false) => seen_agent,
                            (_, true) => unseen_agent,
                        };
                        assert_eq!(
                            glyph(status, background, mode, unseen, T).shape,
                            want,
                            "{status:?} background={background} {mode:?} unseen={unseen}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn an_agent_that_ended_reads_as_a_plain_shell() {
        assert_eq!(
            marker_mode(SessionMode::Interactive, true),
            SessionMode::Interactive
        );
        assert_eq!(
            marker_mode(SessionMode::Interactive, false),
            SessionMode::PlainShell
        );
        assert_eq!(
            marker_mode(SessionMode::PlainShell, true),
            SessionMode::PlainShell,
            "a shell named with an agent still reads as a shell"
        );
        let marker = |up: bool| {
            let mode = marker_mode(SessionMode::Interactive, up);
            glyph(SessionStatus::Idle, false, mode, true, T).shape
        };
        assert_eq!(
            marker(false),
            Shape::Idle,
            "its finished turn is not waiting on the user"
        );
        assert_eq!(marker(true), Shape::Waiting, "while it is up it is");
    }

    #[test]
    fn background_idle_spins_the_ring() {
        for mode in MODES {
            for unseen in [false, true] {
                let g = glyph(SessionStatus::Idle, true, mode, unseen, T);
                assert_eq!(
                    g,
                    Glyph {
                        shape: Shape::Background,
                        color: WORKING,
                        opacity: 1.0,
                        spins: true,
                    },
                    "{mode:?} unseen={unseen}"
                );
                let layers: Vec<_> = g
                    .layers(T)
                    .iter()
                    .map(|l| (l.icon, l.color, l.spins))
                    .collect();
                assert_eq!(
                    layers,
                    [
                        (STATUS_RING_ICON, WORKING, false),
                        (STATUS_ARC_ICON, WORKING, true),
                    ],
                    "the ring with the working arc turning over it, and no core"
                );
            }
        }
        assert_eq!(Shape::Background.name(), "background");
        assert_eq!(
            layers_of(SessionStatus::Idle, true),
            [(STATUS_RING_ICON, WAITING, false)],
            "the waiting ring still stands still"
        );
    }

    #[test]
    fn background_ignored_beside_working() {
        for status in STATUSES.into_iter().filter(|s| *s != SessionStatus::Idle) {
            for mode in MODES {
                for unseen in [false, true] {
                    assert_eq!(
                        glyph(status, true, mode, unseen, T),
                        glyph(status, false, mode, unseen, T),
                        "{status:?} {mode:?} unseen={unseen}"
                    );
                }
            }
        }
    }

    #[test]
    fn each_shape_has_its_colour_opacity_and_spin() {
        for status in STATUSES {
            for mode in MODES {
                for unseen in [false, true] {
                    let g = glyph(status, false, mode, unseen, T);
                    let (color, opacity, spins) = match g.shape {
                        Shape::Working | Shape::Background => (WORKING, 1.0, true),
                        Shape::Asking => (ASKING, 1.0, false),
                        Shape::Waiting => (WAITING, 1.0, false),
                        Shape::Idle | Shape::Spawning => (FAINT, 1.0, false),
                        Shape::Stopped => (FAINT, STOPPED_OPACITY, false),
                        Shape::Error => (DANGER, 1.0, false),
                    };
                    let want = Glyph {
                        shape: g.shape,
                        color,
                        opacity,
                        spins,
                    };
                    assert_eq!(g, want, "{status:?} {mode:?} unseen={unseen}");
                }
            }
        }
    }

    fn layers_of(status: SessionStatus, unseen: bool) -> Vec<(&'static str, u32, bool)> {
        glyph(status, false, SessionMode::Interactive, unseen, T)
            .layers(T)
            .into_iter()
            .map(|l| (l.icon, l.color, l.spins))
            .collect()
    }

    #[test]
    fn layers_stack_the_marks_in_their_own_colours() {
        assert_eq!(
            layers_of(SessionStatus::Working, false),
            [
                (STATUS_TRACK_ICON, WORKING, false),
                (STATUS_ARC_ICON, WORKING, true),
                (STATUS_CORE_ICON, WORKING, false),
            ],
            "only the arc spins"
        );
        assert_eq!(
            layers_of(SessionStatus::AwaitingInput, false),
            [
                (STATUS_DIAMOND_ICON, ASKING, false),
                (STATUS_QUESTION_ICON, ON_ASKING, false),
            ]
        );
        assert_eq!(
            layers_of(SessionStatus::Idle, true),
            [(STATUS_RING_ICON, WAITING, false)]
        );
        assert_eq!(
            layers_of(SessionStatus::Spawning, false),
            [(STATUS_RING_ICON, FAINT, false)]
        );
        assert_eq!(
            layers_of(SessionStatus::Error, false),
            [
                (STATUS_DOT_ICON, DANGER, false),
                (STATUS_CROSS_ICON, CROSS_COLOR, false),
            ]
        );
    }

    #[test]
    fn idle_and_stopped_draw_the_small_dot() {
        for status in [SessionStatus::Idle, SessionStatus::Stopped] {
            let layers = glyph(status, false, SessionMode::PlainShell, false, T).layers(T);
            let scales: Vec<(&str, f32)> = layers.iter().map(|l| (l.icon, l.scale)).collect();
            assert_eq!(scales, [(STATUS_DOT_ICON, IDLE_DOT_SCALE)], "{status:?}");
        }
        let error = glyph(
            SessionStatus::Error,
            false,
            SessionMode::Interactive,
            false,
            T,
        )
        .layers(T);
        assert!(error.iter().all(|l| (l.scale - 1.0).abs() < f32::EPSILON));
    }

    #[test]
    fn sizes_are_the_leaf_pill_and_footer_pixels() {
        assert!((GlyphSize::Leaf.px() - 12.0).abs() < f32::EPSILON);
        assert!((GlyphSize::Pill.px() - 9.0).abs() < f32::EPSILON);
        assert!((GlyphSize::Footer.px() - 11.0).abs() < f32::EPSILON);
    }
}
