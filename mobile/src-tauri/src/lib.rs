//! The app on the phone: a page that shows the Bots of the user's computers, and the link to them.

#[cfg(target_os = "android")]
mod android;
pub mod link;
pub mod page;
pub mod rings;
#[allow(dead_code)]
#[path = "../../../crates/ade-kernel/src/server/main_chat/devices/tls.rs"]
mod tls;

pub use page::run;
