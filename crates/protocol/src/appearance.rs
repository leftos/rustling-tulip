//! A host's appearance overrides, the values they accept and the check that refuses the rest.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct AppearanceOverrides {
    /// Sidebar row + pane accent color. `None` inherits from the next
    /// appearance level.
    #[serde(default)]
    pub accent_color: Option<String>,
    /// Background color for xterm's canvas.
    #[serde(default)]
    pub terminal_background_color: Option<String>,
    /// Background color for the shell frame/chrome around the terminal.
    #[serde(default)]
    pub terminal_frame_color: Option<String>,
    /// Terminal font family. `None` inherits the next level's family.
    #[serde(default)]
    pub terminal_font_family: Option<String>,
    /// Terminal font size in px.
    #[serde(default)]
    pub terminal_font_size: Option<u16>,
    /// The older bold switch: `Some(true)` reads as weight 700 while
    /// [`Self::terminal_font_weight`] is unset. Clients no longer set it.
    #[serde(default)]
    pub terminal_font_bold: Option<bool>,
    /// The weight normal terminal text draws at, one of
    /// [`TERMINAL_FONT_WEIGHTS`]. `None` inherits the next level's weight.
    #[serde(default)]
    pub terminal_font_weight: Option<u16>,
    /// The width in px of the frame band round the terminal, within
    /// [`TERMINAL_FRAME_WIDTHS`]. `None` inherits the next level's width.
    #[serde(default)]
    pub terminal_frame_width: Option<u16>,
}

/// The terminal font sizes an appearance level may set, in px.
pub const TERMINAL_FONT_SIZES: std::ops::RangeInclusive<u16> = 8..=32;

/// The terminal frame widths an appearance level may set, in whole px; 0
/// draws no band.
pub const TERMINAL_FRAME_WIDTHS: std::ops::RangeInclusive<u16> = 0..=6;

/// The terminal font weights an appearance level may set: Regular, Medium,
/// `SemiBold` and Bold.
pub const TERMINAL_FONT_WEIGHTS: [u16; 4] = [400, 500, 600, 700];

/// Why an appearance cannot be stored.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AppearanceError {
    /// `field` holds `value`, which is not `#RRGGBB`.
    #[error("{field} must use #RRGGBB format")]
    Color { field: &'static str, value: String },
    /// The font size is outside [`TERMINAL_FONT_SIZES`].
    #[error(
        "terminal font size must be between {} and {}",
        TERMINAL_FONT_SIZES.start(),
        TERMINAL_FONT_SIZES.end()
    )]
    FontSize(u16),
    /// The frame width is outside [`TERMINAL_FRAME_WIDTHS`].
    #[error(
        "terminal frame width must be between {} and {}",
        TERMINAL_FRAME_WIDTHS.start(),
        TERMINAL_FRAME_WIDTHS.end()
    )]
    FrameWidth(u16),
}

impl AppearanceOverrides {
    /// This appearance as it is stored: colours lowercase `#rrggbb`, a
    /// blank colour or family unset, the family trimmed, a weight outside
    /// [`TERMINAL_FONT_WEIGHTS`] unset.
    ///
    /// # Errors
    ///
    /// A colour that is not `#RRGGBB` (surrounding space ignored), a font
    /// size outside [`TERMINAL_FONT_SIZES`], or a frame width outside
    /// [`TERMINAL_FRAME_WIDTHS`].
    pub fn normalized(&self) -> Result<Self, AppearanceError> {
        let accent_color = normalized_color(self.accent_color.as_deref(), "accent color")?;
        let terminal_background_color = normalized_color(
            self.terminal_background_color.as_deref(),
            "terminal background color",
        )?;
        let terminal_frame_color =
            normalized_color(self.terminal_frame_color.as_deref(), "terminal frame color")?;
        if let Some(size) = self.terminal_font_size
            && !TERMINAL_FONT_SIZES.contains(&size)
        {
            return Err(AppearanceError::FontSize(size));
        }
        if let Some(width) = self.terminal_frame_width
            && !TERMINAL_FRAME_WIDTHS.contains(&width)
        {
            return Err(AppearanceError::FrameWidth(width));
        }
        Ok(Self {
            accent_color,
            terminal_background_color,
            terminal_frame_color,
            terminal_font_family: self.terminal_font_family.as_deref().and_then(|family| {
                let trimmed = family.trim();
                (!trimmed.is_empty()).then(|| trimmed.to_owned())
            }),
            terminal_font_size: self.terminal_font_size,
            terminal_font_bold: self.terminal_font_bold,
            terminal_font_weight: self
                .terminal_font_weight
                .filter(|weight| TERMINAL_FONT_WEIGHTS.contains(weight)),
            terminal_frame_width: self.terminal_frame_width,
        })
    }
}

/// `color` as lowercase `#rrggbb`; blank is unset.
fn normalized_color(
    color: Option<&str>,
    field: &'static str,
) -> Result<Option<String>, AppearanceError> {
    let Some(raw) = color else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    match trimmed.strip_prefix('#') {
        Some(hex) if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) => {
            Ok(Some(format!("#{}", hex.to_ascii_lowercase())))
        }
        _ => Err(AppearanceError::Color {
            field,
            value: raw.to_owned(),
        }),
    }
}
