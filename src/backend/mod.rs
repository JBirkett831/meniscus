//! Backends: where meniscus gets its pixels and input from.
//!
//! - `winit`: a window inside the current desktop (milestone 1).
//! - `none`: no screen at all, driven by tests.
//! - `offscreen`: draws test scenes to PNG on the GPU, for checking the look.
//! - `tty`: the real screen, as the login session (milestone 5).

pub mod none;
pub mod offscreen;
pub mod tty;
pub mod winit;
