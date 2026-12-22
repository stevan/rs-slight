//! The host side of the `slight` command: what the interpreter is given
//! beyond the language itself: the terminal, and fetching over HTTP.

#[cfg(feature = "net")]
pub mod net;
pub mod tty;
pub mod widgets;
