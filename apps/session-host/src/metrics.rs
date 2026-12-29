use crate::ssh::Transport;
use protocol::{
    SessionId,
    metrics::{Disk, Net, Sample},
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Instant,
};

const LINUX_PROBE: &str = r#"LC_ALL=C sh -c '
echo "@H $(hostname 2>/dev/null || uname -n)"
echo "@U $(uname -srm 2>/dev/null)"
echo "@P $(cat /proc/uptime 2>/dev/null)"
echo "@L $(cat /proc/loadavg 2>/dev/null)"
echo "@C $(head -n1 /proc/stat 2>/dev/null)"
echo "@N $(nproc 2>/dev/null || grep -c ^processor /proc/cpuinfo 2>/dev/null || echo 1)"
awk "/^(MemTotal|MemAvailable|MemFree|Buffers|Cached|SwapTotal|SwapFree):/{print \"@M \" \$1 \" \" \$2}" /proc/meminfo 2>/dev/null
df -Pk 2>/dev/null | awk "NR>1 && \$1 ~ /^\\//{print \"@D \" \$6 \" \" \$2 \" \" \$3}" | head -n 6
awk "NR>2 && \$1 !~ /^lo:/{gsub(/:/,\"\",\$1); print \"@I \" \$1 \" \" \$2 \" \" \$10}" /proc/net/dev 2>/dev/null | head -n 6
'"#;

#[derive(Default)]
pub struct State {
    prev_cpu: HashMap<SessionId, (u64, u64)>,
    prev_net: HashMap<SessionId, (u64, u64, Instant)>,
}

impl State {
    pub fn remove(&mut self, id: SessionId) {
        self.prev_cpu.remove(&id);
        self.prev_net.remove(&id);
    }
}

fn parse_cpu_line(line: &str) -> Option<(u64, u64)> {
    let nums: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .filter_map(|s| s.parse::<u64>().ok())
        .collect();
    if nums.len() < 4 {
        return None;
    }
    let idle = nums[3] + nums.get(4).copied().unwrap_or(0);
    let total: u64 = nums.iter().copied().sum();
    Some((total, idle))
}

pub fn parse_linux_probe(
    raw: &str,
    prev_cpu: Option<(u64, u64)>,
    prev_net: Option<(u64, u64, f64)>,
) -> Result<(Sample, Option<(u64, u64)>, (u64, u64)), String> {
    let mut hostname = String::new();
    let mut kernel = String::new();
    let mut uptime_secs = 0u64;
    let mut cores = 1u16;
    let mut load = [0.0f32; 3];
    let mut cur_cpu = None;
    let mut mem_total_kb = 0u64;
    let mut mem_avail_kb = None;
    let mut mem_free_kb = 0u64;
    let mut buffers_kb = 0u64;
    let mut cached_kb = 0u64;
    let mut swap_total_kb = 0u64;
    let mut swap_free_kb = 0u64;
    let mut disks = Vec::new();
    let mut net = Vec::new();

    for line in raw.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("@H ") {
            hostname = rest.trim().to_owned();
        } else if let Some(rest) = line.strip_prefix("@U ") {
            kernel = rest.trim().to_owned();
        } else if let Some(rest) = line.strip_prefix("@P ") {
            uptime_secs = rest
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<f64>().ok())
                .unwrap_or(0.0) as u64;
        } else if let Some(rest) = line.strip_prefix("@L ") {
            let mut it = rest
                .split_whitespace()
                .filter_map(|s| s.parse::<f32>().ok());
            load = [
                it.next().unwrap_or(0.0),
                it.next().unwrap_or(0.0),
                it.next().unwrap_or(0.0),
            ];
        } else if let Some(rest) = line.strip_prefix("@C ") {
            cur_cpu = parse_cpu_line(rest);
        } else if let Some(rest) = line.strip_prefix("@N ") {
            cores = rest.trim().parse::<u16>().unwrap_or(1).max(1);
        } else if let Some(rest) = line.strip_prefix("@M ") {
            let mut it = rest.split_whitespace();
            if let (Some(k), Some(v)) = (it.next(), it.next().and_then(|s| s.parse::<u64>().ok())) {
                match k.trim_end_matches(':') {
                    "MemTotal" => mem_total_kb = v,
                    "MemAvailable" => mem_avail_kb = Some(v),
                    "MemFree" => mem_free_kb = v,
                    "Buffers" => buffers_kb = v,
                    "Cached" => cached_kb = v,
                    "SwapTotal" => swap_total_kb = v,
                    "SwapFree" => swap_free_kb = v,
                    _ => {}
                }
            }
        } else if let Some(rest) = line.strip_prefix("@D ") {
            let mut it = rest.split_whitespace();
            if let (Some(mount), Some(total_kb), Some(used_kb)) = (
                it.next(),
                it.next().and_then(|s| s.parse::<u64>().ok()),
                it.next().and_then(|s| s.parse::<u64>().ok()),
            ) {
                if total_kb > 0 {
                    disks.push(Disk {
                        mount: mount.to_owned(),
                        total_bytes: total_kb.saturating_mul(1024),
                        used_bytes: used_kb.saturating_mul(1024),
                    });
                }
            }
        } else if let Some(rest) = line.strip_prefix("@I ") {
            let mut it = rest.split_whitespace();
            if let (Some(iface), Some(rx), Some(tx)) = (
                it.next(),
                it.next().and_then(|s| s.parse::<u64>().ok()),
                it.next().and_then(|s| s.parse::<u64>().ok()),
            ) {
                net.push(Net {
                    iface: iface.to_owned(),
                    rx_bytes: rx,
                    tx_bytes: tx,
                });
            }
        }
    }

    if hostname.is_empty() && mem_total_kb == 0 && cur_cpu.is_none() {
        return Err(
            "远端主机未返回标准 Linux /proc 监控数据（可能为非 Linux 或受限环境）。".into(),
        );
    }

    let cpu_pct = match (prev_cpu, cur_cpu) {
        (Some((pt, pi)), Some((ct, ci))) if ct > pt => {
            let dt = (ct - pt) as f64;
            let di = ci.saturating_sub(pi) as f64;
            (((dt - di) / dt) * 100.0).clamp(0.0, 100.0) as f32
        }
        _ => ((load[0] / f32::from(cores)) * 100.0).clamp(0.0, 100.0),
    };

    let avail_kb = mem_avail_kb.unwrap_or_else(|| mem_free_kb + buffers_kb + cached_kb);
    let mem_used_kb = mem_total_kb.saturating_sub(avail_kb);
    let swap_used_kb = swap_total_kb.saturating_sub(swap_free_kb);

    let total_rx: u64 = net.iter().map(|n| n.rx_bytes).sum();
    let total_tx: u64 = net.iter().map(|n| n.tx_bytes).sum();
    let (rx_bps, tx_bps) = match prev_net {
        Some((prx, ptx, elapsed)) if elapsed > 0.1 => (
            (total_rx.saturating_sub(prx) as f64 / elapsed) as u64,
            (total_tx.saturating_sub(ptx) as f64 / elapsed) as u64,
        ),
        _ => (0, 0),
    };

    Ok((
        Sample {
            hostname: if hostname.is_empty() {
                "remote".into()
            } else {
                hostname
            },
            kernel,
            uptime_secs,
            cores,
            load,
            cpu_pct,
            mem_total: mem_total_kb.saturating_mul(1024),
            mem_used: mem_used_kb.saturating_mul(1024),
            swap_total: swap_total_kb.saturating_mul(1024),
            swap_used: swap_used_kb.saturating_mul(1024),
            disks,
            net,
            rx_bps,
            tx_bps,
        },
        cur_cpu,
        (total_rx, total_tx),
    ))
}

pub async fn collect_ssh(
    id: SessionId,
    transport: Transport,
    state: Arc<Mutex<State>>,
) -> Result<Sample, String> {
    let raw = transport.exec_capture(LINUX_PROBE, 64 * 1024).await?;
    let now = Instant::now();
    let (prev_cpu, prev_net) = {
        let guard = state.lock().unwrap();
        let cpu = guard.prev_cpu.get(&id).copied();
        let net = guard
            .prev_net
            .get(&id)
            .map(|&(rx, tx, t)| (rx, tx, now.saturating_duration_since(t).as_secs_f64()));
        (cpu, net)
    };
    let (sample, cur_cpu, (rx, tx)) = parse_linux_probe(&raw, prev_cpu, prev_net)?;
    let mut guard = state.lock().unwrap();
    if let Some(cpu) = cur_cpu {
        guard.prev_cpu.insert(id, cpu);
    }
    guard.prev_net.insert(id, (rx, tx, now));
    Ok(sample)
}

#[repr(C)]
struct FileTime {
    low: u32,
    high: u32,
}

impl FileTime {
    fn as_u64(&self) -> u64 {
        ((self.high as u64) << 32) | (self.low as u64)
    }
}

#[repr(C)]
struct MemoryStatusEx {
    dw_length: u32,
    dw_memory_load: u32,
    ull_total_phys: u64,
    ull_avail_phys: u64,
    ull_total_page_file: u64,
    ull_avail_page_file: u64,
    ull_total_virtual: u64,
    ull_avail_virtual: u64,
    ull_avail_extended_virtual: u64,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetSystemTimes(idle: *mut FileTime, kernel: *mut FileTime, user: *mut FileTime) -> i32;
    fn GlobalMemoryStatusEx(buf: *mut MemoryStatusEx) -> i32;
    fn GetTickCount64() -> u64;
    fn GetLogicalDrives() -> u32;
    fn GetDriveTypeW(root: *const u16) -> u32;
    fn GetDiskFreeSpaceExW(
        dir: *const u16,
        free_avail: *mut u64,
        total_bytes: *mut u64,
        total_free: *mut u64,
    ) -> i32;
}

pub fn collect_local(id: SessionId, state: Arc<Mutex<State>>) -> Result<Sample, String> {
    let mut idle = FileTime { low: 0, high: 0 };
    let mut kernel = FileTime { low: 0, high: 0 };
    let mut user = FileTime { low: 0, high: 0 };
    let cur_cpu = unsafe {
        if GetSystemTimes(&mut idle, &mut kernel, &mut user) != 0 {
            let total = kernel.as_u64().saturating_add(user.as_u64());
            Some((total, idle.as_u64()))
        } else {
            None
        }
    };
    let prev_cpu = {
        let mut guard = state.lock().unwrap();
        let prev = guard.prev_cpu.get(&id).copied();
        if let Some(c) = cur_cpu {
            guard.prev_cpu.insert(id, c);
        }
        prev
    };
    let cpu_pct = match (prev_cpu, cur_cpu) {
        (Some((pt, pi)), Some((ct, ci))) if ct > pt => {
            let dt = (ct - pt) as f64;
            let di = ci.saturating_sub(pi) as f64;
            (((dt - di) / dt) * 100.0).clamp(0.0, 100.0) as f32
        }
        _ => 0.0,
    };

    let mut mem = MemoryStatusEx {
        dw_length: std::mem::size_of::<MemoryStatusEx>() as u32,
        dw_memory_load: 0,
        ull_total_phys: 0,
        ull_avail_phys: 0,
        ull_total_page_file: 0,
        ull_avail_page_file: 0,
        ull_total_virtual: 0,
        ull_avail_virtual: 0,
        ull_avail_extended_virtual: 0,
    };
    unsafe {
        GlobalMemoryStatusEx(&mut mem);
    }
    let mem_total = mem.ull_total_phys;
    let mem_used = mem.ull_total_phys.saturating_sub(mem.ull_avail_phys);
    let swap_total = mem.ull_total_page_file.saturating_sub(mem.ull_total_phys);
    let swap_used = mem
        .ull_total_page_file
        .saturating_sub(mem.ull_avail_page_file)
        .saturating_sub(mem_used);

    let mut disks = Vec::new();
    let mask = unsafe { GetLogicalDrives() };
    for bit in 0..26u32 {
        if mask & (1 << bit) == 0 {
            continue;
        }
        let letter = (b'A' + bit as u8) as char;
        let root: Vec<u16> = format!("{letter}:\\\0").encode_utf16().collect();
        // DRIVE_FIXED == 3
        if unsafe { GetDriveTypeW(root.as_ptr()) } != 3 {
            continue;
        }
        let mut avail = 0u64;
        let mut total = 0u64;
        let mut free = 0u64;
        if unsafe { GetDiskFreeSpaceExW(root.as_ptr(), &mut avail, &mut total, &mut free) } != 0
            && total > 0
        {
            disks.push(Disk {
                mount: format!("{letter}:\\"),
                total_bytes: total,
                used_bytes: total.saturating_sub(free),
            });
            if disks.len() >= 6 {
                break;
            }
        }
    }

    let cores = std::thread::available_parallelism()
        .map(|n| n.get() as u16)
        .unwrap_or(1);
    let uptime_secs = unsafe { GetTickCount64() } / 1000;

    Ok(Sample {
        hostname: "本机 Windows".into(),
        kernel: format!("Windows · {cores} 逻辑核心"),
        uptime_secs,
        cores,
        load: [0.0, 0.0, 0.0],
        cpu_pct,
        mem_total,
        mem_used,
        swap_total,
        swap_used,
        disks,
        net: vec![],
        rx_bps: 0,
        tx_bps: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_linux_proc_probe_and_computes_cpu_and_net_deltas() {
        let raw = "\
@H prod-node-01
@U Linux 6.6.0-amd64 x86_64
@P 123456.78 99999.00
@L 0.80 0.65 0.50 1/210 4242
@C cpu  200 0 100 700 0 0 0 0 0 0
@N 4
@M MemTotal: 16384000
@M MemAvailable: 4096000
@M SwapTotal: 2048000
@M SwapFree: 1536000
@D / 104857600 41943040
@I eth0 10485760 5242880
";
        let (sample, cpu, net) =
            parse_linux_probe(raw, Some((500, 400)), Some((8_388_608, 4_194_304, 2.0))).unwrap();
        assert_eq!(sample.hostname, "prod-node-01");
        assert_eq!(sample.cores, 4);
        assert_eq!(sample.uptime_secs, 123_456);
        // delta total = 500, delta idle = 300 -> active = 200 / 500 = 40%
        assert!((sample.cpu_pct - 40.0).abs() < 0.01);
        assert_eq!(cpu, Some((1000, 700)));
        assert!((sample.mem_pct() - 75.0).abs() < 0.01);
        assert_eq!(sample.disks.len(), 1);
        assert_eq!(sample.disks[0].mount, "/");
        assert_eq!(net, (10_485_760, 5_242_880));
        assert_eq!(sample.rx_bps, 1_048_576);
        assert_eq!(sample.tx_bps, 524_288);
    }

    #[test]
    fn collects_local_windows_metrics_without_spawning_shells() {
        let state = Arc::new(Mutex::new(State::default()));
        let sample = collect_local(1, state).unwrap();
        assert!(sample.cores >= 1);
        assert!(sample.mem_total > 0);
        assert!(!sample.disks.is_empty());
    }
}
