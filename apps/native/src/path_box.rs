//! The path box a tab header draws: the file's name whole, then its folder
//! dimmed, which gives up its end to an ellipsis as room runs out. The viewer
//! tab's header and the diff tab's header share it.

use gpui::{Div, Pixels, SharedString, Stateful, StyledText, div, prelude::*, px, relative};

use crate::diff_tab::split_path;
use crate::driver_id::DriverId as _;
use crate::ellipsis::ellipsized;
use crate::tooltip;
use crate::ui_theme::UiTheme;

/// The room between the file name and its folder, in px.
pub(crate) const PATH_GAP: f32 = 6.0;
/// The narrowest the folder box draws at, in ems of the header's text size:
/// room for a character, a kept `/` and `…` at any UI weight; with less
/// room it wraps out of sight.
pub(crate) const PATH_FOLDER_MIN: f32 = 2.5;
/// The path's line height, as a multiple of its text size.
const PATH_LINE_HEIGHT: f32 = 1.625;

/// The selectors of a header's path box: the whole box, the file name and
/// the folder. The name's and the folder's are their ellipsis probe ids too.
pub(crate) struct PathBoxIds {
    pub(crate) root: &'static str,
    pub(crate) name: &'static str,
    pub(crate) folder: &'static str,
}

/// The file name whole, then its folder, which gives up its end to an
/// ellipsis as room runs out; the full path is the tooltip over either text.
/// The box takes the header's free room. The folder's slot wraps to a
/// second, clipped line once less than [`PATH_FOLDER_MIN`] ems of it would
/// fit beside the name, so it never shows a lone `…`; only then is the name
/// cut at its end, as it never grows past the box. `text` is the header's
/// text size.
pub(crate) fn path_box(ids: &PathBoxIds, path: &str, t: &UiTheme, text: Pixels) -> Stateful<Div> {
    let line = text * PATH_LINE_HEIGHT;
    let (name, folder) = split_path(path);
    let (root, name_id) = (ids.root, ids.name);
    let name = ellipsis_box()
        .driver_id(move || name_id.to_owned())
        .id(name_id)
        .flex_none()
        .max_w(relative(1.0))
        .text_color(gpui::rgb(t.text))
        .children(ellipsized(
            name_id,
            SharedString::from(name.to_owned()),
            StyledText::new(name.to_owned()),
        ))
        .tooltip(tooltip(path.to_owned()));
    div()
        .id(root)
        .driver_id(move || root.to_owned())
        .flex()
        .flex_1()
        .flex_wrap()
        .h(line)
        .line_height(line)
        .gap(px(PATH_GAP))
        .min_w(px(0.0))
        .overflow_hidden()
        .whitespace_nowrap()
        .child(name)
        .when(!folder.is_empty(), |row| {
            row.child(folder_slot(ids.folder, folder, path, t, text))
        })
}

/// A box that cuts its text at its end rather than overflow.
fn ellipsis_box() -> Div {
    div()
        .relative()
        .min_w(px(0.0))
        .overflow_hidden()
        .whitespace_nowrap()
}

/// The folder's slot, tagged `id`: never narrower than
/// [`PATH_FOLDER_MIN`] ems of `text`, holding `folder` dimmed and cut at
/// its end, with `path` as its tooltip.
fn folder_slot(id: &'static str, folder: &str, path: &str, t: &UiTheme, text: Pixels) -> Div {
    let folder_min = text * PATH_FOLDER_MIN;
    div()
        .driver_id(move || id.to_owned())
        .flex()
        .flex_1()
        .flex_basis(folder_min)
        .min_w(folder_min)
        .overflow_hidden()
        .child(
            ellipsis_box()
                .id(id)
                .flex_none()
                .max_w(relative(1.0))
                .text_color(gpui::rgb(t.subtle))
                .children(ellipsized(
                    id,
                    SharedString::from(folder.to_owned()),
                    StyledText::new(folder.to_owned()),
                ))
                .tooltip(tooltip(path.to_owned())),
        )
}
