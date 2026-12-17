//! Tries Quick Share between this PC and a phone without a shared Wi-Fi, step by step, and writes
//! down what happens. Uses the same files as the app. Not part of any release.
#![cfg_attr(not(windows), allow(unused))]

#[cfg(windows)]
#[path = "../../src-tauri/src/quick_share_ble.rs"]
mod ble;
#[cfg(windows)]
#[path = "../../src-tauri/src/quick_share_wifi.rs"]
mod wifi;

#[cfg(windows)]
mod probe;

#[cfg(windows)]
fn main() {
    trial::main()
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Only for Windows.");
}

#[cfg(windows)]
mod trial {
    use super::{ble, probe, wifi};
    use quickshare::{DeviceType, Event, Events, Folder, Hub, NearbyBluetooth, Os, OutFile};
    use std::{
        collections::HashMap,
        fs::File,
        io::{self, Read, Write},
        path::PathBuf,
        sync::{mpsc, Arc, Mutex, OnceLock},
        time::{Duration, Instant},
    };

    static LOG: OnceLock<(Instant, Mutex<Option<File>>)> = OnceLock::new();

    fn folder() -> PathBuf {
        std::env::current_exe().ok().and_then(|p| p.parent().map(PathBuf::from)).unwrap_or_default()
    }

    fn log(s: String) {
        let (start, file) = LOG.get_or_init(|| (Instant::now(), Mutex::new(File::create(folder().join("trial-log.txt")).ok())));
        let line = format!("{:8.2}  {s}", start.elapsed().as_secs_f32());
        println!("{line}");
        if let Some(f) = file.lock().unwrap().as_mut() {
            let _ = writeln!(f, "{line}");
        }
    }

    fn ask(question: &str) -> String {
        print!("{question} ");
        let _ = io::stdout().flush();
        let mut s = String::new();
        let _ = io::stdin().read_line(&mut s);
        s.trim().to_lowercase()
    }

    struct Chan(mpsc::Sender<(u64, Event)>);

    impl Events for Chan {
        fn event(&self, id: u64, event: Event) {
            let _ = self.0.send((id, event));
        }

        fn debug(&self, _: u64, step: &str) {
            log(format!(". {step}"));
        }
    }

    pub fn main() {
        log("Quick Share trial 7".into());
        std::panic::set_hook(Box::new(|p| log(format!("CRASH: {p}"))));
        loop {
            println!("\n 1  Look for phones\n 2  Send a small file (100 KB, Bluetooth only)\n 3  Send a large file (200 MB, moves to Wi-Fi)\n 4  Receive\n 5  Close");
            match ask("Number:").as_str() {
                "1" => drop(look()),
                "2" => send(100 << 10),
                "3" => {
                    println!("The PC will leave its Wi-Fi for this, so its internet stops until the file is sent.");
                    if ask("Go on? (y/n)") == "y" {
                        send(200 << 20)
                    }
                }
                "4" => receive(),
                "5" => return,
                _ => {}
            }
        }
    }

    struct Found {
        address: ble::Address,
        name: String,
    }

    fn look() -> Vec<Found> {
        log("looking for 10 seconds".into());
        let heard: Arc<Mutex<HashMap<ble::Address, (Vec<u8>, i16)>>> = Arc::default();
        let h = heard.clone();
        match ble::Scanner::start(move |a, data, rssi| {
            h.lock().unwrap().insert(a, (data, rssi));
        }) {
            Ok(_scanner) => std::thread::sleep(Duration::from_secs(10)),
            Err(e) => log(format!("looking failed: {e}")),
        }
        let (tx, _rx) = mpsc::channel();
        let hub = Hub::new(DeviceType::Laptop, Os::Windows, Arc::new(Chan(tx)));
        let mut heard: Vec<_> = heard.lock().unwrap().drain().collect();
        heard.sort_by_key(|(_, (_, rssi))| -rssi);
        let mut found = Vec::new();
        for (address, (data, rssi)) in heard {
            let text: String = data.iter().map(|b| format!("{b:02x}")).collect();
            log(format!("heard at {rssi} dBm, random address {}: {text}", address.random));
            let name = match hub.nearby_gatt(&data) {
                Some(NearbyBluetooth::Device { device, .. }) => device.name,
                Some(NearbyBluetooth::Ask { .. }) => match ble::ask(address, log) {
                    Ok(a) => match a.advert.as_deref().and_then(|d| hub.nearby_gatt(d)) {
                        Some(NearbyBluetooth::Device { device, .. }) => device.name,
                        _ => a.bluetooth_name.unwrap_or("(no name)".into()),
                    },
                    Err(e) => format!("(no name: {e})"),
                },
                None => {
                    log("  hidden: not visible to everyone".into());
                    continue;
                }
            };
            log(format!("  {}: {name}", found.len() + 1));
            found.push(Found { address, name });
        }
        if found.is_empty() {
            log("no phones found".into());
        }
        found
    }

    #[derive(PartialEq)]
    enum End {
        Nothing,
        /// Failed before there was a code.
        Early,
        Over,
    }

    /// Follows one transfer to its end.
    fn follow(hub: &Hub, rx: &mpsc::Receiver<(u64, Event)>, wait: Duration) -> End {
        let started = Instant::now();
        let mut coded = false;
        let mut shown = Instant::now();
        while let Ok((id, e)) = rx.recv_timeout(wait) {
            match e {
                Event::Request { device, code, files, total, .. } => {
                    coded = true;
                    log(format!("request from {device:?}, code {code}, {} file(s), {total} bytes", files.len()));
                    if total > 128 << 10 {
                        println!("The PC will leave its Wi-Fi for this, so its internet stops until the files are here.");
                    }
                    let yes = ask("Does the phone show the same code, and do you accept? (y/n)") == "y";
                    hub.answer(id, yes);
                }
                Event::Code(c) => {
                    coded = true;
                    log(format!("code {c}: accept on the phone if it shows the same"))
                }
                Event::Accepted => log("accepted".into()),
                Event::Progress { done, total, bytes_per_sec } => {
                    if shown.elapsed() > Duration::from_secs(1) || done == total {
                        shown = Instant::now();
                        log(format!("{done} of {total}, {:.2} MB/s", bytes_per_sec as f64 / 1e6));
                    }
                }
                Event::FileSaved { name, place } => log(format!("saved {name} in {place}")),
                Event::Finished => {
                    log(format!("FINISHED after {:?}", started.elapsed()));
                    return End::Over;
                }
                Event::Failed(e) => {
                    log(format!("FAILED: {e:?}"));
                    return if coded { End::Over } else { End::Early };
                }
            }
        }
        End::Nothing
    }

    fn send(size: u64) {
        let mut found = look();
        if found.is_empty() {
            return;
        }
        let i = if found.len() == 1 { 1 } else { ask("Send to which number?").parse().unwrap_or(0) };
        if i == 0 || i > found.len() {
            return;
        }
        let to = found.swap_remove(i - 1);
        for small in [false, true] {
            log(format!("sending {size} bytes to {}, small packets {small}", to.name));
            if attempt(size, to.address, small) != End::Early {
                break;
            }
        }
        // Lets the PC go back to its Wi-Fi.
        std::thread::sleep(Duration::from_secs(2));
    }

    fn attempt(size: u64, to: ble::Address, small: bool) -> End {
        let (tx, rx) = mpsc::channel();
        let hub = Hub::new(DeviceType::Laptop, Os::Windows, Arc::new(Chan(tx)));
        let open = Box::new(move || match ble::connect(to, small, log) {
            Ok(l) => {
                log("connected over Bluetooth".into());
                Some(l)
            }
            Err(e) => {
                log(format!("connecting failed: {e}"));
                None
            }
        });
        let file = OutFile {
            name: format!("trial-{size}.bin"),
            mime: "application/octet-stream".into(),
            size,
            data: Box::new(io::repeat(7).take(size)),
        };
        match hub.send("Windows trial", vec![], Some((open, wifi::Wifi::new(log))), vec![file], false) {
            Ok(_) => follow(&hub, &rx, Duration::from_secs(120)),
            Err(e) => {
                log(format!("FAILED to start: {e:?}"));
                End::Over
            }
        }
    }

    fn receive() {
        let (tx, rx) = mpsc::channel();
        let hub = Arc::new(Hub::new(DeviceType::Laptop, Os::Windows, Arc::new(Chan(tx))));
        let place = folder().join("received");
        let _ = std::fs::create_dir_all(&place);
        let host = hub.start_receiving("Windows trial", Arc::new(Folder::new(place))).and_then(|_| hub.bluetooth_advert(0));
        let advert = match host {
            Ok(a) => a,
            Err(e) => return log(format!("receiving failed: {e:?}")),
        };
        let h = hub.clone();
        let host = ble::Host::start(
            &advert,
            move |link| {
                log("a device connected over Bluetooth".into());
                h.accept_bluetooth(link, wifi::Wifi::new(log));
            },
            log,
        );
        let _host = match host {
            Ok(h) => h,
            Err(e) => {
                log(e);
                return probe::run(log);
            }
        };
        log("visible as \"Windows trial\" for 3 minutes; choose it on the phone".into());
        if follow(&hub, &rx, Duration::from_secs(180)) == End::Nothing {
            log("nothing came".into());
        }
        hub.stop_receiving();
        std::thread::sleep(Duration::from_secs(2));
    }
}
