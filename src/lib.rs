//! meniscus: the drop desktop for Safyre OS.
//!
//! The code is split in two so the logic can be tested without a screen:
//! - `model`: the page, windows, focus and key bindings. Plain Rust, no Wayland.
//! - `shell` and `backend`: the Wayland side, which turns events into model
//!   calls and draws what the model says.

pub mod cli;
pub mod model;
