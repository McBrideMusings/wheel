use std::io::Read as _;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use clap::Parser;
use wheel_proto::{ClientMsg, ServerMsg, TailnetInfo};
use tokio::signal::unix::{signal, SignalKind};
use tracing_subscriber::{fmt, prelude::*, EnvFilter};

/// The wheel daemon: owns terminals and agents; clients attach over a WebSocket.
#[derive(Parser)]
struct Args {
    /// Address to listen on.
    #[arg(long, default_value = wheel_proto::DEFAULT_LISTEN)]
    listen: String,
    /// Which daemon this is: its files default to ~/Library/Application Support/<instance> and
    /// ~/Library/Logs/<instance> on macOS, ~/.local/share/<instance> and ~/.local/state/<instance>
    /// on Linux. The dev build runs as wheel-dev.
    #[arg(long, default_value = wheel_proto::DEFAULT_INSTANCE)]
    instance: String,
    /// This instance's own directory: its token and saved layout.
    /// Defaults to ~/Library/Application Support/<instance> (~/.local/share/<instance> on Linux).
    #[arg(long)]
    support_dir: Option<PathBuf>,
    /// This machine's `wheel.toml`: its settings and `machine` artifact entries, with those artifacts'
    /// folders in `artifacts/` beside it. Defaults to
    /// ~/.wheel/wheel.toml; a test or swarm daemon names its own so it never touches the real one.
    #[arg(long)]
    machine_file: Option<PathBuf>,
    /// Directory for wheeld.log. Defaults to ~/Library/Logs/<instance> (~/.local/state/<instance>
    /// on Linux).
    #[arg(long)]
    log_dir: Option<PathBuf>,
    /// File holding the client token; created with mode 0600 if missing.
    /// Defaults to `token` in the support directory.
    #[arg(long)]
    token_file: Option<PathBuf>,
    /// File the spaces and their layouts are saved to and restored from.
    /// Defaults to `spaces.json` in the support directory.
    #[arg(long)]
    state_file: Option<PathBuf>,
    /// The `wheel` program to link into terminals and agents. The app's launch agent names
    /// `Helpers/wheel` in the app that installed this wheeld; a build run from cargo's target
    /// directory names its own.
    #[arg(long)]
    cli: Option<PathBuf>,
    /// Read Claude usage from this JSON file instead of the usage endpoint, for checks that need a
    /// known reading. The file holds the endpoint's answer, plus optional top-level `plan` and
    /// `email`; `{"fail": "<why>"}` makes the read fail and `{"not_logged_in": "<why>"}` makes the
    /// login missing. The file is read again on every read.
    #[arg(long)]
    usage_fixture: Option<PathBuf>,
    /// Take PATH from the user's interactive login shell rather than the environment wheeld
    /// started in. The app's launch agent passes it: launchd starts wheeld with only the system's
    /// PATH, where neither an agent's program nor most tools a terminal user expects are found.
    #[arg(long)]
    path_from_login_shell: bool,
    /// Print the hash of the source this wheeld was built from and exit. The app's build writes it
    /// beside the bundled wheeld, so the app can tell whether the running one differs.
    #[arg(long)]
    source_hash: bool,
    /// Print this wheeld's compatibility level (the last entry of `BREAKS`) and exit. The app's
    /// build writes it beside the bundled wheeld, so a deploy can tell whether the running one is
    /// at the level the new app needs.
    #[arg(long)]
    compat: bool,
    /// Print the plugin packages in DIR as `wheel plugin ls --json` does, with no wheeld running,
    /// and exit. The Linux plugin deploy reads this Mac's with it.
    #[arg(long, value_name = "DIR")]
    list_plugins: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(clap::Subcommand)]
enum Command {
    /// Ask the wheeld running at `--listen` (its token from `--token-file` or this instance's
    /// support directory) for a one-time pairing code, and print it as JSON and as a terminal QR:
    /// what a device pairs with when this host has no screen and no `wheel`.
    Pair {
        /// The address the code names, one of those `wheel remote info` lists; a Tailscale
        /// address when there is one, else the first IP.
        #[arg(long)]
        address: Option<String>,
    },
    /// This host's tailnet node (ADR-0062), for a host with no screen and no `wheel`.
    #[command(subcommand)]
    Tailnet(TailnetCommand),
}

#[derive(clap::Subcommand)]
enum TailnetCommand {
    /// Turn the node on and wait until it serves: print Tailscale's login link (and a QR) when it
    /// needs one, then the address a client adds. Without a terminal on stdout, print the node's
    /// state as one JSON line once it is connected or waits on a person, and exit.
    Up,
    /// Turn the node off.
    Down,
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into()))
}

/// The addresses `--listen` names. The local listener is plaintext and takes the token file's
/// token, so it is offered to this machine only.
async fn loopback(listen: &str) -> anyhow::Result<Vec<std::net::SocketAddr>> {
    let found: Vec<_> = tokio::net::lookup_host(listen)
        .await
        .map_err(|e| anyhow::anyhow!("--listen {listen}: {e}"))?
        .collect();
    anyhow::ensure!(
        !found.is_empty() && found.iter().all(|a| a.ip().is_loopback()),
        "--listen {listen} is not a loopback address; to offer Wheel to other machines set remote.listen in wheel.toml"
    );
    Ok(found)
}

/// Read the client token, creating a random one readable only by this user if none exists.
fn load_token(path: &Path) -> anyhow::Result<String> {
    if let Ok(token) = std::fs::read_to_string(path) {
        let mode = std::fs::metadata(path)?.permissions().mode() & 0o777;
        anyhow::ensure!(
            mode & 0o077 == 0,
            "{} is readable by other users (mode {mode:o}); chmod 600 it",
            path.display()
        );
        let token = token.trim().to_string();
        // An empty token would let a request with `?token=` in.
        anyhow::ensure!(!token.is_empty(), "{} is empty; delete it and wheeld writes a new token", path.display());
        return Ok(token);
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut raw = [0u8; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut raw)?;
    let token: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    std::io::Write::write_all(&mut file, token.as_bytes())?;
    Ok(token)
}

/// What bare `wheeld` prints: what it is, the commands a person types, and where the rest is.
const SHORT_HELP: &str = "\
wheeld runs Wheel's terminals and agents for the apps that connect to it.

Usage: wheeld [OPTIONS]            run the daemon
       wheeld <COMMAND>

Commands:
  tailnet up     put this machine on your tailnet, printing the login link and the address
  tailnet down   take it off
  pair           print a one-time pairing code for a device

Examples:
  wheeld tailnet up
  wheeld pair

Run `wheeld --help` for every option.
";

fn main() -> anyhow::Result<()> {
    // A refresh's warden is this binary, and it must be watching before anything else runs.
    if std::env::args().nth(1).as_deref() == Some(wheeld::WARDEN_ARG) {
        wheeld::warden();
    }
    // As is the step that gives a new terminal its shell.
    if std::env::args().nth(1).as_deref() == Some(wheeld::TTY_ARG) {
        wheeld::take_terminal();
    }
    // Before any thread starts: the variable is only for this process.
    let handoff = wheeld::handoff::take_env();
    // A Linux wheeld is used from another machine: nothing it starts may reach this one's desktop
    // (a program's copy would land on the clipboard here, not the person's).
    if cfg!(target_os = "linux") {
        for name in ["DISPLAY", "WAYLAND_DISPLAY"] {
            // SAFETY: before any thread of wheeld's own starts.
            unsafe { std::env::remove_var(name) };
        }
    }
    // Typed bare, wheeld says what it is; every launcher starts the daemon with its flags.
    if std::env::args_os().len() == 1 {
        print!("{SHORT_HELP}");
        return Ok(());
    }
    let mut args = Args::parse();
    if args.source_hash {
        println!("{}", env!("WHEELD_SOURCE_HASH"));
        return Ok(());
    }
    if args.compat {
        println!("{}", wheel_proto::COMPAT);
        return Ok(());
    }
    if let Some(dir) = &args.list_plugins {
        println!("{}", serde_json::to_string(&wheeld::machine_listing(dir))?);
        return Ok(());
    }
    if let Some(command) = args.command.take() {
        let token_file = match args.token_file.clone() {
            Some(path) => path,
            None => match args.support_dir.clone() {
                Some(dir) => dir,
                None => wheel_proto::support_dir(&args.instance)?,
            }
            .join("token"),
        };
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
        return runtime.block_on(async {
            let mut local = Local::connect(&args.listen, &token_file).await?;
            match command {
                Command::Pair { address } => {
                    // Where the setting that turns remote access on lives, for the error when it is off.
                    let setting = format!(
                        "{} in {}",
                        match args.instance == wheel_proto::DEFAULT_INSTANCE {
                            true => "remote.listen".to_string(),
                            false => format!("remote.{}.listen", args.instance),
                        },
                        args.machine_file.clone().unwrap_or_else(|| home().join(".wheel/wheel.toml")).display()
                    );
                    pair(&mut local, address, &setting).await
                }
                Command::Tailnet(TailnetCommand::Up) => {
                    tailnet_up(&mut local, std::io::IsTerminal::is_terminal(&std::io::stdout())).await
                }
                Command::Tailnet(TailnetCommand::Down) => {
                    local.call(|req| ClientMsg::TailnetSet { req: Some(req), enabled: false }).await?;
                    println!("the tailnet node is off");
                    Ok(())
                }
            }
        });
    }
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(run(args, handoff))
}

/// Raises the soft open-file limit to the hard limit, since launchd and systemd start wheeld at
/// 256 and 1024, and every agent holds a pty and pipes. Returns the soft limit before and after.
fn raise_open_file_limit() -> std::io::Result<(u64, u64)> {
    let mut lim = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut lim) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let from = lim.rlim_cur;
    // Capped at macOS's OPEN_MAX (10240): macOS refuses an unlimited soft limit, Linux one past
    // fs.nr_open, and every shell and agent wheeld starts inherits the value.
    let want = lim.rlim_max.min(10240);
    if want <= from {
        return Ok((from, from));
    }
    lim.rlim_cur = want;
    if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &lim) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok((from, want))
}

/// A client of the running wheeld on this host, for the subcommands a host with no `wheel` runs.
struct Local {
    ws: tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    next_req: u64,
    /// Frames that arrived while waiting for a reply, for `event` to hand out.
    held: std::collections::VecDeque<ServerMsg>,
}

impl Local {
    const WAIT: std::time::Duration = std::time::Duration::from_secs(10);

    async fn connect(listen: &str, token_file: &Path) -> anyhow::Result<Local> {
        loopback(listen).await?;
        let token = std::fs::read_to_string(token_file)
            .map_err(|e| anyhow::anyhow!("read token from {}: {e}", token_file.display()))?;
        let url = format!("ws://{listen}/ws?token={}", token.trim());
        let (ws, _) = tokio::time::timeout(Self::WAIT, tokio_tungstenite::connect_async(url))
            .await
            .map_err(|_| anyhow::anyhow!("wheeld at {listen} took no connection within 10s"))?
            .map_err(|e| anyhow::anyhow!("connect to wheeld at {listen}: {e}"))?;
        Ok(Local { ws, next_req: 0, held: Default::default() })
    }

    /// The next frame, or None when `wait` passes first.
    async fn frame(&mut self, wait: std::time::Duration) -> anyhow::Result<Option<ServerMsg>> {
        use futures_util::StreamExt as _;
        use tokio_tungstenite::tungstenite::Message;
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            let frame = match tokio::time::timeout_at(deadline, self.ws.next()).await {
                Err(_) => return Ok(None),
                Ok(None) => anyhow::bail!("wheeld closed the connection"),
                Ok(Some(frame)) => frame?,
            };
            let Message::Text(text) = frame else { continue };
            if let Ok(msg) = serde_json::from_str::<ServerMsg>(&text) {
                return Ok(Some(msg));
            }
        }
    }

    /// Send the request `msg` makes from its `req` and wait 10s for its reply.
    async fn call(&mut self, msg: impl FnOnce(u64) -> ClientMsg) -> anyhow::Result<ServerMsg> {
        use futures_util::SinkExt as _;
        self.next_req += 1;
        let req = self.next_req;
        let text = serde_json::to_string(&msg(req))?;
        self.ws.send(tokio_tungstenite::tungstenite::Message::Text(text.into())).await?;
        let deadline = tokio::time::Instant::now() + Self::WAIT;
        loop {
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            let Some(reply) = self.frame(left).await? else {
                anyhow::bail!("no reply from wheeld within 10s");
            };
            if reply.req() != Some(req) {
                self.held.push_back(reply);
                continue;
            }
            if let ServerMsg::Error { message, .. } = reply {
                anyhow::bail!("{message}");
            }
            return Ok(reply);
        }
    }

    /// The next pushed frame, held ones first, or None when `wait` passes first.
    async fn event(&mut self, wait: std::time::Duration) -> anyhow::Result<Option<ServerMsg>> {
        match self.held.pop_front() {
            Some(msg) => Ok(Some(msg)),
            None => self.frame(wait).await,
        }
    }
}

/// `wheeld pair`: ask the running wheeld the two things a pairing code holds.
async fn pair(local: &mut Local, address: Option<String>, setting: &str) -> anyhow::Result<()> {
    let ServerMsg::Remote { listen: remote, addresses, port, fingerprint, problem, .. } =
        local.call(|req| ClientMsg::RemoteInfo { req: Some(req) }).await?
    else {
        anyhow::bail!("unexpected reply to remote_info");
    };
    anyhow::ensure!(remote.is_some(), "remote access is off: set {setting}");
    if let Some(problem) = problem {
        anyhow::bail!("remote access did not start: {problem}");
    }
    let address =
        wheel_proto::pairing::choose_address(&addresses, address.as_deref()).map_err(anyhow::Error::msg)?;
    let ServerMsg::Pairing { token, .. } = local.call(|req| ClientMsg::PairingIssue { req: Some(req) }).await? else {
        anyhow::bail!("unexpected reply to pairing_issue");
    };
    let code = wheel_proto::pairing::code(&fingerprint, &token, &address, port);
    println!("{code}");
    print!("{}", wheel_proto::pairing::qr(&code).map_err(anyhow::Error::msg)?);
    Ok(())
}

/// The node's state now, from `remote_info`.
async fn tailnet_now(local: &mut Local) -> anyhow::Result<TailnetInfo> {
    match local.call(|req| ClientMsg::RemoteInfo { req: Some(req) }).await? {
        ServerMsg::Remote { tailnet, .. } => Ok(tailnet),
        _ => anyhow::bail!("unexpected reply to remote_info"),
    }
}

/// What `tailnet up` does on seeing the node in `now`, having last seen `before`. `waits` is false
/// without a terminal: then a state that needs a person ends it too.
#[derive(Debug, PartialEq)]
enum UpStep {
    Wait,
    Say(String),
    Login(String),
    Done(Option<String>),
}

fn tailnet_step(before: Option<&TailnetInfo>, now: &TailnetInfo, waits: bool) -> UpStep {
    use wheel_proto::TailnetState as S;
    let moved = before.is_none_or(|b| b != now);
    let problem = || now.problem.clone().unwrap_or_else(|| "the tailnet node failed".into());
    match now.state {
        S::Running => UpStep::Done(None),
        S::Failed if !waits => UpStep::Done(Some(problem())),
        S::NeedsLogin | S::NeedsApproval if !waits => UpStep::Done(None),
        _ if !moved => UpStep::Wait,
        // wheeld restarts a failed node on its own, so a person watching keeps waiting for it.
        S::Failed => UpStep::Say(format!("{}; wheeld tries again shortly…", problem())),
        S::NeedsLogin => match &now.login_url {
            Some(url) => UpStep::Login(url.clone()),
            None => UpStep::Wait,
        },
        S::NeedsApproval => UpStep::Say("Logged in; waiting for a tailnet admin to approve the device…".into()),
        S::Starting => match &now.url {
            Some(url) => UpStep::Say(format!("Getting an HTTPS certificate for {url}; the first one takes up to a minute…")),
            None => UpStep::Wait,
        },
        S::Off => UpStep::Wait,
    }
}

/// `wheeld tailnet up`: turn the node on and follow it until it serves (ADR-0062).
async fn tailnet_up(local: &mut Local, terminal: bool) -> anyhow::Result<()> {
    let mut seen = tailnet_now(local).await?;
    if seen.state != wheel_proto::TailnetState::Running {
        local.call(|req| ClientMsg::TailnetSet { req: Some(req), enabled: true }).await?;
        if terminal {
            println!("Turning on the tailnet node…");
        }
        seen = tailnet_now(local).await?;
        // Changes pushed before that reply are older than `seen`.
        local.held.clear();
    }
    let mut before: Option<TailnetInfo> = None;
    // Without a terminal nobody is watching: a node that never reaches a state worth reporting
    // ends the command rather than hang a script.
    let deadline = (!terminal).then(|| tokio::time::Instant::now() + std::time::Duration::from_secs(60));
    loop {
        match tailnet_step(before.as_ref(), &seen, terminal) {
            UpStep::Done(problem) => {
                if !terminal {
                    println!("{}", serde_json::to_string(&seen)?);
                } else if let Some(url) = seen.url.as_deref().filter(|_| problem.is_none()) {
                    println!("Connected.\n\n  {url}\n\nAdd it in the Mac app (Add Remote Host…) or with: wheel server add {url}");
                }
                return match problem {
                    Some(problem) => Err(anyhow::anyhow!(problem)),
                    None => Ok(()),
                };
            }
            UpStep::Login(url) => {
                println!("Log it in to your tailnet:\n\n  {url}\n");
                print!("{}", wheel_proto::pairing::qr(&url).map_err(anyhow::Error::msg)?);
                println!("Waiting for you to log in… (Ctrl-C stops waiting; the node stays on)");
            }
            UpStep::Say(line) => println!("{line}"),
            UpStep::Wait => {}
        }
        before = Some(seen.clone());
        let wait = match deadline {
            Some(at) => at.saturating_duration_since(tokio::time::Instant::now()),
            None => std::time::Duration::from_secs(3600),
        };
        if wait.is_zero() {
            println!("{}", serde_json::to_string(&seen)?);
            anyhow::bail!("the tailnet node did not connect or ask for a login within 60s");
        }
        if let Some(ServerMsg::TailnetChanged { tailnet }) = local.event(wait).await? {
            seen = tailnet;
        }
    }
}

async fn run(mut args: Args, handoff: Option<PathBuf>) -> anyhow::Result<()> {
    let log_dir = match args.log_dir.take() {
        Some(dir) => dir,
        None => wheel_proto::log_dir(&args.instance)?,
    };
    std::fs::create_dir_all(&log_dir)?;
    let log_path = log_dir.join("wheeld.log");
    let instance = wheeld::Instance {
        name: args.instance.clone(),
        throwaway: args.support_dir.is_some() && args.machine_file.is_none(),
    };
    let support = match args.support_dir.take() {
        Some(dir) => dir,
        None => wheel_proto::support_dir(&args.instance)?,
    };
    // Rolled by the same rule as the journal: past its cap once the log store has every line.
    let log_file = wheeld::logship::RollingFile::open(
        log_path.clone(),
        wheeld::logship::position_path(&support, &log_path),
    )?;
    let (file_writer, _guard) = tracing_appender::non_blocking(log_file);
    let filter = EnvFilter::try_from_env("WHEEL_LOG").unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::registry()
        .with(filter)
        .with(fmt::layer().with_writer(file_writer).with_ansi(false))
        // Under launchd and systemd stderr is a file or the journal that already holds every line
        // `wheeld.log` does, so only a terminal gets the copy.
        .with(std::io::IsTerminal::is_terminal(&std::io::stderr()).then(|| fmt::layer().with_writer(std::io::stderr)))
        .init();
    match raise_open_file_limit() {
        Ok((from, to)) => tracing::info!(from, to, "open-file limit"),
        Err(e) => tracing::warn!(error = %e, "open-file limit left as it was"),
    }
    // Logged here, while `_guard` still flushes to wheeld.log: a service's stderr holds no log lines.
    let started = start(args, instance, support, log_path, handoff).await;
    match started {
        Err(e) => {
            tracing::error!(error = format!("{e:#}"), "wheeld stopped on an error");
            Err(e)
        }
        Ok(None) => Ok(()),
        Ok(Some(exec)) => {
            // Every line so far reaches wheeld.log before the process is replaced.
            drop(_guard);
            let e = exec.run();
            // stderr only: the log's writer is gone. launchd restarts wheeld, which reopens
            // every shell as after a crash.
            anyhow::bail!("re-exec failed: {e}")
        }
    }
}

/// Everything after the log is open: the listener, the layout, and serving until a signal.
async fn start(
    args: Args,
    instance: wheeld::Instance,
    support: PathBuf,
    log_path: PathBuf,
    handoff: Option<PathBuf>,
) -> anyhow::Result<Option<wheeld::handoff::Exec>> {
    let token_path = args.token_file.unwrap_or_else(|| support.join("token"));
    let token = load_token(&token_path)?;
    // Caught rather than fatal, so main returns and `_guard` flushes the log's last lines.
    let mut sigterm = signal(SignalKind::terminate())?;
    let mut sigint = signal(SignalKind::interrupt())?;
    let mut sigusr1 = signal(SignalKind::user_defined1())?;
    // tokio installs this one at the first child process; registered now so the sweep below sees it.
    let _sigchld = signal(SignalKind::child())?;
    wheeld::signals::on_alternate_stack();
    let listener = tokio::net::TcpListener::bind(&loopback(&args.listen).await?[..]).await?;
    let listener_addr = listener.local_addr()?;
    tracing::info!(listen = %args.listen, instance = %args.instance, log = %log_path.display(), token_file = %token_path.display(), "wheeld listening");
    tracing::info!(support = %support.display(), "instance directory");
    let warden = std::env::current_exe()?;
    tracing::info!(warden = %warden.display(), "refresh warden program");
    let machine_file = args
        .machine_file
        .unwrap_or_else(|| home().join(".wheel/wheel.toml"));
    tracing::info!(machine_file = %machine_file.display(), "machine wheel.toml");
    let state = wheeld::AppState::with_machine_file(
        log_path.display().to_string(),
        token,
        support.clone(),
        machine_file,
        warden,
    );
    tracing::info!(instance = %instance.name, throwaway = instance.throwaway, "instance; a throwaway reads neither logs.push_url nor remote.listen");
    state.set_instance(instance);
    anyhow::ensure!(
        !state.server_id().is_empty(),
        "cannot write {}: this server needs an id clients can know it by",
        support.join("server-id").display()
    );
    let state_file = args
        .state_file
        .unwrap_or_else(|| support.join("spaces.json"));
    // Before the layout, because restoring starts the terminals and agents that run with it.
    let own = std::env::var("PATH").unwrap_or_default();
    if args.path_from_login_shell {
        let shell = wheeld::login_path::shell();
        let (login_path, again) = tokio::task::spawn_blocking({
            let (shell, own) = (shell.clone(), own.clone());
            move || wheeld::login_path::ask(&shell, &own, 1)
        })
        .await?;
        state.set_login_path(login_path);
        if again {
            state.ask_login_path_again(shell, own);
        }
    } else {
        state.set_login_path(wheel_proto::LoginPath {
            path: own,
            how: "the PATH wheeld was started with; it was not asked to take the login shell's"
                .into(),
            problem: None,
        });
    }
    if let Some(path) = args.usage_fixture {
        let source = |agent| {
            std::sync::Arc::new(wheeld::usage::FileUsage {
                path: path.clone(),
                agent,
            })
        };
        state.set_usage_sources(source("claude"), source("codex"));
    }
    // Read once at start, so a status asked before any client polls usage still names each login's account.
    let reader = state.clone();
    tokio::spawn(async move { reader.usage_read(false).await });
    // The `wheel.usage` feed carries the minute, so a reading's age and a reset's countdown tick.
    let ticker = state.clone();
    tokio::spawn(async move {
        let mut every = tokio::time::interval(std::time::Duration::from_secs(20));
        loop {
            every.tick().await;
            ticker.publish_usage_feed();
        }
    });
    // Before the layout, because restoring opens the terminals and agents that carry it.
    state.set_control(
        format!("ws://{}/ws", listener_addr),
        std::path::absolute(&token_path)?,
        args.cli,
    );
    state.log_agents();
    state.start_title_buttons();
    state.start_strips();
    state.start_footer_logins();
    if let Some(listen) = state.remote_listen() {
        // Not fatal: a port already taken must not take the local listener down with it.
        if let Err(e) = wheeld::remote::start(&state, &listen, &support).await {
            tracing::error!(%listen, error = %e, "the remote listener did not start; remote access is off");
            wheeld::remote::failed(&state, &listen, format!("{e:#}"));
        }
    }
    wheeld::tailnet::start(&state, &support);
    match &handoff {
        Some(path) => state.set_handoff(path),
        None => wheeld::handoff::remove_stale(&wheeld::handoff::path(&support)),
    }
    state.restore_spaces(state_file).await?;
    // The state this keeps is for the flush below: a browser pane's page is saved a moment after
    // it changes, so a daemon that stops in that moment has to write it before it goes — whichever
    // way it stops, a signal or serving ending on its own.
    enum Stopped {
        /// Serving ended on its own, with what it returned.
        Served(anyhow::Result<()>),
        /// A signal arrived, named for the log.
        Signal(&'static str),
        /// SIGUSR1: a restart that keeps the terminals (`handoff`).
        Reexec,
    }
    let stopping = state.clone();
    let stopped = tokio::select! {
        served = wheeld::serve(listener, state) => Stopped::Served(served),
        _ = sigterm.recv() => Stopped::Signal("SIGTERM"),
        _ = sigint.recv() => Stopped::Signal("SIGINT"),
        _ = sigusr1.recv() => Stopped::Reexec,
    };
    if matches!(stopped, Stopped::Reexec) {
        tracing::info!("re-exec requested (SIGUSR1); terminals keep running");
    }
    // Saved first, so a slow client never delays it. `stopping` goes out before any stream or
    // backend ends, so a client takes what ends next as the restart and not as a failure.
    stopping.save_layout_now();
    stopping.announce_stopping().await;
    stopping.stop_streams();
    stopping.stop_backends().await;
    stopping.save_layout_now();
    match stopped {
        Stopped::Served(served) => served.map(|()| None),
        Stopped::Signal(signal) => {
            tracing::info!(signal = %signal, "wheeld stopping");
            Ok(None)
        }
        Stopped::Reexec => {
            let exec = tokio::task::spawn_blocking(move || wheeld::handoff::prepare(&stopping, &support)).await??;
            Ok(Some(exec))
        }
    }
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn the_local_listener_takes_only_a_loopback_address() {
        for listen in ["127.0.0.1:7420", "[::1]:7420"] {
            assert!(super::loopback(listen).await.is_ok(), "{listen}");
        }
        for listen in ["0.0.0.0:7420", "[::]:7420", "192.168.1.5:7420"] {
            let refused = super::loopback(listen).await.unwrap_err().to_string();
            assert!(refused.contains("remote.listen"), "{listen}: {refused}");
        }
    }

    #[test]
    fn an_empty_token_file_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let path = std::env::temp_dir().join(format!("wheeld-empty-token-{}", std::process::id()));
        std::fs::write(&path, " \n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let refused = super::load_token(&path).unwrap_err().to_string();
        std::fs::remove_file(&path).unwrap();
        assert!(refused.contains("is empty"), "{refused}");
    }

    #[test]
    fn the_open_file_limit_rises_from_launchds_256() {
        let mut lim = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        assert_eq!(unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut lim) }, 0);
        lim.rlim_cur = 256;
        assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &lim) }, 0);
        let (from, to) = super::raise_open_file_limit().unwrap();
        assert_eq!(from, 256);
        assert!(to > 256, "raised to {to}");
        assert_eq!(unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut lim) }, 0);
        assert_eq!(lim.rlim_cur, to);
    }
}

#[cfg(test)]
mod tailnet_up_tests {
    use super::{tailnet_step, UpStep};
    use wheel_proto::{TailnetInfo, TailnetState};

    fn at(state: TailnetState, login: Option<&str>) -> TailnetInfo {
        TailnetInfo { state, login_url: login.map(str::to_string), ..Default::default() }
    }

    #[test]
    fn a_terminal_shows_each_login_link_once_and_waits() {
        let login = at(TailnetState::NeedsLogin, Some("https://login.tailscale.com/a/1"));
        assert_eq!(tailnet_step(None, &at(TailnetState::Starting, None), true), UpStep::Wait);
        let certifying = TailnetInfo { url: Some("https://node.example".into()), ..at(TailnetState::Starting, None) };
        assert!(matches!(tailnet_step(None, &certifying, true), UpStep::Say(said) if said.contains("https://node.example")));
        assert_eq!(tailnet_step(None, &login, true), UpStep::Login("https://login.tailscale.com/a/1".into()));
        assert_eq!(tailnet_step(Some(&login), &login, true), UpStep::Wait);
        let fresh = at(TailnetState::NeedsLogin, Some("https://login.tailscale.com/a/2"));
        assert_eq!(tailnet_step(Some(&login), &fresh, true), UpStep::Login("https://login.tailscale.com/a/2".into()));
        assert_eq!(tailnet_step(Some(&fresh), &at(TailnetState::Running, None), true), UpStep::Done(None));
        let failed = TailnetInfo { state: TailnetState::Failed, problem: Some("no HTTPS".into()), ..Default::default() };
        assert_eq!(tailnet_step(None, &failed, true), UpStep::Say("no HTTPS; wheeld tries again shortly…".into()));
        assert_eq!(tailnet_step(Some(&failed), &failed, true), UpStep::Wait);
    }

    #[test]
    fn without_a_terminal_a_state_needing_a_person_ends_it() {
        let login = at(TailnetState::NeedsLogin, Some("https://login.tailscale.com/a/1"));
        assert_eq!(tailnet_step(None, &login, false), UpStep::Done(None));
        assert_eq!(tailnet_step(None, &at(TailnetState::Starting, None), false), UpStep::Wait);
        let failed = TailnetInfo { state: TailnetState::Failed, problem: Some("no HTTPS".into()), ..Default::default() };
        assert_eq!(tailnet_step(None, &failed, false), UpStep::Done(Some("no HTTPS".into())));
    }
}
