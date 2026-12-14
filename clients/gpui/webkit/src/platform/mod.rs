//! The AppKit and UIKit halves of the web host: the same functions on each, chosen by target.
#[cfg(target_os = "ios")]
mod ios;
#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "ios")]
pub use ios::*;
#[cfg(target_os = "macos")]
pub use macos::*;
