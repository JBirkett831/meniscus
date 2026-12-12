//! First-start setup: the account the login screen creates when the computer
//! has no people yet. Plain Rust, no Smithay.

pub mod account;
pub mod flow;
pub mod look;
pub mod protocol;

pub use account::{RESERVED, account_name, valid_display, valid_password};
