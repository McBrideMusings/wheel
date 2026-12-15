//! Screens and pieces of screens the Mac client and the iPhone app both draw, with GPUI and no
//! platform of their own. A platform piece (an SF Symbol raster, a pasteboard) comes in as an
//! argument or a trait, as `wheel-plugin-view`'s `PluginClient` does it.
pub mod agent_body;
pub mod cards;
pub mod charts;
pub mod chat;
pub mod chat_lines;
pub mod composer;
pub mod diagrams;
pub mod editor;
pub mod files;
pub mod home;
pub mod perms;
pub mod rem;
pub mod shrink;
pub mod tile;
pub mod transcript;
pub mod status;
pub mod terminal;
