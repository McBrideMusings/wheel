//! The ssh:// route (ADR-0062): `wheel remote local` on the far end reports wheeld's local
//! listener, and this end reaches it through the system ssh, so the person's keys, agent,
//! `ssh_config` and `known_hosts` decide trust. The forward lands on a Unix socket in a private
//! folder, so no local port is picked and raced for.

use std::path::PathBuf;
use std::time::Duration;

use tempfile::TempDir;
use wheel_proto::hosts::{last_line, SshReport, SshTarget, FORWARD_WAIT};
use wheel_proto::{ClientMsg, ServerMsg};

use crate::{handshake, read_token, Conn, Fail, Trust, LINK_WAIT};

/// ssh with the options every call for `target` takes.
fn ssh(target: &SshTarget) -> tokio::process::Command {
    let mut command = tokio::process::Command::new("ssh");
    command.args(target.options());
    command.stdin(std::process::Stdio::null());
    command
}

/// The ssh forwarding under a connection, and the folder holding its socket; both end with it.
pub struct Tunnel {
    _child: tokio::process::Child,
    _dir: TempDir,
}

/// A folder only this user can enter, for the forward's socket; removed when dropped, on every
/// path out of `open`. Its name is random: a killed wheel leaves its folder, and pids come back.
/// Short, since a Unix socket path holds at most 104 bytes on macOS.
fn socket_dir() -> Result<TempDir, Fail> {
    use std::os::unix::fs::PermissionsExt as _;
    tempfile::Builder::new()
        .prefix("wheel-ssh-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .map_err(|e| Fail::Connect(format!("create a folder for ssh's socket: {e}")))
}

/// Ask the far end of `url` for its wheeld's local listener.
pub async fn report(url: &str) -> Result<(SshTarget, SshReport), Fail> {
    let target = SshTarget::parse(url).ok_or_else(|| Fail::Other(format!("{url} is not an ssh://[user@]host[:port] address")))?;
    let out = ssh(&target)
        .arg(&target.destination)
        .arg(wheel_proto::hosts::remote_local_command())
        .output()
        .await
        .map_err(|e| Fail::Connect(format!("run ssh: {e}")))?;
    let report = wheel_proto::hosts::read_report(&target.destination, out.status.code(), &out.stdout, &out.stderr).map_err(Fail::Connect)?;
    Ok((target, report))
}

/// A connection to the wheeld at the far end of `url`, through ssh's forwarding, and its report.
pub async fn open(url: &str) -> Result<(Conn, SshReport), Fail> {
    let (target, report) = report(url).await?;
    let dir = socket_dir()?;
    let socket = dir.path().join("wheeld.sock");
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
                return Err(Fail::Connect(format!("ssh {} forwarding to wheeld ended ({status}): {}", target.destination, last_line(text.as_bytes()))));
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
    let address = format!("ws://127.0.0.1:{}/ws?token={}", report.port, report.token);
    let request = address.as_str().into_client_request().map_err(|e| Fail::Connect(format!("{shown}: {e}")))?;
    // A wheeld too busy to answer the upgrade fails the command as `dial` does, never holds it.
    let ws = tokio::time::timeout(LINK_WAIT, handshake(&shown, request, Box::new(stream)))
        .await
        .map_err(|_| Fail::Timeout(format!("wheeld at {shown} took no connection within {}s", LINK_WAIT.as_secs())))??;
    let mut conn = Conn::over(ws, (address, Trust::Socket(socket)));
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A killed wheel leaves its folder, and the system hands its pid to a later one.
    #[test]
    fn a_folder_an_earlier_run_left_does_not_stop_a_new_one() {
        use std::os::unix::fs::PermissionsExt as _;
        let stale = std::env::temp_dir().join(format!("wheel-ssh-{}-0", std::process::id()));
        std::fs::create_dir_all(&stale).unwrap();
        let made = socket_dir();
        std::fs::remove_dir_all(&stale).unwrap();
        let dir = made.map_err(|e| e.to_string()).unwrap();
        assert_eq!(std::fs::metadata(dir.path()).unwrap().permissions().mode() & 0o777, 0o700);
        std::os::unix::net::UnixListener::bind(dir.path().join("wheeld.sock")).unwrap();
    }
}
