//! The ssh:// route (ADR-0062): the far end's `wheel remote local` reports its wheeld's local
//! listener, and the system ssh forwards a loopback port here to it, so the person's keys, agent,
//! `ssh_config` and `known_hosts` decide trust. A connection's thread opens the tunnel just before
//! it dials and drops it when the connection ends.
use crate::daemon::Endpoint;
use anyhow::{Context as _, Result, bail};
use std::io::Read as _;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use wheel_proto::hosts::{FORWARD_WAIT, SshReport, SshTarget, last_line};

/// The forwarding ssh. Its remote command reads the stdin this app holds, so it also ends when
/// the app does, however the app ends.
pub struct Tunnel(Child);

impl Drop for Tunnel {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Ask the far end of the ssh:// address `url` for its wheeld's local listener. Blocks on the
/// network: run it off the main thread.
pub fn report(url: &str) -> Result<(SshTarget, SshReport)> {
    let target = SshTarget::parse(url).with_context(|| format!("{url} is not an ssh://[user@]host[:port] address"))?;
    let out = Command::new("ssh")
        .args(target.options())
        .arg(&target.destination)
        .arg(wheel_proto::hosts::remote_local_command())
        .stdin(Stdio::null())
        .output()
        .context("running ssh")?;
    let report = wheel_proto::hosts::read_report(&target.destination, out.status.code(), &out.stdout, &out.stderr).map_err(anyhow::Error::msg)?;
    Ok((target, report))
}

/// Open the tunnel to the wheeld at `endpoint`'s ssh:// address, and the endpoint that dials it
/// through the tunnel. Blocks on the network: the connection's own thread calls it.
pub fn open(endpoint: &Endpoint) -> Result<(Tunnel, Endpoint)> {
    let url = endpoint.url();
    let id = endpoint.server();
    let (target, report) = report(url)?;
    if report.server != id {
        bail!("{url} now leads to another wheeld: this host is {id}, that one is {}", if report.server.is_empty() { "a wheeld that reports no id" } else { &report.server });
    }
    // ssh takes the port a moment after this listener lets it go; one taken in between fails the
    // forward (ExitOnForwardFailure), and the connection's next round picks another.
    let port = std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).context("finding a free local port")?.port();
    let mut child = Command::new("ssh")
        .args(target.options())
        .args(["-o", "ExitOnForwardFailure=yes", "-L"])
        .arg(format!("127.0.0.1:{port}:127.0.0.1:{}", report.port))
        .arg(&target.destination)
        .arg("cat > /dev/null")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .context("running ssh")?;
    let started = Instant::now();
    loop {
        if std::net::TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(200)).is_ok() {
            break;
        }
        if let Some(status) = child.try_wait()? {
            let mut text = Vec::new();
            if let Some(mut err) = child.stderr.take() {
                let _ = err.read_to_end(&mut text);
            }
            bail!("ssh {} forwarding to wheeld ended ({status}): {}", target.destination, last_line(&text));
        }
        if started.elapsed() > FORWARD_WAIT {
            let _ = child.kill();
            let _ = child.wait();
            bail!("ssh {} did not forward to wheeld within {}s", target.destination, FORWARD_WAIT.as_secs());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let tunnelled = Endpoint::through_tunnel(url, id, port, &report.token);
    Ok((Tunnel(child), tunnelled))
}
