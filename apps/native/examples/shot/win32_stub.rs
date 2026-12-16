//! The non-Windows stand-in for the shot's Win32 capture.

use std::path::Path;

use anyhow::{Result, bail};
use gpui::Window;

pub fn window_address(_window: &Window) -> Result<usize> {
    bail!("the shot reads a Win32 window's pixels, so it runs on Windows only")
}

pub fn click(_address: usize, _at: (i32, i32)) -> Result<()> {
    bail!("the shot clicks a Win32 window, so it runs on Windows only")
}

pub fn wheel_down(_address: usize, _at: (i32, i32), _notches: i16) -> Result<()> {
    bail!("the shot scrolls a Win32 window, so it runs on Windows only")
}

pub fn write_settled(_address: usize, _out: &Path) -> Result<bool> {
    bail!("the shot reads a Win32 window's pixels, so it runs on Windows only")
}
