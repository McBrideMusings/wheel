//! `wheel-commands`: Wheel's command backend. `wheeld` runs it, in the package folder, for a plugin
//! package whose `wheel-plugin.toml` has a `[commands]` table (`docs/plugin-runtime.md`, "Command
//! backend"). `wheel-commands __guard` is the guard it starts for itself.

mod bounded;
mod commands;

fn main() -> anyhow::Result<()> {
    match std::env::args().nth(1).as_deref() {
        None => {
            let status = tokio::runtime::Runtime::new()?.block_on(commands::run())?;
            std::process::exit(status);
        }
        Some("__guard") => bounded::hold(std::io::stdin().lock()),
        Some(other) => anyhow::bail!("wheel-commands takes no arguments (got {other}); run it in a plugin package folder"),
    }
    Ok(())
}
