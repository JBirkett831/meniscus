//! meniscus: the drop desktop for Safyre OS.
//!
//! The code is split so the logic can be tested without a screen:
//! - `model`: the page, windows, focus and key bindings. Plain Rust, no Wayland.
//! - `shell`: the Wayland side, which turns events into model calls and draws
//!   what the model says.
//! - `backend`: where pixels and input come from (a window inside Plasma for
//!   now; no screen at all in tests).

pub mod backend;
pub mod cli;
pub mod model;
pub mod shell;
