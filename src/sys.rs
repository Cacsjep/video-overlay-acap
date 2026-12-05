//! What the system tells about load: CPU time per thread of this process, CPU of the whole device,
//! memory of this process, and temperatures where a file gives one. Linux only; elsewhere empty.

use std::collections::HashMap;

/// Clock ticks per second of /proc (USER_HZ), 100 on every Linux the cameras run.
const TICKS: f64 = 100.0;

#[derive(Default)]
pub struct Cpu {
    threads: HashMap<u32, (String, u64)>,
    total: u64,
    idle: u64,
}

pub struct Load {
    /// Percent of one core, by thread name (threads of one name are added up).
    pub threads: Vec<(String, f64)>,
    /// Percent of one core, the whole process.
    pub process: f64,
    /// Percent of all cores of the device that were busy.
    pub system: f64,
}

impl Cpu {
    /// The load since the last call, `seconds` ago. The first call only takes the starting point.
    pub fn sample(&mut self, seconds: f64) -> Load {
        let mut now = HashMap::new();
        if let Ok(tasks) = std::fs::read_dir("/proc/self/task") {
            for task in tasks.flatten() {
                let Ok(tid) = task.file_name().to_string_lossy().parse::<u32>() else { continue };
                let Ok(stat) = std::fs::read_to_string(task.path().join("stat")) else { continue };
                // "tid (name) state ..." and the name may hold spaces and brackets: cut at the last ")".
                let (Some(open), Some(close)) = (stat.find('('), stat.rfind(')')) else { continue };
                let fields: Vec<&str> = stat[close + 1..].split_whitespace().collect();
                // After the name: state is field 0, utime is 11, stime is 12.
                let ticks = |i: usize| fields.get(i).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
                now.insert(tid, (stat[open + 1..close].to_string(), ticks(11) + ticks(12)));
            }
        }
        let mut by_name: HashMap<String, f64> = HashMap::new();
        let mut process = 0.0;
        for (tid, (name, ticks)) in &now {
            let before = self.threads.get(tid).map(|(_, t)| *t).unwrap_or(*ticks);
            let percent = ticks.saturating_sub(before) as f64 / TICKS / seconds.max(0.001) * 100.0;
            process += percent;
            *by_name.entry(name.clone()).or_default() += percent;
        }
        self.threads = now;
        let (mut total, mut idle) = (0u64, 0u64);
        if let Ok(stat) = std::fs::read_to_string("/proc/stat") {
            if let Some(line) = stat.lines().next() {
                let values: Vec<u64> = line.split_whitespace().skip(1).filter_map(|v| v.parse().ok()).collect();
                total = values.iter().sum();
                // idle and iowait
                idle = values.get(3).copied().unwrap_or(0) + values.get(4).copied().unwrap_or(0);
            }
        }
        let (d_total, d_idle) = (total.saturating_sub(self.total), idle.saturating_sub(self.idle));
        let system = if self.total == 0 || d_total == 0 { 0.0 } else { (d_total - d_idle.min(d_total)) as f64 / d_total as f64 * 100.0 };
        self.total = total;
        self.idle = idle;
        let mut threads: Vec<(String, f64)> = by_name.into_iter().collect();
        threads.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        Load { threads, process, system }
    }
}

/// Memory this process holds right now (resident set), in megabytes.
pub fn memory_mb() -> f64 {
    let Ok(status) = std::fs::read_to_string("/proc/self/status") else { return 0.0 };
    status
        .lines()
        .find(|l| l.starts_with("VmRSS:"))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|kb| kb.parse::<f64>().ok())
        .map(|kb| kb / 1024.0)
        .unwrap_or(0.0)
}

/// Number of processor cores.
pub fn cores() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1)
}

/// The files that give a temperature in thousandths of a degree, with a name for each.
pub fn temperature_sources() -> Vec<(String, String)> {
    let mut sources = Vec::new();
    for (dir, value, label) in [("/sys/class/thermal", "temp", "type"), ("/sys/class/hwmon", "temp1_input", "name")] {
        let Ok(entries) = std::fs::read_dir(dir) else { continue };
        let mut paths: Vec<_> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for path in paths {
            let file = path.join(value);
            if read_temperature(&file.to_string_lossy()).is_none() {
                continue;
            }
            let name = std::fs::read_to_string(path.join(label)).map(|s| s.trim().to_string()).unwrap_or_default();
            let short = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            sources.push((if name.is_empty() { short } else { name }, file.to_string_lossy().into_owned()));
        }
    }
    sources
}

pub fn read_temperature(file: &str) -> Option<f64> {
    let value: f64 = std::fs::read_to_string(file).ok()?.trim().parse().ok()?;
    // Thousandths of a degree is the rule; a few drivers give whole degrees.
    let degrees = if value.abs() > 1000.0 { value / 1000.0 } else { value };
    (-50.0..200.0).contains(&degrees).then_some(degrees)
}

/// The hottest readable temperature, in degrees Celsius.
pub fn temperature(sources: &[(String, String)]) -> Option<f64> {
    sources.iter().filter_map(|(_, file)| read_temperature(file)).reduce(f64::max)
}

/// The space of the file system a folder is on: (bytes a program may still write, bytes in all).
pub fn space(folder: &std::path::Path) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    // struct statvfs of bits/statvfs.h on a 64-bit Linux, where every field up to f_namemax is
    // 64 bits wide. The space after it is larger than the C structure's rest, to be safe.
    #[repr(C)]
    struct StatVfs {
        f_bsize: u64,
        f_frsize: u64,
        f_blocks: u64,
        f_bfree: u64,
        f_bavail: u64,
        f_files: u64,
        f_ffree: u64,
        f_favail: u64,
        f_fsid: u64,
        f_flag: u64,
        f_namemax: u64,
        rest: [u64; 8],
    }
    extern "C" {
        // sys/statvfs.h, part of libc.
        fn statvfs(file: *const std::ffi::c_char, buf: *mut StatVfs) -> std::ffi::c_int;
    }
    let path = std::ffi::CString::new(folder.as_os_str().as_bytes()).ok()?;
    let mut s = std::mem::MaybeUninit::<StatVfs>::zeroed();
    if unsafe { statvfs(path.as_ptr(), s.as_mut_ptr()) } != 0 {
        return None;
    }
    let s = unsafe { s.assume_init() };
    Some((s.f_bavail.saturating_mul(s.f_frsize), s.f_blocks.saturating_mul(s.f_frsize)))
}
