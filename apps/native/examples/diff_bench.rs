//! Times the side-by-side diff view in a real window, then quits: the model
//! build over a synthetic 5,000-line pair (about a tenth of the lines
//! changed, a few of them 2,000 characters long), loading the grammars and
//! highlighting the new side as Rust, the time from opening the
//! window to its first drawn rows, and the worst of 200 scroll steps driven
//! through the list's scroll handle. Then it turns word wrap on, timing the
//! draw that lays the rows out, repeats the scroll steps, and times the draws
//! that lay the rows out again as the view changes width. It talks to no
//! daemon.
//!
//! With `RUSTLING_TULIP_OFFSCREEN_WINDOW` set to a non-empty value the window
//! opens cloaked and is never activated, as the client's does.
//!
//! `cargo run --release -p rustling-tulip-native --example diff_bench`

use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, Context, Entity, ScrollStrategy, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use rustling_tulip_native::diff_model::{DiffModel, DiffOptions};
use rustling_tulip_native::diff_view::DiffView;
use rustling_tulip_native::fonts::{self, FontSettings};
use rustling_tulip_native::offscreen::{requested, show_cloaked};
use rustling_tulip_native::syntax;

/// The window's size in logical pixels, the client's own.
const WINDOW_SIZE: (u16, u16) = (1000, 640);
const LINES: usize = 5_000;
const STEPS: usize = 200;
/// How many rows each scroll step moves down.
const STEP_ROWS: usize = 25;
/// The narrower width the column-change run alternates with the window's own.
const NARROW_WIDTH: u16 = 900;
/// How many column changes that run times.
const COLUMN_CHANGES: usize = 20;

fn main() {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .init();
    gpui_platform::application().run(|cx: &mut App| {
        fonts::register_bundled(cx);
        let (old, new) = synthetic_pair();
        let started = Instant::now();
        let model = DiffModel::build(&old, &new, DiffOptions::default());
        let build = started.elapsed();
        tracing::info!(
            rows = model.rows().len(),
            hunks = model.change_count(),
            ?build,
            "model built"
        );
        time_highlighting(&new);
        open(model, cx);
    });
}

/// Times loading the grammars, then highlighting `text` as Rust with no
/// deadline, so a run past the client's limit still reports its time.
fn time_highlighting(text: &str) {
    let started = Instant::now();
    let grammar = syntax::syntax_for("rust");
    let load = started.elapsed();
    let Some(grammar) = grammar else {
        tracing::error!("no Rust grammar");
        return;
    };
    let started = Instant::now();
    let far = started + Duration::from_secs(3600);
    let never = AtomicBool::new(false);
    let lines =
        syntax::highlight(text, grammar, syntax::syntax_set(), far, &never).map_or(0, |l| l.len());
    let highlight = started.elapsed();
    tracing::info!(
        lines,
        ?load,
        ?highlight,
        within_limit = highlight < syntax::TIME_LIMIT,
        "highlighted the new side"
    );
}

/// A Rust-like 5,000-line text and a copy with every tenth line edited; the
/// lines at 503, 1503, … are 2,000-character literals, edited too.
fn synthetic_pair() -> (String, String) {
    let (mut old, mut new) = (String::new(), String::new());
    for i in 0..LINES {
        let line = if i % 1000 == 503 {
            format!("    let blob = \"{}\";", "0123456789abcdef".repeat(125))
        } else {
            match i % 6 {
                0 => format!("fn item_{i}(value: u32) -> u32 {{"),
                1 => format!("    let total = value * {i} + {};", i % 13),
                2 => format!("    // step {i}: fold the running total"),
                3 => format!("    let next = total.wrapping_add({});", i % 7),
                4 => "    next".to_owned(),
                _ => "}".to_owned(),
            }
        };
        old.push_str(&line);
        old.push('\n');
        new.push_str(&line);
        if i % 10 == 3 {
            new.push_str(" // edited");
        }
        new.push('\n');
    }
    (old, new)
}

/// The window's root: the diff view at a width the bench sets.
struct Stage {
    view: Entity<DiffView>,
    width: u16,
}

impl Render for Stage {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .h_full()
            .w(px(self.width.into()))
            .child(self.view.clone())
    }
}

/// What the bench has measured so far, for one wrap setting.
struct Bench {
    /// Whether the steps run with word wrap on.
    wrap: bool,
    stage: Entity<Stage>,
    view: Entity<DiffView>,
    opened_at: Instant,
    step: usize,
    worst_draw: Duration,
    total_draw: Duration,
    worst_frame: Duration,
    last_frame: Instant,
}

fn open(model: DiffModel, cx: &mut App) {
    let offscreen = requested();
    let (width, height) = WINDOW_SIZE;
    let bounds = Bounds::centered(None, size(px(width.into()), px(height.into())), cx);
    let opened_at = Instant::now();
    let opened = cx.open_window_sync(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            focus: !offscreen,
            show: !offscreen,
            ..Default::default()
        },
        move |window, cx| {
            if offscreen {
                show_cloaked(window, WINDOW_SIZE);
            }
            let view = cx.new(|cx| DiffView::new(model, FontSettings::default(), cx));
            let stage = cx.new(|_| Stage {
                view: view.clone(),
                width,
            });
            let bench = Bench {
                wrap: false,
                stage: stage.clone(),
                view,
                opened_at,
                step: 0,
                worst_draw: Duration::ZERO,
                total_draw: Duration::ZERO,
                worst_frame: Duration::ZERO,
                last_frame: opened_at,
            };
            window.on_next_frame(move |window, cx| wait_for_first_draw(bench, window, cx));
            stage
        },
    );
    match opened {
        Err(err) => {
            tracing::error!("opening the window: {err:#}");
            cx.quit();
        }
        Ok(_) if !offscreen => cx.activate(true),
        Ok(_) => {}
    }
}

/// Waits frame by frame until the view has drawn rows, then starts the
/// scroll steps.
fn wait_for_first_draw(bench: Bench, window: &mut Window, cx: &mut App) {
    if bench.view.read(cx).rendered_rows().is_empty() {
        window.refresh();
        window.on_next_frame(move |window, cx| wait_for_first_draw(bench, window, cx));
        return;
    }
    tracing::info!(first_draw = ?bench.opened_at.elapsed(), "window open to its first drawn rows");
    let bench = Bench {
        last_frame: Instant::now(),
        ..bench
    };
    scroll_step(bench, window, cx);
}

/// One scroll step: moves the list down, times a draw of the window, and
/// schedules the next step on the next frame; after the last, reports and
/// goes on to the wrapped steps, or from those to the column changes.
fn scroll_step(mut bench: Bench, window: &mut Window, cx: &mut App) {
    let now = Instant::now();
    if bench.step > 0 {
        bench.worst_frame = bench.worst_frame.max(now - bench.last_frame);
    }
    bench.last_frame = now;
    if bench.step == STEPS {
        tracing::info!(
            wrap = bench.wrap,
            steps = STEPS,
            worst_draw = ?bench.worst_draw,
            mean_draw = ?bench.total_draw / u32::try_from(STEPS).unwrap_or(1),
            worst_frame = ?bench.worst_frame,
            "scroll steps"
        );
        if bench.wrap {
            change_columns(&bench, window, cx);
        } else {
            turn_wrap_on(bench, window, cx);
        }
        return;
    }
    let (handle, rows) = {
        let view = bench.view.read(cx);
        (view.scroll_handle().clone(), view.visual_rows())
    };
    handle.scroll_to_item_strict(
        (bench.step + 1) * STEP_ROWS % rows.max(1),
        ScrollStrategy::Top,
    );
    let started = Instant::now();
    window.draw(cx).clear(cx);
    let took = started.elapsed();
    bench.worst_draw = bench.worst_draw.max(took);
    bench.total_draw += took;
    bench.step += 1;
    window.refresh();
    window.on_next_frame(move |window, cx| scroll_step(bench, window, cx));
}

/// Turns word wrap on, times the draw that lays the rows out, and starts the
/// scroll steps over.
fn turn_wrap_on(bench: Bench, window: &mut Window, cx: &mut App) {
    bench.view.update(cx, |view, cx| view.set_wrap(true, cx));
    window.refresh();
    let started = Instant::now();
    window.draw(cx).clear(cx);
    let took = started.elapsed();
    let rows = bench.view.read(cx).visual_rows();
    tracing::info!(rows, layout_and_draw = ?took, "wrap turned on");
    let bench = Bench {
        wrap: true,
        step: 0,
        worst_draw: Duration::ZERO,
        total_draw: Duration::ZERO,
        worst_frame: Duration::ZERO,
        last_frame: Instant::now(),
        ..bench
    };
    window.refresh();
    window.on_next_frame(move |window, cx| scroll_step(bench, window, cx));
}

/// The column-change run: the stage alternates between two widths, and the
/// draw that lays the rows out for the new one is timed, all in this frame, so
/// no draw of the window's own lays them out first. Reports and quits.
fn change_columns(bench: &Bench, window: &mut Window, cx: &mut App) {
    let (wide, _) = WINDOW_SIZE;
    let (mut changed, mut worst, mut total) = (0_u32, Duration::ZERO, Duration::ZERO);
    for change in 0..COLUMN_CHANGES {
        let width = if change.is_multiple_of(2) {
            NARROW_WIDTH
        } else {
            wide
        };
        bench.stage.update(cx, |stage, _| stage.width = width);
        // The first draw at a width records the text column's, and the next
        // lays the rows out for it.
        window.refresh();
        window.draw(cx).clear(cx);
        let before = bench.view.read(cx).visual_rows();
        window.refresh();
        let started = Instant::now();
        window.draw(cx).clear(cx);
        let took = started.elapsed();
        if bench.view.read(cx).visual_rows() != before {
            changed += 1;
            worst = worst.max(took);
            total += took;
        }
    }
    tracing::info!(
        changes = COLUMN_CHANGES,
        changed,
        worst_layout_and_draw = ?worst,
        mean_layout_and_draw = ?total / changed.max(1),
        "column changes"
    );
    cx.quit();
}
