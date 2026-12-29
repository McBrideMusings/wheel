//! The connections other machines hold, by the device that authenticated on each. Revoking a
//! device cuts every one of them, whatever it carries: a socket, a relay, an event stream, a
//! proxied page or a request still arriving.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio_util::sync::{CancellationToken, WaitForCancellationFutureOwned};

use crate::remote::{Seated, Slot};
use crate::server::Listener;

/// Each open connection: what cuts it, the devices that authenticated on it and its place under the
/// listener's limits.
type Open = HashMap<Listener, (CancellationToken, Vec<String>, Option<Slot>)>;

#[derive(Clone, Default)]
pub(crate) struct Links {
    open: Arc<Mutex<Open>>,
}

impl Links {
    /// `io`, the bytes of the connection `link` names, which end when a device that
    /// authenticated on it is revoked.
    pub(crate) fn hold<Io: Seated>(&self, link: Listener, io: Io) -> Cut<Io> {
        let cut = CancellationToken::new();
        self.open.lock().unwrap().insert(link, (cut.clone(), Vec::new(), io.slot()));
        Cut { io, wait: Box::pin(cut.clone().cancelled_owned()), cut, link, links: self.clone() }
    }

    /// Record that `device` named itself on `link`, so revoking it cuts the connection. The local
    /// listener's connections are not held, so this does nothing for them.
    pub(crate) fn watch(&self, link: Listener, device: &str) {
        if let Some((_, devices, _)) = self.open.lock().unwrap().get_mut(&link) {
            if !devices.iter().any(|d| d == device) {
                devices.push(device.to_string());
            }
        }
    }

    /// [`Links::watch`], for a `device` known to be paired: the connection also stops counting
    /// against the connection limits.
    pub(crate) fn bind(&self, link: Listener, device: &str) {
        self.watch(link, device);
        if let Some((_, _, Some(slot))) = self.open.lock().unwrap().get(&link) {
            slot.prove();
        }
    }

    /// Every device with a connection open.
    pub(crate) fn devices(&self) -> Vec<String> {
        self.open.lock().unwrap().values().flat_map(|(_, devices, _)| devices.clone()).collect()
    }

    /// Cut every connection `device` authenticated on; how many there were.
    pub(crate) fn cut(&self, device: &str) -> usize {
        let open = self.open.lock().unwrap();
        let held = open.values().filter(|(_, devices, _)| devices.iter().any(|d| d == device));
        held.map(|(cut, _, _)| cut.cancel()).count()
    }
}

/// A connection's bytes until its device is revoked: from then every read and write fails.
pub(crate) struct Cut<Io> {
    io: Io,
    cut: CancellationToken,
    wait: Pin<Box<WaitForCancellationFutureOwned>>,
    link: Listener,
    links: Links,
}

impl<Io> Cut<Io> {
    /// Whether the device was revoked; a read waiting on the peer is woken when it is.
    fn gone(&mut self, cx: &mut Context<'_>) -> bool {
        self.cut.is_cancelled() || self.wait.as_mut().poll(cx).is_ready()
    }
}

impl<Io> Drop for Cut<Io> {
    fn drop(&mut self) {
        self.links.open.lock().unwrap().remove(&self.link);
    }
}

fn revoked() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::ConnectionAborted, "the device on this connection was revoked")
}

impl<Io: AsyncRead + Unpin> AsyncRead for Cut<Io> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        if self.gone(cx) {
            return Poll::Ready(Err(revoked()));
        }
        Pin::new(&mut self.io).poll_read(cx, buf)
    }
}

impl<Io: AsyncWrite + Unpin> AsyncWrite for Cut<Io> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        if self.cut.is_cancelled() {
            return Poll::Ready(Err(revoked()));
        }
        Pin::new(&mut self.io).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    impl Seated for tokio::io::DuplexStream {
        fn slot(&self) -> Option<Slot> {
            None
        }
    }

    #[tokio::test]
    async fn revoking_a_device_ends_its_connections_and_no_other() {
        let links = Links::default();
        let (mut far, near) = tokio::io::duplex(64);
        let (mut other_far, other_near) = tokio::io::duplex(64);
        let mut phone = links.hold(Listener::Remote(1), near);
        let mut tablet = links.hold(Listener::Remote(2), other_near);
        links.bind(Listener::Remote(1), "d1");
        links.bind(Listener::Remote(2), "d2");
        links.bind(Listener::Local, "d1");

        let waiting = tokio::spawn(async move {
            let mut byte = [0u8; 1];
            let ended = phone.read(&mut byte).await.unwrap_err().kind();
            (ended, phone.write_all(b"x").await.is_err())
        });
        tokio::task::yield_now().await;
        assert_eq!(links.cut("d1"), 1);
        assert_eq!(waiting.await.unwrap(), (std::io::ErrorKind::ConnectionAborted, true));

        other_far.write_all(b"y").await.unwrap();
        let mut byte = [0u8; 1];
        tablet.read_exact(&mut byte).await.unwrap();
        assert_eq!(&byte, b"y");
        far.write_all(b"z").await.unwrap_err();
        drop(tablet);
        assert_eq!(links.cut("d2"), 0, "a closed connection is forgotten");
    }
}
