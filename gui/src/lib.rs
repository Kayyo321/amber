//! Amber's graphical client. It speaks client protocol 1 to `amber client`
//! and renders what it is given; see `README.md` for the trust boundary.

pub mod app;
pub mod client;
pub mod launch;
pub mod protocol;
pub mod ui;

pub use app::App;
