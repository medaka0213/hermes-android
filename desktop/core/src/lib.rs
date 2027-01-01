//! What every Hermes client front end shares, with no UI in it: the Gateway connection
//! ([`gateway`], [`net`]), the saved sign-in ([`session`]), the attached conversation ([`live`]), watching
//! for notifications ([`watch`]), turning stored rows into history pages ([`transcript`]) and the
//! bounded caches that keep going back and forth between conversations from growing ([`cache`]).
//!
//! The desktop and Android builds of the iced client use it as it is. A front end parses reply
//! Markdown into its own type by handing [`gateway::serve`] a parser, which runs on the
//! connection's task rather than the UI thread.

pub mod cache;
pub mod controls;
pub mod gateway;
pub mod images;
pub mod live;
pub mod net;
pub mod reason;
pub mod session;
pub mod tasks;
pub mod transcript;
pub mod update;
pub mod voice;
pub mod watch;
