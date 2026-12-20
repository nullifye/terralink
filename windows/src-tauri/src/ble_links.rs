//! Bluetooth links that carry the core's frames when no network reaches a phone or Mac. Windows
//! gives apps no L2CAP channels, so a PC offers two GATT characteristics on the service of its
//! beacon (`ble.rs`): the other device connects, writes to one and is answered on the other. The
//! packets are `terralink_core::LinkPackets`. The core frames, identifies, encrypts and routes;
//! this only moves bytes. Separate from Quick Share's Bluetooth (`quick_share_ble.rs`).

use std::collections::VecDeque;

/// Frames queued per link before more are dropped (the outbox retries messages).
const FRAMES: usize = 64;
/// Voice frames queued per link; older ones are dropped, so the delay stays short.
const VOICE: usize = 3;

/// What waits to go out on a link.
#[derive(Default)]
struct Queue {
    voice: VecDeque<Vec<u8>>,
    frames: VecDeque<Vec<u8>>,
    voice_dropped: u32,
}

impl Queue {
    fn push(&mut self, frame: Vec<u8>) -> bool {
        if self.frames.len() >= FRAMES {
            return false;
        }
        self.frames.push_back(frame);
        true
    }

    /// False when it pushed out an older one (the link is too slow).
    fn push_voice(&mut self, frame: Vec<u8>) -> bool {
        let full = self.voice.len() >= VOICE;
        if full {
            self.voice.pop_front();
            self.voice_dropped += 1;
        }
        self.voice.push_back(frame);
        !full
    }

    /// Whole frames to send next: voice first, and as many as fit in `room` bytes, as each packet
    /// is answered before the next one goes.
    fn next(&mut self, room: usize) -> Option<Vec<u8>> {
        let from = if self.voice.is_empty() { &mut self.frames } else { &mut self.voice };
        let mut out = from.pop_front()?;
        while from.front().is_some_and(|f| out.len() + f.len() <= room) {
            out.extend(from.pop_front().unwrap_or_default());
        }
        Some(out)
    }
}

#[cfg(windows)]
pub use imp::{close_all, finish, log, publish, serve, start};

#[cfg(windows)]
mod imp {
    use super::Queue;
    use std::collections::HashMap;
    use std::fs::File;
    use std::io::Write;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, OnceLock, PoisonError};
    use std::thread;
    use std::time::{Duration, Instant};
    use terralink_core::{LinkDelegate, LinkPacket, LinkPackets};
    use windows::core::{Result, GUID};
    use windows::Devices::Bluetooth::GenericAttributeProfile::{
        GattCharacteristicProperties, GattCommunicationStatus, GattLocalCharacteristic, GattLocalCharacteristicParameters,
        GattProtectionLevel, GattServiceProvider, GattServiceProviderAdvertisementStatusChangedEventArgs,
        GattServiceProviderAdvertisingParameters, GattSession, GattSessionStatus, GattSessionStatusChangedEventArgs,
        GattSubscribedClient, GattWriteOption, GattWriteRequestedEventArgs,
    };
    use windows::Foundation::TypedEventHandler;
    use windows::Storage::Streams::{DataReader, DataWriter, IBuffer};

    /// What GATT takes from the MTU.
    const ATT: usize = 3;
    const REPORT: Duration = Duration::from_secs(30);

    fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
        m.lock().unwrap_or_else(PoisonError::into_inner)
    }

    struct Link {
        id: u32,
        /// Windows' id of the device that connected.
        device: String,
        max_packet: u32,
        packets: LinkPackets,
        queue: Mutex<Queue>,
        wake: Condvar,
        closed: AtomicBool,
        /// Packets and bytes that arrived.
        received: [AtomicU32; 2],
        /// The connection is gone, so there is nobody to say goodbye to.
        gone: AtomicBool,
    }

    static LINKS: LazyLock<Mutex<HashMap<u32, Arc<Link>>>> = LazyLock::new(Mutex::default);
    /// Ids aren't used again while the app runs.
    static NEXT: AtomicU32 = AtomicU32::new(1);
    /// Links whose writer still runs.
    static WRITERS: AtomicU32 = AtomicU32::new(0);

    /// Into bluetooth-links.log in the data folder, which starts anew with the app. It stays on this PC.
    pub fn log(line: String) {
        static LOG: OnceLock<(Instant, Mutex<Option<File>>)> = OnceLock::new();
        let (start, file) = LOG.get_or_init(|| {
            let mut file = File::create(crate::system::data_dir().join("bluetooth-links.log")).ok();
            if let Some(f) = &mut file {
                let _ = writeln!(f, "TerraLink {}, Bluetooth links. Times in seconds.", env!("CARGO_PKG_VERSION"));
            }
            (Instant::now(), Mutex::new(file))
        });
        if let Some(f) = lock(file).as_mut() {
            let _ = writeln!(f, "{:8.2}  {line}", start.elapsed().as_secs_f32());
        }
    }

    fn buffer(bytes: &[u8]) -> Result<IBuffer> {
        let w = DataWriter::new()?;
        w.WriteBytes(bytes)?;
        w.DetachBuffer()
    }

    fn bytes(buf: &IBuffer) -> Result<Vec<u8>> {
        let mut v = vec![0u8; buf.Length()? as usize];
        DataReader::FromBuffer(buf)?.ReadBytes(&mut v)?;
        Ok(v)
    }

    fn guid(s: &str) -> GUID {
        GUID::from_u128(u128::from_str_radix(&s.replace('-', ""), 16).unwrap_or_default())
    }

    /// The core's way to the links. Its threads must not wait here.
    struct Delegate;

    impl LinkDelegate for Delegate {
        fn send_frame(&self, link_id: u32, data: Vec<u8>) -> bool {
            find(link_id).is_some_and(|l| l.add(|q| q.push(data)))
        }

        fn send_voice(&self, link_id: u32, data: Vec<u8>) -> bool {
            find(link_id).is_some_and(|l| l.add(|q| q.push_voice(data)))
        }

        /// The phone asks for the fast connection; a PC that was connected to can't.
        fn link_realtime(&self, link_id: u32, realtime: bool) {
            log(format!("link {link_id}: {}", if realtime { "a call starts" } else { "the call is over" }));
        }

        fn close_link(&self, link_id: u32) {
            close(link_id, false, "not needed any more");
        }
    }

    fn find(id: u32) -> Option<Arc<Link>> {
        lock(&LINKS).get(&id).cloned()
    }

    fn of_device(device: &str) -> Option<Arc<Link>> {
        lock(&LINKS).values().find(|l| l.device == device).cloned()
    }

    pub fn start() {
        terralink_core::set_link_delegate(Box::new(Delegate));
    }

    pub fn close_all(why: &str) {
        let ids: Vec<u32> = lock(&LINKS).keys().copied().collect();
        for id in ids {
            close(id, true, why);
        }
    }

    /// The app quits: closes every link and waits a moment, so that the other devices are told.
    /// They would keep a dead link for most of a minute otherwise.
    pub fn finish() {
        close_all("TerraLink quits");
        let until = Instant::now() + Duration::from_secs(1);
        while WRITERS.load(Ordering::Acquire) > 0 && Instant::now() < until {
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// Ends a link. `tell`: the core doesn't know yet.
    fn close(id: u32, tell: bool, why: &str) {
        let Some(link) = lock(&LINKS).remove(&id) else { return };
        link.closed.store(true, Ordering::Release);
        // With the queue's lock, or the writer could miss it just before it waits.
        drop(lock(&link.queue));
        link.wake.notify_all();
        log(format!("link {id} closed: {why}"));
        if tell {
            terralink_core::link_closed(id);
        }
    }

    impl Link {
        fn add(&self, push: impl FnOnce(&mut Queue) -> bool) -> bool {
            if self.closed.load(Ordering::Acquire) {
                return false;
            }
            let kept = push(&mut lock(&self.queue));
            self.wake.notify_one();
            kept
        }

        /// What to send next. None when the link is closed.
        fn next(&self) -> Option<Vec<u8>> {
            let mut q = lock(&self.queue);
            loop {
                if self.closed.load(Ordering::Acquire) {
                    return None;
                }
                // A packet has one byte of its own.
                if let Some(data) = q.next(self.max_packet as usize - 1) {
                    return Some(data);
                }
                q = self.wake.wait(q).unwrap_or_else(PoisonError::into_inner);
            }
        }
    }

    /// The links' own service. It is never announced: devices find this PC by its beacon, and the
    /// service once they are connected. The beacon stops at times, such as for Quick Share, and
    /// Windows then takes its service away from connected devices too.
    pub fn publish() -> Result<(GattServiceProvider, Vec<GattLocalCharacteristic>)> {
        let r = GattServiceProvider::CreateAsync(guid(&terralink_core::link_service_uuid()))?.get()?;
        log(format!("links' own service: {:?}", r.Error()?));
        let provider = r.ServiceProvider()?;
        provider.AdvertisementStatusChanged(
            &TypedEventHandler::<_, GattServiceProviderAdvertisementStatusChangedEventArgs>::new(move |_, args| {
                if let Some(a) = args.as_ref() {
                    log(format!("links' own service: {:?}, {:?}", a.Status()?, a.Error()?));
                }
                Ok(())
            }),
        )?;
        let characteristics = serve(&provider)?;
        let params = GattServiceProviderAdvertisingParameters::new()?;
        params.SetIsDiscoverable(false)?;
        params.SetIsConnectable(false)?;
        provider.StartAdvertisingWithParameters(&params)?;
        Ok((provider, characteristics))
    }

    /// Adds the two characteristics to a service, before it starts.
    pub fn serve(provider: &GattServiceProvider) -> Result<Vec<GattLocalCharacteristic>> {
        let service = provider.Service()?;
        let add = |id: String, p: GattCharacteristicProperties| -> Result<GattLocalCharacteristic> {
            let params = GattLocalCharacteristicParameters::new()?;
            params.SetCharacteristicProperties(p)?;
            // No pairing: the core encrypts everything, as on the links between phones.
            params.SetReadProtectionLevel(GattProtectionLevel::Plain)?;
            params.SetWriteProtectionLevel(GattProtectionLevel::Plain)?;
            service.CreateCharacteristicAsync(guid(&id), &params)?.get()?.Characteristic()
        };
        let from = add(terralink_core::link_write_uuid(), GattCharacteristicProperties::Write)?;
        let to = add(terralink_core::link_answer_uuid(), GattCharacteristicProperties::Indicate)?;
        let answers = to.clone();
        from.WriteRequested(&TypedEventHandler::<_, GattWriteRequestedEventArgs>::new(move |_, args| {
            let Some(args) = args.as_ref() else { return Ok(()) };
            let deferral = args.GetDeferral()?;
            let result = arrived(args, &answers);
            deferral.Complete()?;
            result
        }))?;
        log("ready for links".into());
        Ok(vec![from, to])
    }

    fn arrived(args: &GattWriteRequestedEventArgs, answers: &GattLocalCharacteristic) -> Result<()> {
        let request = args.GetRequestAsync()?.get()?;
        let packet = bytes(&request.Value()?)?;
        let session = args.Session()?;
        let device = session.DeviceId()?.Id()?.to_string();
        let link = of_device(&device);
        let read = match &link {
            Some(l) => l.packets.read(packet),
            None => LinkPackets::new().read(packet),
        };
        match (read, link) {
            (LinkPacket::Open { max_packet }, old) => {
                if let Some(l) = old {
                    close(l.id, true, "the device connected again");
                }
                open(session, device, max_packet, answers.clone())?;
            }
            (LinkPacket::Data { bytes }, Some(l)) => {
                l.received[0].fetch_add(1, Ordering::Relaxed);
                l.received[1].fetch_add(bytes.len() as u32, Ordering::Relaxed);
                terralink_core::link_data(l.id, bytes);
            }
            (LinkPacket::Close, Some(l)) => {
                l.gone.store(true, Ordering::Release);
                close(l.id, true, "the device closed it");
            }
            (LinkPacket::Broken, Some(l)) => close(l.id, true, "a packet went missing"),
            // The rest of a link that was closed here.
            (_, None) => {}
        }
        // After taking it, so that packets stay in order.
        if request.Option()? == GattWriteOption::WriteWithResponse {
            request.Respond()?;
        }
        Ok(())
    }

    fn open(session: GattSession, device: String, max_reply: u32, answers: GattLocalCharacteristic) -> Result<()> {
        let mtu = usize::from(session.MaxPduSize()?);
        let max_packet = max_reply.min(mtu.saturating_sub(ATT) as u32).max(20);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let link = Arc::new(Link {
            id,
            device,
            max_packet,
            packets: LinkPackets::new(),
            queue: Mutex::default(),
            wake: Condvar::new(),
            closed: AtomicBool::new(false),
            received: Default::default(),
            gone: AtomicBool::new(false),
        });
        lock(&LINKS).insert(id, link.clone());
        log(format!("link {id} open: MTU {mtu}, packets of {max_packet}, the device takes {max_reply}"));
        let ended = link.clone();
        session.SessionStatusChanged(&TypedEventHandler::<GattSession, GattSessionStatusChangedEventArgs>::new(move |_, args| {
            if args.as_ref().and_then(|a| a.Status().ok()) == Some(GattSessionStatus::Closed) {
                ended.gone.store(true, Ordering::Release);
                close(ended.id, true, "the connection ended");
            }
            Ok(())
        }))?;
        // The core says hello at once, and must know the link before any bytes from it.
        terralink_core::link_opened(id, false);
        WRITERS.fetch_add(1, Ordering::AcqRel);
        thread::Builder::new()
            .name(format!("terralink-link-{id}"))
            .spawn(move || {
                write(&link, &session, &answers);
                WRITERS.fetch_sub(1, Ordering::AcqRel);
            })
            .expect("link thread");
        Ok(())
    }

    /// Sends what is queued until the link closes.
    fn write(link: &Link, session: &GattSession, answers: &GattLocalCharacteristic) {
        let Some(client) = listener(session, answers) else {
            close(link.id, true, "the device doesn't listen");
            return;
        };
        let send = |packet: &[u8]| -> bool {
            let tell = || answers.NotifyValueForSubscribedClientAsync(&buffer(packet)?, &client)?.get()?.Status();
            match tell() {
                Ok(GattCommunicationStatus::Success) => true,
                other => {
                    log(format!("link {}: not sent: {other:?}", link.id));
                    false
                }
            }
        };
        let mut seen = Seen::default();
        while let Some(data) = link.next() {
            for p in link.packets.cut(data, link.max_packet) {
                let t = Instant::now();
                if !send(&p) {
                    close(link.id, true, "sending failed");
                    seen.report(link);
                    return;
                }
                seen.packet(p.len(), t.elapsed());
            }
            if seen.since.elapsed() >= REPORT {
                seen.report(link);
                seen = Seen::default();
            }
        }
        seen.report(link);
        if !link.gone.load(Ordering::Acquire) {
            send(&link.packets.closing());
        }
    }

    /// The device as something to answer to. It listens before it opens a link.
    fn listener(session: &GattSession, answers: &GattLocalCharacteristic) -> Option<GattSubscribedClient> {
        let id = session.DeviceId().and_then(|d| d.Id()).ok()?;
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            let mine = |c: &GattSubscribedClient| c.Session().and_then(|s| s.DeviceId()).and_then(|d| d.Id()).is_ok_and(|i| i == id);
            if let Some(c) = answers.SubscribedClients().ok()?.into_iter().find(mine) {
                return Some(c);
            }
            if Instant::now() > until {
                return None;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// How a link does, for the log.
    struct Seen {
        since: Instant,
        packets: u32,
        bytes: usize,
        total: Duration,
        longest: Duration,
    }

    impl Default for Seen {
        fn default() -> Self {
            Self { since: Instant::now(), packets: 0, bytes: 0, total: Duration::ZERO, longest: Duration::ZERO }
        }
    }

    impl Seen {
        fn packet(&mut self, bytes: usize, took: Duration) {
            self.packets += 1;
            self.bytes += bytes;
            self.total += took;
            self.longest = self.longest.max(took);
        }

        fn report(&self, link: &Link) {
            if self.packets == 0 {
                return;
            }
            log(format!(
                "link {}: sent {} packets, {} bytes in {:.0} s; {:.0} ms each, longest {} ms; {} voice frames dropped so far; received {} packets, {} bytes so far",
                link.id,
                self.packets,
                self.bytes,
                self.since.elapsed().as_secs_f32(),
                self.total.as_secs_f32() * 1000.0 / self.packets as f32,
                self.longest.as_millis(),
                lock(&link.queue).voice_dropped,
                link.received[0].load(Ordering::Relaxed),
                link.received[1].load(Ordering::Relaxed),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_goes_first_and_drops_its_oldest() {
        let mut q = Queue::default();
        assert!(q.push(vec![1; 10]));
        assert!(q.push_voice(vec![2]) && q.push_voice(vec![3]) && q.push_voice(vec![4]));
        assert!(!q.push_voice(vec![5]), "one was dropped");
        assert_eq!(q.voice_dropped, 1);
        assert_eq!(q.next(2), Some(vec![3, 4]));
        assert_eq!(q.next(2), Some(vec![5]));
        assert_eq!(q.next(2), Some(vec![1; 10]), "a long frame goes whole");
        assert_eq!(q.next(2), None);
    }

    #[test]
    fn short_frames_share_a_packet_and_a_full_queue_refuses() {
        let mut q = Queue::default();
        for i in 0..FRAMES {
            assert!(q.push(vec![i as u8; 5]));
        }
        assert!(!q.push(vec![0]));
        let first = q.next(19).unwrap();
        assert_eq!(first, [vec![0; 5], vec![1; 5], vec![2; 5]].concat());
        assert_eq!(q.frames.len(), FRAMES - 3);
    }
}
