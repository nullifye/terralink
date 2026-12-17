//! Length-prefixed frames over any two-way byte stream: Wi-Fi, or a Bluetooth channel.

use crate::{
    error::{Error, Result},
    network::Network,
};
use bytes::Bytes;
use std::{
    io::{self, Read, Write},
    net::{Shutdown, TcpStream},
    sync::Arc,
    time::{Duration, Instant},
};

/// Before encryption starts: anyone can connect, so keep it small.
pub(crate) const MAX_PLAIN_FRAME: usize = 64 * 1024;
/// Afterwards. Android sends file chunks of up to 1 MB.
pub(crate) const MAX_FRAME: usize = 5 * 1024 * 1024;

/// One write may take this long before the other side counts as gone.
const WRITE_TIMEOUT: Duration = Duration::from_secs(20);

pub trait LinkRead: Read + Send {
    fn set_timeout(&mut self, t: Duration) -> io::Result<()>;
}

pub type Closer = Arc<dyn Fn() + Send + Sync>;

pub struct Link {
    pub read: Box<dyn LinkRead>,
    pub write: Box<dyn Write + Send>,
    /// Ends both directions at once, from any thread.
    pub close: Closer,
    /// Set on a slow connection: how to move to a fast one.
    pub(crate) bluetooth: Option<Arc<dyn Network>>,
    /// Through GATT, which needs no words before the connection.
    pub(crate) gatt: bool,
}

impl LinkRead for TcpStream {
    fn set_timeout(&mut self, t: Duration) -> io::Result<()> {
        self.set_read_timeout(Some(t.max(Duration::from_millis(1))))
    }
}

#[cfg(unix)]
impl LinkRead for std::os::unix::net::UnixStream {
    fn set_timeout(&mut self, t: Duration) -> io::Result<()> {
        self.set_read_timeout(Some(t.max(Duration::from_millis(1))))
    }
}

impl Link {
    pub fn tcp(stream: TcpStream) -> io::Result<Self> {
        stream.set_nonblocking(false)?;
        stream.set_nodelay(true)?;
        stream.set_write_timeout(Some(WRITE_TIMEOUT))?;
        let closer = stream.try_clone()?;
        Ok(Self {
            read: Box::new(stream.try_clone()?),
            write: Box::new(stream),
            close: Arc::new(move || {
                let _ = closer.shutdown(Shutdown::Both);
            }),
            bluetooth: None,
            gatt: false,
        })
    }

    /// The bytes of a Bluetooth channel, which the app passes through a pair of local sockets.
    #[cfg(unix)]
    pub fn channel(stream: std::os::unix::net::UnixStream) -> io::Result<Self> {
        stream.set_nonblocking(false)?;
        stream.set_write_timeout(Some(WRITE_TIMEOUT))?;
        let closer = stream.try_clone()?;
        Ok(Self {
            read: Box::new(stream.try_clone()?),
            write: Box::new(stream),
            close: Arc::new(move || {
                let _ = closer.shutdown(Shutdown::Both);
            }),
            bluetooth: None,
            gatt: false,
        })
    }
}

/// Reads one frame; the whole of it must arrive before `deadline`.
pub(crate) fn read_frame(r: &mut dyn LinkRead, max: usize, deadline: Instant) -> Result<Bytes> {
    let mut len = [0u8; 4];
    read_full(r, &mut len, deadline)?;
    let len = usize::try_from(u32::from_be_bytes(len)).unwrap_or(usize::MAX);
    if len > max {
        return Err(Error::Protocol("frame too long"));
    }
    let mut buf = vec![0u8; len];
    read_full(r, &mut buf, deadline)?;
    Ok(buf.into())
}

pub(crate) fn read_full(r: &mut dyn LinkRead, mut buf: &mut [u8], deadline: Instant) -> Result<()> {
    while !buf.is_empty() {
        let left = deadline.checked_duration_since(Instant::now()).ok_or(Error::Lost)?;
        r.set_timeout(left)?;
        match r.read(buf) {
            Ok(0) => return Err(Error::Lost),
            Ok(n) => buf = buf.get_mut(n..).ok_or(Error::Internal)?,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return Err(Error::Lost),
        }
    }
    Ok(())
}

pub(crate) fn write_frame(w: &mut dyn Write, body: &[u8]) -> Result<()> {
    let len = u32::try_from(body.len()).map_err(|_| Error::Internal)?;
    // One write, so a small frame is one packet.
    let mut out = Vec::with_capacity(4 + body.len());
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(body);
    w.write_all(&out)?;
    w.flush()?;
    Ok(())
}
