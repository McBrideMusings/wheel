//! The daemon's integration tests, one binary so wheeld links once.

mod common;

mod agents;
mod body_after_token;
mod builtins;
mod double_start;
mod logship;
mod mac_windows;
mod notify;
mod pane_feed;
mod page_reloads;
mod pane_shot;
mod reattach;
mod refresh_warden;
mod remote;
mod shutdown;
mod spaces;
mod stopping;
mod term_crash;
mod term_draft;
mod term_size;
mod title_buttons;
mod unknown_op;

/// Every terminal these tests start runs `/bin/sh` with an empty home, so no test waits on, or
/// depends on, the shell startup files of whoever runs it. A test about another shell names it.
/// Run before `main`: the tests share this process's environment and run at once.
#[used]
#[cfg_attr(target_vendor = "apple", unsafe(link_section = "__DATA,__mod_init_func"))]
#[cfg_attr(not(target_vendor = "apple"), unsafe(link_section = ".init_array"))]
static PLAIN_SHELL: extern "C" fn() = plain_shell;

extern "C" fn plain_shell() {
    let home = std::env::temp_dir().join("wheel-test-home");
    std::fs::create_dir_all(&home).unwrap();
    // wheeld reports a directory by its real path, and macOS's temp directory is behind a link.
    let home = std::fs::canonicalize(home).unwrap();
    // Playwright's Chromium is looked for under the home: without it the picture tests skip.
    let browsers = if cfg!(target_os = "macos") { "Library/Caches/ms-playwright" } else { ".cache/ms-playwright" };
    if let Some(real) = std::env::var_os("HOME").map(|h| std::path::Path::new(&h).join(browsers)) {
        let link = home.join(browsers);
        if real.is_dir() && real != link {
            std::fs::create_dir_all(link.parent().unwrap()).unwrap();
            // Another test process may have linked it first.
            match std::os::unix::fs::symlink(real, &link) {
                Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => panic!("cannot link {}: {e}", link.display()),
                _ => {}
            }
        }
    }
    // SAFETY: this runs before `main`, while the process has one thread.
    unsafe {
        std::env::set_var("HOME", home);
        std::env::set_var("SHELL", "/bin/sh");
        for name in ["ENV", "BASH_ENV", "ZDOTDIR", "WHEEL_USER_ZDOTDIR"] {
            std::env::remove_var(name);
        }
    }
}
