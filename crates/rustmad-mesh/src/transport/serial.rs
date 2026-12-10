//! USB serial link to the node (`/dev/cuaU0` on FreeBSD, `/dev/ttyACM0` on Linux):
//! the Meshtastic stream API in frames (see `frame`). No network, so no one else on the
//! LAN can drive the node. The device is opened on every `connect`: a node that was
//! unplugged comes back on the next reconnect.

use super::frame::{encode, Decoder, START2};
use super::node::{self, io, FrameLink, Ids};
use super::{Inbound, NodeInfo, Transport, TransportError};
use crate::proto::{FromRadio, ToRadio};
use crate::settings::NodeId;
use prost::Message;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::Mutex;

/// How long `recv` waits for bytes before it says "nothing waiting".
const READ_WAIT: Duration = Duration::from_millis(100);
/// Most reads in one `recv` without a whole frame (a node that only prints its log).
const READS_PER_RECV: usize = 64;

/// A byte stream to the node.
pub trait SerialIo: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> SerialIo for T {}

type Opener = Box<dyn Fn() -> std::io::Result<Box<dyn SerialIo>> + Send + Sync>;

struct Conn {
    io: Box<dyn SerialIo>,
    dec: Decoder,
}

pub struct SerialTransport {
    open: Opener,
    conn: Mutex<Option<Conn>>,
    ids: Ids,
}

impl SerialTransport {
    /// The serial device at `path`, 115200 baud, raw mode.
    pub fn new(path: &Path) -> Self {
        let path: PathBuf = path.to_path_buf();
        Self::with_opener(move || tty::open(&path))
    }

    /// Any byte stream (tests use an in-memory pipe).
    pub fn with_opener(
        f: impl Fn() -> std::io::Result<Box<dyn SerialIo>> + Send + Sync + 'static,
    ) -> Self {
        Self {
            open: Box::new(f),
            conn: Mutex::new(None),
            ids: Ids::new(),
        }
    }
}

#[async_trait::async_trait]
impl FrameLink for SerialTransport {
    async fn put(&self, msg: &ToRadio) -> Result<(), TransportError> {
        let mut g = self.conn.lock().await;
        let Some(c) = g.as_mut() else {
            return Err(io("serial: not connected"));
        };
        let r = async {
            c.io.write_all(&encode(&msg.encode_to_vec())).await?;
            c.io.flush().await
        }
        .await;
        if let Err(e) = r {
            *g = None;
            return Err(io(format!("serial: {e}")));
        }
        Ok(())
    }

    async fn get(&self) -> Result<Option<FromRadio>, TransportError> {
        let mut g = self.conn.lock().await;
        let Some(c) = g.as_mut() else {
            return Err(io("serial: not connected"));
        };
        let mut buf = [0u8; 512];
        for _ in 0..READS_PER_RECV {
            while let Some(f) = c.dec.next_frame() {
                // A cut frame decodes to garbage: skip it, the stream goes on.
                if let Ok(m) = FromRadio::decode(f.as_slice()) {
                    return Ok(Some(m));
                }
            }
            match tokio::time::timeout(READ_WAIT, c.io.read(&mut buf)).await {
                Err(_) => return Ok(None),
                Ok(Ok(0)) => {
                    *g = None;
                    return Err(io("serial: the device closed"));
                }
                Ok(Ok(n)) => c.dec.push(&buf[..n]),
                Ok(Err(e)) => {
                    *g = None;
                    return Err(io(format!("serial: {e}")));
                }
            }
        }
        Ok(None)
    }
}

#[async_trait::async_trait]
impl Transport for SerialTransport {
    async fn connect(&self) -> Result<NodeInfo, TransportError> {
        let mut io_ = (self.open)().map_err(|e| io(format!("serial: open: {e}")))?;
        // Wake bytes: they put a sleeping node's serial API in frame mode.
        io_.write_all(&[START2; 32])
            .await
            .map_err(|e| io(format!("serial: {e}")))?;
        *self.conn.lock().await = Some(Conn {
            io: io_,
            dec: Decoder::default(),
        });
        node::connect(self, self.ids.next()).await
    }

    async fn recv(&self) -> Result<Option<Inbound>, TransportError> {
        Ok(self.get().await?.map(node::inbound))
    }

    async fn send_text(&self, to: NodeId, text: &str) -> Result<u32, TransportError> {
        node::send_text(self, self.ids.next(), to, text).await
    }
}

#[cfg(unix)]
mod tty {
    use super::SerialIo;
    use std::io::{Read, Write};
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    use std::path::Path;
    use std::pin::Pin;
    use std::task::{ready, Context, Poll};
    use tokio::io::unix::AsyncFd;
    use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

    pub struct Tty(AsyncFd<std::fs::File>);

    /// Opens the device non-blocking, raw, 115200 baud.
    pub fn open(path: &Path) -> std::io::Result<Box<dyn SerialIo>> {
        let f = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
            .open(path)?;
        let fd = f.as_raw_fd();
        // SAFETY: `fd` is an open descriptor owned by `f`; `t` is a plain C struct that
        // tcgetattr fills before it is read.
        unsafe {
            let mut t: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(fd, &mut t) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            libc::cfmakeraw(&mut t);
            t.c_cflag |= libc::CLOCAL | libc::CREAD;
            if libc::cfsetspeed(&mut t, libc::B115200) != 0
                || libc::tcsetattr(fd, libc::TCSANOW, &t) != 0
            {
                return Err(std::io::Error::last_os_error());
            }
        }
        // SAFETY: `f` is an open std::fs::File owned by the AsyncFd for its whole life;
        // a File always reports the same descriptor and closes it only on drop.
        let fd = unsafe { AsyncFd::register(f) }.map_err(std::io::Error::from)?;
        Ok(Box::new(Tty(fd)))
    }

    impl AsyncRead for Tty {
        fn poll_read(
            self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &mut ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            loop {
                let mut g = ready!(self.0.poll_read_ready(cx))?;
                let dst = buf.initialize_unfilled();
                match g.try_io(|f| f.get_ref().read(dst)) {
                    Ok(Ok(n)) => {
                        buf.advance(n);
                        return Poll::Ready(Ok(()));
                    }
                    Ok(Err(e)) => return Poll::Ready(Err(e)),
                    Err(_would_block) => continue,
                }
            }
        }
    }

    impl AsyncWrite for Tty {
        fn poll_write(
            self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            src: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            loop {
                let mut g = ready!(self.0.poll_write_ready(cx))?;
                match g.try_io(|f| f.get_ref().write(src)) {
                    Ok(r) => return Poll::Ready(r),
                    Err(_would_block) => continue,
                }
            }
        }

        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }

        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }
}

#[cfg(not(unix))]
mod tty {
    use super::SerialIo;
    use std::path::Path;

    pub fn open(_: &Path) -> std::io::Result<Box<dyn SerialIo>> {
        Err(std::io::Error::other("serial transport: unix only"))
    }
}
