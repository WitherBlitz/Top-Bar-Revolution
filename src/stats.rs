//! This PC's numbers, from the same places Task Manager reads them. One round costs well under a
//! millisecond, so it is all done on the one thread, right before the bar is drawn.

use crate::win::{narrow, wide};
use std::collections::HashMap;
use std::ptr::{null, null_mut};
use std::time::Instant;
use windows_sys::Wdk::Graphics::Direct3D::*;
use windows_sys::Wdk::System::SystemInformation::NtQuerySystemInformation;
use windows_sys::Win32::Foundation::LUID;
use windows_sys::Win32::System::Performance::*;
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

const GB: f64 = 1024.0 * 1024.0 * 1024.0;

pub struct Gpu {
    pub name: String,
    pub short: String,
    pub load: f32,
    pub used: f32,
    pub total: f32,
    luid: (u32, i32),
    segments: u32,
    /// Running time of each engine at the last round, in 100 ns.
    engines: Vec<i64>,
}

#[derive(Default)]
pub struct Stats {
    pub cores: Vec<f32>,
    pub cpu: f32,
    pub used: f32,
    pub total: f32,
    pub gpus: Vec<Gpu>,
    /// Idle and total time of each core at the last round.
    times: Vec<(i64, i64)>,
    gpus_at: Option<Instant>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Row {
    pub name: String,
    pub value: f32,
    pub count: u32,
}

impl Stats {
    pub fn sample(&mut self, gpus: bool) {
        self.sample_cpu();
        // SAFETY: the structure says how long it is.
        unsafe {
            let mut m: MEMORYSTATUSEX = std::mem::zeroed();
            m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
            GlobalMemoryStatusEx(&mut m);
            self.total = (m.ullTotalPhys as f64 / GB) as f32;
            self.used = ((m.ullTotalPhys - m.ullAvailPhys) as f64 / GB) as f32;
        }
        if gpus {
            self.sample_gpus();
        }
    }

    fn sample_cpu(&mut self) {
        // SystemProcessorPerformanceInformation: idle, kernel (with idle), user, and three more.
        let mut raw = [[0i64; 6]; 256];
        let mut len = 0;
        // SAFETY: the buffer's length is given.
        let status = unsafe { NtQuerySystemInformation(8, raw.as_mut_ptr() as *mut _, size_of_val(&raw) as u32, &mut len) };
        if status != 0 {
            return;
        }
        let n = len as usize / size_of::<[i64; 6]>();
        let now: Vec<(i64, i64)> = raw[..n].iter().map(|t| (t[0], t[1] + t[2])).collect();
        if self.times.len() == n {
            let busy = |idle: i64, all: i64| if all > 0 { (100.0 * (all - idle) as f32 / all as f32).clamp(0.0, 100.0) } else { 0.0 };
            self.cores = now.iter().zip(&self.times).map(|(a, b)| busy(a.0 - b.0, a.1 - b.1)).collect();
            let sum = |f: fn(&(i64, i64)) -> i64| now.iter().map(f).sum::<i64>() - self.times.iter().map(f).sum::<i64>();
            self.cpu = busy(sum(|t| t.0), sum(|t| t.1));
        } else {
            self.cores = vec![0.0; n];
        }
        self.times = now;
    }

    /// The GPU by that name, or the main one for an empty name.
    pub fn gpu(&self, name: &str) -> Option<&Gpu> {
        if name.is_empty() {
            return self.gpus.iter().max_by(|a, b| a.total.total_cmp(&b.total));
        }
        self.gpus.iter().find(|g| g.name.eq_ignore_ascii_case(name))
    }

    /// Look for GPUs again at the next round.
    pub fn forget_gpus(&mut self) {
        self.gpus.clear();
        self.gpus_at = None;
    }

    fn sample_gpus(&mut self) {
        let now = Instant::now();
        let passed = self.gpus_at.replace(now).map(|t| (now - t).as_nanos() as f64 / 100.0);
        if passed.is_none() {
            self.gpus = find_gpus();
        }
        for g in &mut self.gpus {
            let mut most = 0.0f64;
            for (i, before) in g.engines.iter_mut().enumerate() {
                let time = query(g.luid, D3DKMT_QUERYSTATISTICS_NODE, i as u32).map(|r| {
                    // SAFETY: a node was asked for, so this is the part that was filled in.
                    unsafe { r.NodeInformation.GlobalInformation.RunningTime }
                });
                let Some(time) = time else { continue };
                if let Some(p) = passed.filter(|p| *p > 0.0 && *before > 0) {
                    most = most.max(100.0 * (time - *before) as f64 / p);
                }
                *before = time;
            }
            g.load = most.clamp(0.0, 100.0) as f32;
            let resident: u64 = (0..g.segments)
                .filter_map(|i| query(g.luid, D3DKMT_QUERYSTATISTICS_SEGMENT, i))
                // SAFETY: a segment was asked for, so this is the part that was filled in.
                .map(|r| unsafe { r.SegmentInformation })
                .filter(|s| s.Aperture == 0)
                .map(|s| s.BytesResident)
                .sum();
            g.used = (resident as f64 / GB) as f32;
        }
    }
}

fn query(luid: (u32, i32), what: D3DKMT_QUERYSTATISTICS_TYPE, id: u32) -> Option<D3DKMT_QUERYSTATISTICS_RESULT> {
    let mut q = D3DKMT_QUERYSTATISTICS { Type: what, AdapterLuid: LUID { LowPart: luid.0, HighPart: luid.1 }, ..Default::default() };
    q.Anonymous.QueryNode.NodeId = id; // a segment's number sits in the same place
                                       // SAFETY: the structure is the one the function fills in.
    (unsafe { D3DKMTQueryStatistics(&raw mut q) } == 0).then_some(q.QueryResult)
}

fn find_gpus() -> Vec<Gpu> {
    let mut found: Vec<Gpu> = Vec::new();
    // SAFETY: every buffer is as long as its call is told, and each adapter is closed again.
    unsafe {
        let mut list = [D3DKMT_ADAPTERINFO::default(); 32];
        let mut all = D3DKMT_ENUMADAPTERS2 { NumAdapters: list.len() as u32, pAdapters: list.as_mut_ptr() };
        if D3DKMTEnumAdapters2(&mut all) != 0 {
            return found;
        }
        for a in &list[..all.NumAdapters as usize] {
            let ask = |what, to: *mut std::ffi::c_void, len: usize| {
                let mut q = D3DKMT_QUERYADAPTERINFO { hAdapter: a.hAdapter, Type: what, pPrivateDriverData: to, PrivateDriverDataSize: len as u32 };
                D3DKMTQueryAdapterInfo(&mut q) == 0
            };
            let mut flags = 0u32;
            let mut info = D3DKMT_ADAPTERREGISTRYINFO::default();
            let mut size = D3DKMT_SEGMENTSIZEINFO::default();
            // It can draw, and it's neither software nor a made-up display.
            let real = ask(KMTQAITYPE_ADAPTERTYPE, &raw mut flags as *mut _, 4) && flags & 1 != 0 && flags & (1 << 2 | 1 << 6) == 0;
            let luid = (a.AdapterLuid.LowPart, a.AdapterLuid.HighPart);
            if real && ask(KMTQAITYPE_ADAPTERREGISTRYINFO, &raw mut info as *mut _, size_of_val(&info)) {
                ask(KMTQAITYPE_GETSEGMENTSIZE, &raw mut size as *mut _, size_of_val(&size));
                if let Some(r) = query(luid, D3DKMT_QUERYSTATISTICS_ADAPTER, 0) {
                    let name = narrow(&info.AdapterString).trim().to_string();
                    let c = r.AdapterInformation;
                    found.push(Gpu {
                        short: gpu_short(&name),
                        name,
                        load: 0.0,
                        used: 0.0,
                        total: (size.DedicatedVideoMemorySize as f64 / GB) as f32,
                        luid,
                        segments: c.NbSegments.min(32),
                        engines: vec![0; c.NodeCount.min(64) as usize],
                    });
                }
            }
            D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: a.hAdapter });
        }
    }
    found
}

/// "NVIDIA GeForce RTX 5070 Ti" is "RTX 5070 Ti".
pub fn gpu_short(full: &str) -> String {
    let s = words(full, |w| matches!(w, "nvidia" | "geforce" | "amd" | "ati" | "radeon" | "intel"));
    if s.is_empty() {
        full.to_string()
    } else {
        s
    }
}

/// "AMD Ryzen 7 5700X3D 8-Core Processor" is "Ryzen 7 5700X3D".
fn cpu_short(full: &str) -> String {
    let low = full.to_lowercase();
    let end = [" w/ radeon", " with radeon", "@"].iter().filter_map(|c| low.find(c)).min().unwrap_or(full.len());
    let s = words(full.get(..end).unwrap_or(full), |w| {
        matches!(w, "amd" | "intel" | "core" | "processor" | "cpu" | "gen") || w.ends_with("-core") || (w.ends_with("th") && w[..w.len() - 2].parse::<u32>().is_ok())
    });
    if s.is_empty() {
        full.to_string()
    } else {
        s
    }
}

fn words(full: &str, skip: impl Fn(&str) -> bool) -> String {
    let mut s = full.to_string();
    for mark in ["(R)", "(TM)", "(r)", "(tm)"] {
        s = s.replace(mark, " ");
    }
    s.split_whitespace().filter(|w| !skip(&w.to_lowercase())).collect::<Vec<_>>().join(" ")
}

pub fn cpu_name() -> String {
    let mut b = [0u16; 128];
    let mut len = size_of_val(&b) as u32;
    // SAFETY: the buffer's length is given.
    unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, wide(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0").as_ptr(), wide("ProcessorNameString").as_ptr(), RRF_RT_REG_SZ, null_mut(), b.as_mut_ptr() as *mut _, &mut len);
    }
    cpu_short(narrow(&b).trim())
}

// ---- what's using it ----

pub struct Proc {
    pid: u32,
    name: String,
    /// Percent of the whole CPU since the last look.
    cpu: f32,
    ram: f32,
}

/// The running programs, from one call that lists them all.
#[derive(Default)]
pub struct Procs {
    times: HashMap<u32, i64>,
    at: Option<Instant>,
    pub list: Vec<Proc>,
    /// CPU use needs two looks.
    pub ready: bool,
}

impl Procs {
    pub fn sample(&mut self) {
        let mut buf: Vec<u64> = vec![0; 64 * 1024];
        let mut need = 0;
        // SAFETY: the buffer's length is given; it grows until everything fits.
        while unsafe { NtQuerySystemInformation(5, buf.as_mut_ptr() as *mut _, (buf.len() * 8) as u32, &mut need) } != 0 {
            if buf.len() > 8 << 20 {
                return;
            }
            buf = vec![0; (buf.len() * 2).max(need as usize / 8 + 8192)];
        }
        let now = Instant::now();
        let passed = self.at.replace(now).map(|t| (now - t).as_nanos() as f64 / 100.0);
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
        let mut times = HashMap::new();
        self.list.clear();
        let base = buf.as_ptr() as *const u8;
        let mut at = 0usize;
        loop {
            // SYSTEM_PROCESS_INFORMATION. SAFETY: Windows filled the buffer with these, each saying
            // where the next one starts, and the name's text is inside the buffer too.
            let (next, ram, time, name, pid) = unsafe {
                let p = base.add(at);
                let i64_at = |o: usize| *(p.add(o) as *const i64);
                let len = *(p.add(56) as *const u16) as usize / 2;
                let text = *(p.add(64) as *const *const u16);
                let name = if text.is_null() || len == 0 { "System".to_string() } else { String::from_utf16_lossy(std::slice::from_raw_parts(text, len)) };
                (*(p as *const u32), i64_at(8), i64_at(40) + i64_at(48), name, *(p.add(80) as *const usize) as u32)
            };
            if pid != 0 {
                let cpu = match (self.times.get(&pid), passed) {
                    (Some(b), Some(p)) if time >= *b => (100.0 * (time - b) as f64 / p / cores).min(100.0),
                    _ => 0.0,
                };
                times.insert(pid, time);
                let name = if name.to_lowercase().ends_with(".exe") { name[..name.len() - 4].to_string() } else { name };
                self.list.push(Proc { pid, name, cpu: cpu as f32, ram: (ram as f64 / GB) as f32 });
            }
            if next == 0 {
                break;
            }
            at += next as usize;
        }
        self.times = times;
        self.ready = passed.is_some();
    }

    pub fn by_cpu(&self, n: usize) -> Vec<Row> {
        top(self.list.iter().map(|p| (&p.name[..], p.cpu)), n, 0.05)
    }
    pub fn by_ram(&self, n: usize) -> Vec<Row> {
        top(self.list.iter().map(|p| (&p.name[..], p.ram)), n, 0.0)
    }
    pub fn by_gpu(&self, loads: &HashMap<u32, f32>, n: usize) -> Vec<Row> {
        top(self.list.iter().filter_map(|p| Some((&p.name[..], *loads.get(&p.pid)?))), n, 0.05)
    }
}

/// The biggest, with every process of one name folded into one row.
fn top<'a>(all: impl Iterator<Item = (&'a str, f32)>, n: usize, least: f32) -> Vec<Row> {
    let mut rows: HashMap<String, Row> = HashMap::new();
    for (name, value) in all.filter(|(_, v)| *v > 0.0) {
        let r = rows.entry(name.to_lowercase()).or_insert_with(|| Row { name: name.to_string(), value: 0.0, count: 0 });
        r.value += value;
        r.count += 1;
    }
    let mut rows: Vec<Row> = rows.into_values().filter(|r| r.value >= least).collect();
    rows.sort_by(|a, b| b.value.total_cmp(&a.value).then_with(|| a.name.cmp(&b.name)));
    rows.truncate(n);
    rows
}

/// Each program's use of the GPUs, from the "GPU Engine" counters. Only kept while something needs
/// it: these cost more than everything else here together.
pub struct GpuProcs {
    query: PDH_HQUERY,
    counter: PDH_HCOUNTER,
    buf: Vec<u64>,
    /// For each GPU, each process's load.
    loads: HashMap<(u32, i32), HashMap<u32, f32>>,
}

impl GpuProcs {
    pub fn new() -> Option<GpuProcs> {
        let mut g = GpuProcs { query: null_mut(), counter: null_mut(), buf: Vec::new(), loads: HashMap::new() };
        // SAFETY: the query is closed when this is dropped.
        unsafe {
            if PdhOpenQueryW(null(), 0, &mut g.query) != 0 || PdhAddEnglishCounterW(g.query, wide(r"\GPU Engine(*)\Utilization Percentage").as_ptr(), 0, &mut g.counter) != 0 {
                return None;
            }
            PdhCollectQueryData(g.query);
        }
        Some(g)
    }

    pub fn sample(&mut self) {
        // pid, GPU, and kind of engine
        let mut sums: HashMap<(u32, (u32, i32), String), f32> = HashMap::new();
        // SAFETY: the first call gives the size the second one fills; names point into the buffer.
        unsafe {
            PdhCollectQueryData(self.query);
            let (mut len, mut n) = (0, 0);
            PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_DOUBLE, &mut len, &mut n, null_mut());
            self.buf.resize(len as usize / 8 + 1, 0);
            let items = self.buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
            if len == 0 || PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_DOUBLE, &mut len, &mut n, items) != 0 {
                self.loads.clear();
                return;
            }
            for i in std::slice::from_raw_parts(items, n as usize) {
                let v = i.FmtValue.Anonymous.doubleValue as f32;
                if v > 0.0 {
                    let len = (0..512).take_while(|o| *i.szName.add(*o) != 0).count();
                    let name = String::from_utf16_lossy(std::slice::from_raw_parts(i.szName, len));
                    if let Some(key) = engine(&name) {
                        *sums.entry(key).or_default() += v;
                    }
                }
            }
        }
        self.loads.clear();
        for ((pid, gpu, _), v) in sums {
            let most = self.loads.entry(gpu).or_default().entry(pid).or_default();
            *most = most.max(v.min(100.0));
        }
    }

    pub fn of(&self, gpu: &Gpu) -> HashMap<u32, f32> {
        self.loads.get(&gpu.luid).cloned().unwrap_or_default()
    }
}

impl Drop for GpuProcs {
    fn drop(&mut self) {
        // SAFETY: closing a query closes its counters.
        unsafe {
            PdhCloseQuery(self.query);
        }
    }
}

/// "pid_1234_luid_0x00000000_0x0001BFDB_phys_0_eng_0_engtype_3D"
fn engine(name: &str) -> Option<(u32, (u32, i32), String)> {
    let p: Vec<&str> = name.split('_').collect();
    if p.len() < 5 || p[0] != "pid" || p[2] != "luid" {
        return None;
    }
    let hex = |s: &str| u32::from_str_radix(s.trim_start_matches("0x").trim_start_matches("0X"), 16).ok();
    let kind = name.split_once("engtype_").map_or("", |k| k.1);
    Some((p[1].parse().ok()?, (hex(p[4])?, hex(p[3])? as i32), kind.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_names() {
        for (full, short) in [
            ("AMD Ryzen 7 5700X3D 8-Core Processor", "Ryzen 7 5700X3D"),
            ("Intel(R) Core(TM) i7-9700K CPU @ 3.60GHz", "i7-9700K"),
            ("AMD Ryzen 5 5600G with Radeon Graphics", "Ryzen 5 5600G"),
            ("13th Gen Intel(R) Core(TM) i5-13600K", "i5-13600K"),
            ("AMD Athlon 200GE with Radeon Vega Graphics", "Athlon 200GE"),
        ] {
            assert_eq!(cpu_short(full), short);
        }
        assert_eq!(gpu_short("NVIDIA GeForce RTX 5070 Ti"), "RTX 5070 Ti");
        assert_eq!(gpu_short("Intel(R) Graphics"), "Graphics");
        assert_eq!(gpu_short("AMD Radeon"), "AMD Radeon");
    }

    #[test]
    fn engine_names() {
        assert_eq!(engine("pid_1234_luid_0x00000000_0x0001BFDB_phys_0_eng_0_engtype_3D"), Some((1234, (0x1BFDB, 0), "3D".into())));
        assert_eq!(engine("whatever"), None);
    }

    #[test]
    fn rows_fold_by_name() {
        let rows = top([("a", 1.0), ("b", 5.0), ("A", 2.0), ("c", 0.01)].into_iter(), 8, 0.05);
        assert_eq!(rows.iter().map(|r| (r.name.as_str(), r.value, r.count)).collect::<Vec<_>>(), [("b", 5.0, 1), ("a", 3.0, 2)]);
    }

    /// Real numbers from this PC, whatever they are, make sense.
    #[test]
    fn this_pc() {
        let mut s = Stats::default();
        s.sample(true);
        std::thread::sleep(std::time::Duration::from_millis(300));
        s.sample(true);
        assert!(!s.cores.is_empty() && s.cores.iter().all(|c| (0.0..=100.0).contains(c)));
        assert!(s.total > 0.5 && s.used > 0.0 && s.used < s.total);
        for g in &s.gpus {
            println!("{} | {} | {:.1}% | {:.2}/{:.2} GB | {} engines", g.name, g.short, g.load, g.used, g.total, g.engines.len());
        }
        let mut p = Procs::default();
        p.sample();
        std::thread::sleep(std::time::Duration::from_millis(300));
        p.sample();
        assert!(p.ready && p.list.len() > 10);
        assert!(p.by_ram(8).len() == 8);
        println!("{:?}", p.by_cpu(4));
        println!("{:?}", p.by_ram(4));
    }
}
