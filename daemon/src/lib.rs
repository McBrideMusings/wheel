//! `wheeld`: holds every terminal and agent, and serves clients over a WebSocket at `/ws`
//! and web panes' folders at `/artifacts/<pane>/`.

mod driver;
mod retype;
mod program;
mod agent_feeds;
mod agents;
mod closing;
mod artifacts;
mod authorship;
mod backends;
mod external_backends;
mod links;
mod mcp;
mod outbound;
mod brief;
mod builtins;
mod cards;
mod carry;
mod claude;
mod clients;
mod codex;
mod console;
mod devices;
mod dirs;
mod files;
mod fs_pane;
mod guidance;
mod headless;
mod headless_web;
mod homes;
pub mod host;
pub mod identity;
mod keybind;
mod leases;
mod voice_agent;
mod link_patterns;
mod link_preview;
pub mod checkout;
pub mod login_path;
mod agent_homes;
pub(crate) mod fswatch;
pub mod logship;
mod mac_windows;
mod page;
mod page_agent;
mod page_files;
mod page_open;
mod page_run;
mod pane_data;
mod pane_info;
mod pi;
mod private_file;
mod posix_spawn;
#[cfg(target_os = "macos")]
mod tty_report;
mod procs;
mod program_status;
mod proxy;
mod activity;
mod push;
pub mod handoff;
pub mod pty;
mod refresh;
mod reload;
pub mod remote;
pub mod signals;
pub mod tailnet;
mod pane_feed;
mod render;
mod resume;
mod builtin_feed;
mod server;
mod settings;
mod snippets;
mod plugin_pages;
mod plugin_interest;
mod plugins;
pub use plugins::machine_listing;
mod settings_watch;
mod task_output;
mod skills;
mod store;
mod store_feed;
mod submit;
mod term_agents;
mod term_stream;
mod tokens;
mod bookmarks;
mod title_buttons;
pub mod usage;
mod views;
mod agent_events;
mod hooks;

pub use refresh::{warden, WARDEN_ARG};
#[doc(hidden)]
pub use procs::end_trees;
pub use server::{serve, AgentTiming, AppState};
pub use settings::Instance;
pub mod perms;
pub mod agent;
mod shell;
mod sites;
mod balance;
pub mod spaces;
mod status;
mod stream_time;
#[cfg(test)]
mod test_support;
mod streams;
mod items;
mod strip;
mod uploads;
mod web;
mod zone;
// perf 1793567506
// perf 1793567559
// perf 1793568137
// perf 1793570679
// perf 1793570685
// perf 1793570790
// e 1793574330
// e 1793574466
// e 1793574654
// e 1793574698
// e 1793574818
// e 1793574823
