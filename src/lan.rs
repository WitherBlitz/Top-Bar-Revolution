//! The other PCs. Every bar broadcasts its numbers as one small UDP packet a second and hears
//! everyone else's, in the same form the old TopBar Extras used, so old and new bars see each other.
//! Only private addresses are heard and every value is clamped, so a stray packet can do no more
//! than show a made-up number.
//!
//! A PC once heard is remembered with its network cards' addresses, so it can be woken while it is
//! off: the standard magic packet (6 x FF, then the address 16 times) to ports 9 and 7.

use crate::conf::{home, write, Lan};
use crate::stats::{gpu_short, GpuProcs, Procs, Row, Stats};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};
use windows_sys::Win32::NetworkManagement::IpHelper::*;
use windows_sys::Win32::Networking::WinSock::*;

const APP: &str = "TopBarExtras";
const MAX_PACKET: usize = 8192;
const MAX_PCS: usize = 64;
const WAKE_WAIT: Duration = Duration::from_secs(120);

pub struct PeerGpu {
    pub name: String,
    pub short: String,
    pub load: f32,
    pub used: f32,
    pub total: f32,
    pub top: Option<Vec<Row>>,
}

pub struct Peer {
    pub cpu: f32,
    pub used: f32,
    pub total: f32,
    pub gpus: Vec<PeerGpu>,
    /// Not there when the PC doesn't share it.
    pub top_cpu: Option<Vec<Row>>,
    pub top_ram: Option<Vec<Row>>,
    until: Instant,
}

/// What is remembered of a PC while it is off.
#[derive(Serialize, Deserialize, Default, Clone, PartialEq)]
#[serde(default)]
pub struct Known {
    pub name: String,
    pub address: String,
    pub mask: String,
    pub macs: Vec<String>,
    pub cpu: String,
    pub gpus: Vec<String>,
}

pub struct Net {
    conf: Lan,
    me: String,
    socket: Option<UdpSocket>,
    /// Why this PC can't listen, if it can't.
    pub problem: String,
    peers: HashMap<String, Peer>,
    pub known: BTreeMap<String, Known>,
    changed: bool,
    woken: HashMap<String, Instant>,
    learned: (Sender<(String, String, String)>, Receiver<(String, String, String)>),
    cards: Vec<Card>,
    cards_at: Option<Instant>,
    procs: Procs,
    gpu_procs: Option<GpuProcs>,
}

/// A network card with an address on a private network.
#[derive(Clone)]
struct Card {
    mac: String,
    ip: Ipv4Addr,
    mask: Ipv4Addr,
}

impl Card {
    fn broadcast(&self) -> Ipv4Addr {
        Ipv4Addr::from(u32::from(self.ip) | !u32::from(self.mask))
    }
}

fn file() -> std::path::PathBuf {
    home().join("known-pcs.json")
}

impl Net {
    pub fn new(me: &str) -> Net {
        let old = std::env::var_os("APPDATA").map(|d| std::path::PathBuf::from(d).join(r"TopBar\known-pcs.json")).unwrap_or_default();
        let read = |p| std::fs::read_to_string(p).ok().and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok());
        Net {
            conf: Lan { share: false, listen: false, ..Lan::default() },
            me: me.to_string(),
            socket: None,
            problem: String::new(),
            peers: HashMap::new(),
            known: read(file()).or_else(|| read(old)).unwrap_or_default(),
            changed: false,
            woken: HashMap::new(),
            learned: channel(),
            cards: Vec::new(),
            cards_at: None,
            procs: Procs::default(),
            gpu_procs: None,
        }
    }

    pub fn configure(&mut self, c: &Lan) {
        if self.conf.share && !c.share {
            self.bye();
        }
        if !c.listen || c.port != self.conf.port {
            self.socket = None;
            self.peers.clear();
        }
        self.conf = c.clone();
        self.problem.clear();
        if (c.listen || c.share) && self.socket.is_none() {
            match open(c.port) {
                Ok(s) => self.socket = Some(s),
                Err(e) => self.problem = format!("Can't use UDP port {}: {e}", c.port),
            }
        }
        if !c.share {
            self.procs = Procs::default();
            self.gpu_procs = None;
        }
    }

    /// Tell the others how this PC is doing.
    pub fn tell(&mut self, stats: &Stats) {
        if self.conf.share {
            let packet = self.packet(stats).to_string();
            self.broadcast(packet.as_bytes());
        }
    }

    /// Take in what the others said since the last time. Returns PCs heard for the first time (as
    /// far as the bar's settings know).
    pub fn hear(&mut self) -> Vec<String> {
        if self.cards_at.is_none_or(|t| t.elapsed() > Duration::from_secs(30)) {
            self.cards = cards();
            self.cards_at = Some(Instant::now());
        }
        let mut buf = [0u8; MAX_PACKET];
        for _ in 0..256 {
            let Some(Ok((n, SocketAddr::V4(from)))) = self.socket.as_ref().map(|s| s.recv_from(&mut buf)) else { break };
            if self.conf.listen && near(from.ip()) {
                if let Ok(v) = serde_json::from_slice(&buf[..n]) {
                    self.take(&v, *from.ip());
                }
            }
        }
        while let Ok((id, mac, mask)) = self.learned.1.try_recv() {
            if let Some(k) = self.known.get_mut(&id) {
                if !mac.is_empty() && !k.macs.contains(&mac) {
                    k.macs.insert(0, mac); // the one it talks through goes first
                    self.changed = true;
                }
                if !mask.is_empty() && k.mask != mask {
                    k.mask = mask;
                    self.changed = true;
                }
            }
        }
        if std::mem::take(&mut self.changed) {
            let _ = write(&file(), &serde_json::to_string_pretty(&self.known).unwrap_or_default());
        }
        let mut new: Vec<String> = self.peers.keys().filter(|id| self.conf.auto_add && self.peer(id).is_some() && !self.conf.known.contains(id)).cloned().collect();
        new.sort();
        new
    }

    fn broadcast(&self, bytes: &[u8]) {
        let Some(s) = &self.socket else { return };
        let mut to: Vec<Ipv4Addr> = self.cards.iter().map(Card::broadcast).collect();
        to.sort();
        to.dedup();
        if to.is_empty() {
            to.push(Ipv4Addr::BROADCAST);
        }
        for ip in to {
            let _ = s.send_to(bytes, SocketAddrV4::new(ip, self.conf.port));
        }
    }

    /// Tell the others this PC is going, so they needn't wait to notice.
    pub fn bye(&self) {
        if self.conf.share {
            self.broadcast(json!({ "app": APP, "v": 1, "id": self.me, "bye": true }).to_string().as_bytes());
        }
    }

    fn packet(&mut self, s: &Stats) -> Value {
        self.procs.sample();
        let g = self.gpu_procs.take().or_else(GpuProcs::new);
        self.gpu_procs = g.map(|mut g| {
            g.sample();
            g
        });
        let round = |v: f32, places: i32| {
            let k = 10f64.powi(places);
            (v as f64 * k).round() / k
        };
        let rows = |rows: Vec<Row>, places| rows.into_iter().map(|r| json!([r.name.chars().take(32).collect::<String>(), round(r.value, places), r.count])).collect::<Vec<_>>();
        let gpus: Vec<Value> = s
            .gpus
            .iter()
            .map(|g| {
                let loads = self.gpu_procs.as_ref().map(|p| p.of(g)).unwrap_or_default();
                json!({ "name": g.name, "short": g.short, "load": round(g.load, 1), "vram_used": round(g.used, 2), "vram_total": round(g.total, 2),
                        "top": rows(self.procs.by_gpu(&loads, 5), 1) })
            })
            .collect();
        let mut top = json!({ "ram": rows(self.procs.by_ram(6), 2) });
        if self.procs.ready {
            top["cpu"] = rows(self.procs.by_cpu(6), 1).into();
        }
        let macs: Vec<Value> = self.cards.iter().map(|c| json!({ "mac": c.mac, "ip": c.ip.to_string(), "mask": c.mask.to_string() })).collect();
        json!({ "app": APP, "v": 1, "id": self.me, "name": if self.conf.name.is_empty() { &self.me } else { &self.conf.name }, "interval": 1000,
                "cpu": { "name": crate::stats::cpu_name(), "load": round(s.cpu, 1) }, "ram": { "total": round(s.total, 2), "used": round(s.used, 2) },
                "top": top, "gpus": gpus, "macs": macs })
    }

    fn take(&mut self, v: &Value, from: Ipv4Addr) {
        let id = clean(&v["id"], 64).to_uppercase();
        if v["app"] != APP || id.is_empty() || id == self.me {
            return;
        }
        if v["bye"] == true {
            self.peers.remove(&id);
            return;
        }
        if !self.peers.contains_key(&id) && self.peers.len() >= MAX_PCS {
            return;
        }
        let num = |v: &Value, most: f32| (v.as_f64().unwrap_or(0.0) as f32).clamp(0.0, most);
        let rows = |v: &Value, most: f32| {
            v.as_array().map(|list| {
                list.iter()
                    .take(8)
                    .map(|r| Row { name: clean(&r[0], 40), value: num(&r[1], most), count: r[2].as_u64().unwrap_or(1).clamp(1, 9999) as u32 })
                    .filter(|r| !r.name.is_empty())
                    .collect()
            })
        };
        let gpus = v["gpus"].as_array().into_iter().flatten().take(8).map(|g| {
            let name = Some(clean(&g["name"], 64)).filter(|n| !n.is_empty()).unwrap_or("GPU".into());
            let total = num(&g["vram_total"], 1024.0);
            PeerGpu {
                short: Some(clean(&g["short"], 40)).filter(|n| !n.is_empty()).unwrap_or_else(|| gpu_short(&name)),
                name,
                load: num(&g["load"], 100.0),
                used: num(&g["vram_used"], total),
                total,
                top: rows(&g["top"], 100.0),
            }
        });
        let total = num(&v["ram"]["total"], 65536.0);
        let wait = v["interval"].as_u64().unwrap_or(1000).clamp(250, 60_000) * 4;
        let peer = Peer {
            cpu: num(&v["cpu"]["load"], 100.0),
            used: num(&v["ram"]["used"], total),
            total,
            gpus: gpus.collect(),
            top_cpu: rows(&v["top"]["cpu"], 100.0),
            top_ram: rows(&v["top"]["ram"], 65536.0),
            until: Instant::now() + Duration::from_millis(wait.max(5000)),
        };

        let new = !self.known.contains_key(&id);
        if new && self.known.len() >= MAX_PCS {
            let gone = self.known.keys().find(|k| !self.peers.contains_key(*k)).cloned();
            gone.map(|k| self.known.remove(&k));
        }
        let k = self.known.entry(id.clone()).or_default();
        let before = k.clone();
        k.name = Some(clean(&v["name"], 40)).filter(|n| !n.is_empty()).unwrap_or(id.clone());
        k.address = from.to_string();
        k.cpu = clean(&v["cpu"]["name"], 48);
        k.gpus = peer.gpus.iter().map(|g| g.name.clone()).collect();
        for m in v["macs"].as_array().into_iter().flatten().take(8) {
            if let Some(mac) = mac(m["mac"].as_str().unwrap_or("")).filter(|m| !k.macs.contains(m)) {
                k.macs.push(mac);
            }
        }
        self.changed |= *k != before;
        // The card it really talks through, asked of the network, so even a PC that doesn't say can
        // be woken. The answer can take seconds, so it isn't waited for.
        if new || before.address != k.address {
            let (to, cards) = (self.learned.0.clone(), self.cards.clone());
            let id = id.clone();
            std::thread::spawn(move || {
                let mask = cards.iter().find(|c| u32::from(c.ip) & u32::from(c.mask) == u32::from(from) & u32::from(c.mask)).map_or(String::new(), |c| c.mask.to_string());
                let _ = to.send((id, arp(from).unwrap_or_default(), mask));
            });
        }
        self.peers.insert(id, peer);
    }

    /// The PC, while it is on.
    pub fn peer(&self, id: &str) -> Option<&Peer> {
        self.peers.get(id).filter(|p| p.until > Instant::now())
    }

    pub fn name_of(&self, id: &str) -> String {
        self.known.get(id).map(|k| k.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| id.to_string())
    }

    pub fn cpu_of(&self, id: &str) -> &str {
        self.known.get(id).map_or("", |k| &k.cpu)
    }

    pub fn can_wake(&self, id: &str) -> bool {
        self.known.get(id).is_some_and(|k| !k.macs.is_empty())
    }

    /// Asked to wake in the last two minutes, and not back yet.
    pub fn waking(&self, id: &str) -> bool {
        self.woken.get(id).is_some_and(|t| t.elapsed() < WAKE_WAIT) && self.peer(id).is_none()
    }

    pub fn forget(&mut self, id: &str) {
        self.changed |= self.known.remove(id).is_some();
        self.peers.remove(id);
    }

    pub fn wake(&mut self, id: &str) {
        let Some(k) = self.known.get(id).filter(|k| !k.macs.is_empty()).cloned() else { return };
        self.woken.insert(id.to_string(), Instant::now());
        let mut to: Vec<Ipv4Addr> = self.cards.iter().map(Card::broadcast).chain([Ipv4Addr::BROADCAST]).collect();
        if let (Ok(ip), Ok(mask)) = (k.address.parse(), k.mask.parse()) {
            to.push(Card { mac: String::new(), ip, mask }.broadcast());
        }
        to.sort();
        to.dedup();
        std::thread::spawn(move || {
            let Ok(s) = UdpSocket::bind("0.0.0.0:0") else { return };
            let _ = s.set_broadcast(true);
            for _ in 0..3 {
                for packet in k.macs.iter().filter_map(|m| magic(m)) {
                    for ip in &to {
                        for port in [9, 7] {
                            let _ = s.send_to(&packet, (*ip, port));
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(150));
            }
        });
    }
}

/// A socket on the port, shared so an older bar on the same PC can keep hearing too.
fn open(port: u16) -> std::io::Result<UdpSocket> {
    use std::os::windows::io::FromRawSocket;
    UdpSocket::bind("127.0.0.1:0")?; // starts Winsock
                                     // SAFETY: the socket is handed to `UdpSocket`, which closes it.
    let s = unsafe {
        let s = socket(AF_INET as i32, SOCK_DGRAM, IPPROTO_UDP);
        if s == INVALID_SOCKET {
            return Err(std::io::Error::last_os_error());
        }
        let owned = UdpSocket::from_raw_socket(s as _);
        let yes = 1i32;
        setsockopt(s, SOL_SOCKET, SO_REUSEADDR, &raw const yes as *const u8, 4);
        let mut a: SOCKADDR_IN = std::mem::zeroed();
        a.sin_family = AF_INET;
        a.sin_port = port.to_be();
        if bind(s, &raw const a as *const SOCKADDR, size_of::<SOCKADDR_IN>() as i32) != 0 {
            return Err(std::io::Error::from_raw_os_error(WSAGetLastError()));
        }
        owned
    };
    s.set_broadcast(true)?;
    s.set_nonblocking(true)?;
    Ok(s)
}

fn near(ip: &Ipv4Addr) -> bool {
    ip.is_private() || ip.is_link_local() || ip.is_loopback()
}

/// Text without control characters, `most` letters at the longest.
fn clean(v: &Value, most: usize) -> String {
    v.as_str().unwrap_or("").chars().filter(|c| !c.is_control()).take(most).collect::<String>().trim().to_string()
}

/// "aa:bb:cc:dd:ee:ff", spelled any usual way, as "AA-BB-CC-DD-EE-FF".
fn mac(s: &str) -> Option<String> {
    let hex: Vec<char> = s.chars().filter(char::is_ascii_hexdigit).map(|c| c.to_ascii_uppercase()).collect();
    let text: Vec<String> = hex.chunks(2).map(|c| c.iter().collect()).collect();
    let first = u8::from_str_radix(text.first()?, 16).ok()?;
    (hex.len() == 12 && first & 1 == 0 && hex.iter().any(|c| *c != '0')).then(|| text.join("-"))
}

fn magic(m: &str) -> Option<Vec<u8>> {
    let m: Vec<u8> = mac(m)?.split('-').filter_map(|p| u8::from_str_radix(p, 16).ok()).collect();
    Some([vec![0xFF; 6], m.repeat(16)].concat())
}

fn arp(ip: Ipv4Addr) -> Option<String> {
    let (mut m, mut len) = ([0u8; 6], 6u32);
    // SAFETY: the address buffer's length is given.
    let ok = unsafe { SendARP(u32::from_ne_bytes(ip.octets()), 0, m.as_mut_ptr() as *mut _, &mut len) } == 0 && len == 6;
    ok.then(|| mac(&m.map(|b| format!("{b:02X}")).join("-"))).flatten()
}

fn cards() -> Vec<Card> {
    let mut len = 0;
    let mut out = Vec::new();
    // SAFETY: the first call gives the size of the list the second one fills; each entry points to
    // the next inside the same buffer.
    unsafe {
        GetAdaptersInfo(std::ptr::null_mut(), &mut len);
        let mut buf = vec![0u64; len as usize / 8 + 1];
        let mut a = buf.as_mut_ptr() as *mut IP_ADAPTER_INFO;
        if len == 0 || GetAdaptersInfo(a, &mut len) != 0 {
            return out;
        }
        while let Some(i) = a.as_ref() {
            let text = |b: &[i8; 16]| b.iter().take_while(|c| **c != 0).map(|c| *c as u8 as char).collect::<String>();
            let m = mac(&i.Address[..6].iter().map(|b| format!("{b:02X}")).collect::<String>());
            let mut at: *const IP_ADDR_STRING = &i.IpAddressList;
            while let Some(e) = at.as_ref() {
                if let (Some(mac), Ok(ip), Ok(mask)) = (m.clone(), text(&e.IpAddress.String).parse::<Ipv4Addr>(), text(&e.IpMask.String).parse::<Ipv4Addr>()) {
                    // Links to one other machine (VPNs) have no broadcast.
                    if (ip.is_private() || ip.is_link_local()) && u32::from(mask).leading_ones() < 31 && i.AddressLength == 6 {
                        out.push(Card { mac, ip, mask });
                    }
                }
                at = e.Next;
            }
            a = i.Next;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn net() -> Net {
        let mut n = Net::new("ME");
        n.known.clear();
        n.conf = Lan { listen: true, known: vec![], ..Lan::default() };
        n
    }

    #[test]
    fn hears_an_old_bar() {
        let mut n = net();
        let p = json!({ "app": "TopBarExtras", "v": 1, "id": "server", "name": "Server", "interval": 1000, "cpu": { "name": "Ryzen 5 5600G", "load": 12.5 },
            "ram": { "total": 15.4, "used": 11.8 }, "top": { "cpu": [["chrome", 5.5, 12]], "ram": [["plex", 1.5, 1]] },
            "gpus": [{ "name": "NVIDIA GeForce RTX 2080 Ti", "short": "RTX 2080 Ti", "load": 250, "vram_used": 1.5, "vram_total": 11.0, "top": [] }],
            "macs": [{ "mac": "02-00-5e-10-20-30", "ip": "192.168.1.2", "mask": "255.255.255.0" }] });
        n.take(&p, Ipv4Addr::new(192, 168, 1, 2));
        let s = n.peer("SERVER").expect("it is online");
        assert_eq!((s.cpu, s.gpus[0].load), (12.5, 100.0)); // clamped
        assert_eq!(s.top_cpu.as_ref().unwrap()[0], Row { name: "chrome".into(), value: 5.5, count: 12 });
        assert_eq!((n.name_of("SERVER"), n.can_wake("SERVER")), ("Server".into(), true));
        n.take(&json!({ "app": "TopBarExtras", "id": "SERVER", "bye": true }), Ipv4Addr::new(192, 168, 1, 2));
        assert!(n.peer("SERVER").is_none() && n.can_wake("SERVER"));
    }

    #[test]
    fn ignores_itself_and_strangers() {
        let mut n = net();
        n.take(&json!({ "app": "TopBarExtras", "id": "me" }), Ipv4Addr::LOCALHOST);
        n.take(&json!({ "app": "else", "id": "x" }), Ipv4Addr::LOCALHOST);
        n.take(&json!([1, 2]), Ipv4Addr::LOCALHOST);
        assert!(n.peers.is_empty() && n.known.is_empty());
        assert!(near(&Ipv4Addr::new(10, 1, 1, 1)) && !near(&Ipv4Addr::new(8, 8, 8, 8)));
    }

    #[test]
    fn its_own_packet_can_be_heard_by_another() {
        let mut a = net();
        a.me = "A".into();
        let mut s = Stats::default();
        s.sample(true);
        let p = a.packet(&s);
        let text = p.to_string();
        assert!(text.len() < MAX_PACKET, "{} bytes", text.len());
        let mut b = net();
        b.take(&serde_json::from_str(&text).unwrap(), Ipv4Addr::LOCALHOST);
        let seen = b.peer("A").unwrap();
        assert!((seen.total - s.total).abs() < 0.1 && seen.gpus.len() == s.gpus.len());
    }

    #[test]
    fn magic_packets() {
        assert_eq!(mac("aa:bb:cc:dd:ee:01").as_deref(), Some("AA-BB-CC-DD-EE-01"));
        assert_eq!(mac("ff:ff:ff:ff:ff:ff"), None);
        assert_eq!(mac("nope"), None);
        let p = magic("AA-BB-CC-DD-EE-01").unwrap();
        assert_eq!(p.len(), 102);
        assert_eq!(p[96..], [0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0x01]);
    }
}
