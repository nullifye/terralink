//! Length-prefixed MessagePack framing over pooled, persistent TCP links.

use crate::mesh::Wire;
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    runtime::Handle,
    sync::mpsc::{self, error::TrySendError},
    time::timeout,
};

pub const MAX_FRAME_BYTES: usize = 64 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const LINK_IDLE: Duration = Duration::from_secs(60);
const LINK_QUEUE: usize = 256;

pub type Frame = Arc<Vec<u8>>;

pub fn encode_wire(w: &Wire) -> Option<Frame> {
    let body = rmp_serde::to_vec(w).ok()?;
    if body.len() > MAX_FRAME_BYTES {
        return None;
    }
    let mut v = Vec::with_capacity(4 + body.len());
    v.extend_from_slice(&(body.len() as u32).to_be_bytes());
    v.extend_from_slice(&body);
    Some(Arc::new(v))
}

pub async fn read_wire<R: AsyncRead + Unpin>(r: &mut R) -> Option<Wire> {
    let mut len_buf = [0u8; 4];
    r.read_exact(&mut len_buf).await.ok()?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_FRAME_BYTES {
        return None;
    }
    let mut payload = vec![0u8; len];
    r.read_exact(&mut payload).await.ok()?;
    rmp_serde::from_slice(&payload).ok()
}

/// One outbound writer task per remote listen address. Sending never blocks the
/// caller: frames are queued and written by the link task; if the queue is full the
/// frame is dropped (reliable traffic is retried end-to-end by the outbox).
pub struct LinkManager {
    rt: Handle,
    /// Hello frame sent first on every new link; swapped when the display name changes.
    hello: arc_swap::ArcSwap<Vec<u8>>,
    links: Mutex<HashMap<SocketAddr, mpsc::Sender<Frame>>>,
}

impl LinkManager {
    pub fn new(rt: Handle, hello: Frame) -> Self {
        Self {
            rt,
            hello: arc_swap::ArcSwap::new(hello),
            links: Mutex::new(HashMap::new()),
        }
    }

    pub fn send(&self, addr: SocketAddr, frame: Frame) {
        let Ok(mut links) = self.links.lock() else { return };
        let mut frame = frame;
        if let Some(tx) = links.get(&addr) {
            match tx.try_send(frame) {
                Ok(()) | Err(TrySendError::Full(_)) => return,
                Err(TrySendError::Closed(f)) => {
                    links.remove(&addr);
                    frame = f;
                }
            }
        }
        let (tx, rx) = mpsc::channel(LINK_QUEUE);
        let _ = tx.try_send(frame);
        links.insert(addr, tx);
        self.rt.spawn(run_link(addr, rx, self.hello.load_full()));
    }

    pub fn send_hello(&self, addr: SocketAddr) {
        self.send(addr, self.hello.load_full());
    }

    pub fn set_hello(&self, hello: Frame) {
        self.hello.store(hello);
    }

    pub fn gc(&self) {
        if let Ok(mut links) = self.links.lock() {
            links.retain(|_, tx| !tx.is_closed());
        }
    }

    pub fn close_all(&self) {
        if let Ok(mut links) = self.links.lock() {
            links.clear();
        }
    }
}

async fn run_link(addr: SocketAddr, mut rx: mpsc::Receiver<Frame>, hello: Frame) {
    let Ok(Ok(mut stream)) = timeout(CONNECT_TIMEOUT, TcpStream::connect(addr)).await else {
        return;
    };
    let _ = stream.set_nodelay(true);
    if stream.write_all(&hello).await.is_err() {
        return;
    }
    while let Ok(Some(frame)) = timeout(LINK_IDLE, rx.recv()).await {
        if stream.write_all(&frame).await.is_err() {
            return;
        }
    }
}
