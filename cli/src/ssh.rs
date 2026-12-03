//! The ssh:// route (ADR-0062): `wheel remote local` on the far end reports wheeld's local
//! listener, and this end reaches it through the system ssh, so the person's keys, agent,
//! `ssh_config` and `known_hosts` decide trust. The forward lands on a Unix socket in a private
//! folder, so no local port is picked and raced for.

use std::path::PathBuf;
use std::time::Duration;

use wheel_proto::hosts::{SshReport, SshTarget};
use wheel_proto::{ClientMsg, ServerMsg};

use crate::{handshake, read_token, Conn, Fail, LINK_WAIT};

/// The remote `wheel`: on PATH, then `~/.local/bin`. `WHEEL_SSH_REMOTE_WHEEL` replaces it (a
/// check points it at a build and a throwaway wheeld).
fn remote_wheel() -> String {
    std::env::var("WHEEL_SSH_REMOTE_WHEEL").unwrap_or_else(|_| r#"PATH="$PATH:$HOME/.local/bin" wheel"#.into())
}

/// ssh's options for every call: never prompt (this route reads no answer from a person), and
/// give up on a host that does not answer.
fn ssh(target: &SshTarget) -> tokio::process::Command {
    let mut command = tokio::process::Command::new("ssh");
    command.args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=10"]);
    if let Some(port) = target.port {
        command.args(["-p", &port.to_string()]);
    }
    command.stdin(std::process::Stdio::null());
    command
}

/// The ssh forwarding under a connection, and the folder holding its socket; both end with it.
pub struct Tunnel {
    _child: tokio::process::Child,
    _dir: SocketDir,
}

/// A folder only this user can enter, holding the forward's socket; removed when dropped, on
/// every path out of `open`.
struct SocketDir(PathBuf);

impl SocketDir {
    fn new() -> Result<SocketDir, Fail> {
        use std::os::unix::fs::DirBuilderExt as _;
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("wheel-ssh-{}-{n}", std::process::id()));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .map_err(|e| Fail::Connect(format!("create {}: {e}", dir.display())))?;
        Ok(SocketDir(dir))
    }
}

impl Drop for SocketDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// How long the forward has to come up once ssh has answered the report.
const FORWARD_WAIT: Duration = Duration::from_secs(10);

/// Ask the far end of `url` for its wheeld's local listener.
pub async fn report(url: &str) -> Result<(SshTarget, SshReport), Fail> {
    let target = SshTarget::parse(url).ok_or_else(|| Fail::Other(format!("{url} is not an ssh://[user@]host[:port] address")))?;
    let out = ssh(&target)
        .arg(&target.destination)
        .arg(format!("{} remote local", remote_wheel()))
        .output()
        .await
        .map_err(|e| Fail::Connect(format!("run ssh: {e}")))?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    let last = stderr.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    match out.status.code() {
        Some(0) => {}
        Some(127) => {
            return Err(Fail::Connect(format!(
                "{} has no `wheel` on PATH or in ~/.local/bin; install Wheel's command line there",
                target.destination
            )))
        }
        Some(255) => return Err(Fail::Connect(format!("ssh {}: {last}", target.destination))),
        _ => return Err(Fail::Connect(format!("`wheel remote local` on {}: {last}", target.destination))),
    }
    let report = serde_json::from_slice(&out.stdout).map_err(|e| {
        Fail::Connect(format!(
            "`wheel remote local` on {} printed no report ({e}); update Wheel there",
            target.destination
        ))
    })?;
    Ok((target, report))
}

/// A connection to the wheeld at the far end of `url`, through ssh's forwarding, and its report.
pub async fn open(url: &str) -> Result<(Conn, SshReport), Fail> {
    let (target, report) = report(url).await?;
    let dir = SocketDir::new()?;
    let socket = dir.0.join("wheeld.sock");
    let mut child = ssh(&target)
        .args(["-N", "-o", "ExitOnForwardFailure=yes", "-o", "StreamLocalBindUnlink=yes", "-L"])
        .arg(format!("{}:127.0.0.1:{}", socket.display(), report.port))
        .arg(&target.destination)
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| Fail::Connect(format!("run ssh: {e}")))?;
    let stream = async {
        loop {
            if let Ok(stream) = tokio::net::UnixStream::connect(&socket).await {
                return Ok(stream);
            }
            if let Ok(Some(status)) = child.try_wait() {
                let mut text = String::new();
                if let Some(mut err) = child.stderr.take() {
                    let _ = tokio::io::AsyncReadExt::read_to_string(&mut err, &mut text).await;
                }
                let last = text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
                return Err(Fail::Connect(format!("ssh {} forwarding to wheeld ended ({status}): {last}", target.destination)));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let stream = match tokio::time::timeout(FORWARD_WAIT, stream).await {
        Ok(stream) => stream?,
        Err(_) => return Err(Fail::Timeout(format!("ssh {} did not forward to wheeld within {}s", target.destination, FORWARD_WAIT.as_secs()))),
    };
    use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
    let shown = format!("{url} (wheeld on its port {})", report.port);
    let request = format!("ws://127.0.0.1:{}/ws?token={}", report.port, report.token).into_client_request().map_err(|e| Fail::Connect(format!("{shown}: {e}")))?;
    // A wheeld too busy to answer the upgrade fails the command as `dial` does, never holds it.
    let ws = tokio::time::timeout(LINK_WAIT, handshake(&shown, request, Box::new(stream)))
        .await
        .map_err(|_| Fail::Timeout(format!("wheeld at {shown} took no connection within {}s", LINK_WAIT.as_secs())))??;
    let mut conn = Conn::over(ws);
    conn.tunnel = Some(Tunnel { _child: child, _dir: dir });
    Ok((conn, report))
}

/// `wheel remote local`: this machine's wheeld as an ssh client reaches it, started first when
/// none answers on the default listener.
pub async fn remote_local(url: &str, token_file: Option<PathBuf>) -> Result<(), Fail> {
    let port = url
        .split("://")
        .nth(1)
        .and_then(|rest| rest.split('/').next())
        .and_then(|authority| authority.rsplit_once(':'))
        .and_then(|(_, port)| port.parse::<u16>().ok())
        .ok_or_else(|| Fail::Usage(format!("{url} names no port")))?;
    let default = url == format!("ws://{}/ws", wheel_proto::DEFAULT_LISTEN) && token_file.is_none();
    let mut conn = match Conn::open(url, token_file.clone()).await {
        Ok(conn) => conn,
        Err(Fail::Connect(why)) if default => {
            start_wheeld(&why)?;
            let mut waited = Duration::ZERO;
            loop {
                tokio::time::sleep(Duration::from_millis(250)).await;
                waited += Duration::from_millis(250);
                match Conn::open(url, None).await {
                    Ok(conn) => break conn,
                    Err(fail) if waited >= Duration::from_secs(15) => return Err(fail),
                    Err(_) => {}
                }
            }
        }
        Err(fail) => return Err(fail),
    };
    let req = conn.req();
    let host = match conn.call(ClientMsg::Status { req: Some(req) }, req).await? {
        ServerMsg::Status { host, .. } => host,
        _ => return Err(Fail::Other("unexpected reply to status".into())),
    };
    let report = SshReport { port, token: read_token(token_file)?, server: host.id.clone(), name: host.name.clone() };
    println!("{}", serde_json::to_string(&report).map_err(|e| Fail::Other(e.to_string()))?);
    Ok(())
}

/// Start the installed wheeld: its launch agent on macOS, its `systemd --user` unit elsewhere.
fn start_wheeld(why: &str) -> Result<(), Fail> {
    #[cfg(target_os = "macos")]
    let (program, args) = ("launchctl", vec!["kickstart".to_string(), format!("gui/{}/com.piercemakes.wheel.daemon", unsafe { libc::getuid() })]);
    #[cfg(not(target_os = "macos"))]
    let (program, args) = ("systemctl", vec!["--user".to_string(), "start".to_string(), "wheel.service".to_string()]);
    let out = std::process::Command::new(program)
        .args(&args)
        .output()
        .map_err(|e| Fail::Connect(format!("{why}; starting it with {program} failed: {e}")))?;
    match out.status.success() {
        true => Ok(()),
        false => Err(Fail::Connect(format!(
            "{why}; `{program} {}` could not start it: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ))),
    }
}
