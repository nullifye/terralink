//! A command-line Quick Share, for trying the crate against real devices:
//!
//!   cargo run --release --features mdns --example qs -- receive [folder]
//!   cargo run --release --features mdns --example qs -- send <file>...
//!   cargo run --release --features mdns --example qs -- send "text:https://example.com"
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::zombie_processes)]

use quickshare::*;
use std::{
    io::Write,
    path::PathBuf,
    sync::{mpsc, Arc},
    time::{Duration, Instant},
};

struct Chan(mpsc::Sender<(u64, Event)>);

impl Events for Chan {
    fn event(&self, id: u64, event: Event) {
        let _ = self.0.send((id, event));
    }

    fn debug(&self, id: u64, step: &str) {
        eprintln!("[{id}] . {step}");
    }
}

fn profile() -> Profile {
    let (os, device) =
        if cfg!(windows) { (Os::Windows, DeviceType::Laptop) } else { (Os::Apple, DeviceType::Laptop) };
    Profile::new(&std::env::var("QS_NAME").unwrap_or("TerraLink test".into()), device, os).unwrap()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("receive") => receive(args.get(1).map_or(".".into(), PathBuf::from)),
        Some("browse") => {
            browse(|f| println!("{f:?}"));
            std::thread::sleep(Duration::from_secs(20));
        }
        Some("send") if args.len() > 1 => send_files(&args[1..]),
        _ => eprintln!("usage: qs receive [folder] | qs send <file>... | qs send text:<text>"),
    }
}

fn receive(folder: PathBuf) {
    let (tx, rx) = mpsc::channel();
    let p = profile();
    println!("visible as \"{}\", saving to {}", p.name, folder.display());
    let r = Receiver::start(p, Arc::new(Folder::new(folder)), Arc::new(Chan(tx))).unwrap();
    let (name, txt) = r.announcement();
    let _a = announce(&name, &txt, r.port());
    // Ends by itself after QS_SECS, so that other devices are told it has gone.
    let secs = std::env::var("QS_SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(600);
    let until = Instant::now() + Duration::from_secs(secs);
    while let Ok((id, e)) = rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
        show(id, &e);
        if let Event::Request { .. } = e {
            // Answered on the keyboard, or at once with QS_YES=1 (for automatic tests).
            let yes = std::env::var("QS_YES").is_ok() || {
                print!("accept? [y/N] ");
                std::io::stdout().flush().unwrap();
                let mut s = String::new();
                std::io::stdin().read_line(&mut s).unwrap();
                s.trim().eq_ignore_ascii_case("y")
            };
            r.answer(id, yes);
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn announce(name: &str, txt: &str, port: u16) -> Announcer {
    Announcer::start(name, txt, port).unwrap()
}

#[cfg(target_os = "macos")]
fn announce(name: &str, txt: &str, port: u16) -> Announced {
    let args = ["-R", name, SERVICE_TYPE, "local", &port.to_string(), &format!("{TXT_KEY}={txt}")];
    Announced(std::process::Command::new("/usr/bin/dns-sd").args(args).stdout(std::process::Stdio::null()).spawn().unwrap())
}

#[cfg(target_os = "macos")]
struct Announced(std::process::Child);

#[cfg(target_os = "macos")]
impl Drop for Announced {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[cfg(not(target_os = "macos"))]
fn browse(on_found: impl Fn(Found) + Send + 'static) {
    std::mem::forget(Browser::start(on_found).unwrap());
}

/// On a Mac the system has to do it (see `mdns.rs`). The app uses Bonjour itself; here its
/// command-line tool is enough.
#[cfg(target_os = "macos")]
fn browse(on_found: impl Fn(Found) + Send + 'static) {
    use std::{collections::HashSet, net::ToSocketAddrs, sync::Mutex, thread};
    let on_found = Arc::new(Mutex::new(on_found));
    thread::spawn(move || {
        let mut seen = HashSet::new();
        for line in dns_sd(&["-B", SERVICE_TYPE, "local"]) {
            let w: Vec<&str> = line.split_whitespace().collect();
            let (Some(&"Add"), Some(&name)) = (w.get(1), w.last()) else { continue };
            if endpoint_id_of(name).is_none() || !seen.insert(name.to_string()) {
                continue;
            }
            let (name, on_found) = (name.to_string(), on_found.clone());
            // Keeps running: the details change when the code is scanned.
            thread::spawn(move || {
                let mut addrs = Vec::new();
                for line in dns_sd(&["-L", &name, SERVICE_TYPE, "local"]) {
                    if let Some((_, rest)) = line.split_once("can be reached at ") {
                        let at = rest.split(' ').next().unwrap_or("").replacen(".:", ":", 1);
                        addrs = at.to_socket_addrs().map(|a| a.filter(|a| a.is_ipv4()).collect()).unwrap_or_default();
                    } else if let Some(txt) = line.split_whitespace().find_map(|w| w.strip_prefix("n=")) {
                        if !addrs.is_empty() {
                            on_found.lock().unwrap()(Found::Device {
                                service_name: name.clone(),
                                txt: txt.into(),
                                addrs: addrs.clone(),
                            });
                        }
                    }
                }
            });
        }
    });
}

#[cfg(target_os = "macos")]
fn dns_sd(args: &[&str]) -> impl Iterator<Item = String> {
    use std::{io::BufRead, process::*};
    let c = Command::new("/usr/bin/dns-sd").args(args).stdout(Stdio::piped()).spawn().unwrap();
    std::io::BufReader::new(c.stdout.unwrap()).lines().map_while(std::result::Result::ok)
}

fn send_files(paths: &[String]) {
    let qr = Arc::new(QrKey::new().unwrap());
    println!("{}\n{}", draw(&qr_squares(&qr.url()).unwrap()), qr.url());
    // QS_QR=<file.svg> also saves the code as a picture.
    if let Ok(path) = std::env::var("QS_QR") {
        std::fs::write(path, svg(&qr_squares(&qr.url()).unwrap())).unwrap();
    }
    println!("scan the code with the other device...");
    let (found_tx, found) = mpsc::channel();
    browse(move |f| {
        let _ = found_tx.send(f);
    });
    let wanted = std::env::var("QS_TO").ok();
    let addrs = loop {
        if let Found::Device { service_name, txt, addrs } = found.recv().unwrap() {
            let (Some(id), Some(info)) = (endpoint_id_of(&service_name), EndpointInfo::parse_txt(&txt)) else {
                continue;
            };
            let scanned = qr.matches(&info);
            println!("found {id} {:?} {addrs:?} scanned: {}", info.name, scanned.is_some());
            if scanned.is_some() || (wanted.is_some() && info.name == wanted) {
                break addrs;
            }
        }
    };
    // "text:…" sends what follows instead of files.
    let content: Content = match paths.first().and_then(|p| p.strip_prefix("text:")) {
        Some(text) => text.to_string().into(),
        None => paths.iter().map(|p| OutFile::open(p.as_ref()).unwrap()).collect::<Vec<_>>().into(),
    };
    let (tx, rx) = mpsc::channel();
    let _s = send(1, move || addrs, profile(), content, Some(qr), Arc::new(Chan(tx))).unwrap();
    for (id, e) in rx {
        show(id, &e);
    }
}

fn show(id: u64, e: &Event) {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let t = START.get_or_init(Instant::now).elapsed().max(Duration::from_millis(1));
    match e {
        Event::Progress { done, total, bytes_per_sec } => {
            println!("[{id}] {t:.1?} {done} of {total}, {:.1} MB/s", *bytes_per_sec as f64 / 1e6)
        }
        e => println!("[{id}] {t:.1?} {e:?}"),
    }
}

fn svg(q: &[Vec<bool>]) -> String {
    let side = q.len() + 8;
    let mut s = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' width='700' height='700' viewBox='0 0 {side} {side}'><rect width='{side}' height='{side}' fill='white'/>"
    );
    for (y, row) in q.iter().enumerate() {
        for (x, _) in row.iter().enumerate().filter(|(_, dark)| **dark) {
            s += &format!("<rect x='{}' y='{}' width='1.02' height='1.02'/>", x + 4, y + 4);
        }
    }
    s + "</svg>"
}

/// Two rows per line, light on dark terminals.
fn draw(q: &[Vec<bool>]) -> String {
    let n = q.len() as i32;
    let dark = |x: i32, y: i32| (0..n).contains(&x) && (0..n).contains(&y) && q[y as usize][x as usize];
    let mut s = String::new();
    for y in (-2..n + 2).step_by(2) {
        for x in -2..n + 2 {
            s.push(match (dark(x, y), dark(x, y + 1)) {
                (false, false) => '█',
                (false, true) => '▀',
                (true, false) => '▄',
                (true, true) => ' ',
            });
        }
        s.push('\n');
    }
    s
}
