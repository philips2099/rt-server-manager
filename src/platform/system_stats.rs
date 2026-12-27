//! 系统负载采样：CPU 使用率、内存占用与网络吞吐，仅用于控制中心的波形图。
//!
//! 采样全部基于系统计数器差分：CPU 用 `GetSystemTimes`，内存用
//! `GlobalMemoryStatusEx`，网络用 `GetIfTable` 的收发字节累计值。

use std::time::Instant;

use windows_sys::Win32::Foundation::FILETIME;
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetIfTable, MIB_IF_TYPE_LOOPBACK, MIB_IFTABLE,
};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::GetSystemTimes;

/// 波形图保留的采样点数（1 秒一个点，约 3 分钟）。
pub const HISTORY: usize = 180;

/// 一次采样的结果，比例均为 0.0 - 1.0。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MonitorSample {
    pub cpu: f32,
    pub memory: f32,
    /// 入站 + 出站字节速率（字节/秒）。
    pub net_bytes: f64,
}

/// 有状态的采样器：CPU 与网络需要与上一次结果做差分。
pub struct StatsSampler {
    previous_cpu: Option<(u64, u64)>,
    previous_net: Option<(u64, Instant)>,
}

impl StatsSampler {
    pub fn new() -> Self {
        Self {
            previous_cpu: None,
            previous_net: None,
        }
    }

    /// 采集一次；首次调用没有历史差分，CPU 与网络速率为 0。
    pub fn sample(&mut self) -> MonitorSample {
        MonitorSample {
            cpu: self.cpu_usage(),
            memory: memory_usage(),
            net_bytes: self.net_rate(),
        }
    }

    fn cpu_usage(&mut self) -> f32 {
        let Some((total, idle)) = system_times() else {
            return 0.0;
        };
        let usage = match self.previous_cpu {
            Some((previous_total, previous_idle)) if total > previous_total => {
                let total_delta = (total - previous_total) as f64;
                let idle_delta = idle.saturating_sub(previous_idle) as f64;
                ((total_delta - idle_delta) / total_delta).clamp(0.0, 1.0) as f32
            }
            _ => 0.0,
        };
        self.previous_cpu = Some((total, idle));
        usage
    }

    fn net_rate(&mut self) -> f64 {
        let now = Instant::now();
        let Some(total) = net_octets() else {
            return 0.0;
        };
        let rate = match self.previous_net {
            Some((previous, sampled_at)) => {
                let elapsed = now.duration_since(sampled_at).as_secs_f64();
                if elapsed > 0.0 && total >= previous {
                    (total - previous) as f64 / elapsed
                } else {
                    0.0
                }
            }
            None => 0.0,
        };
        self.previous_net = Some((total, now));
        rate
    }
}

impl Default for StatsSampler {
    fn default() -> Self {
        Self::new()
    }
}

impl MonitorSample {
    /// 波形图使用的归一化数值，网络按样本峰值缩放，避免流量小时贴底。
    pub fn normalized_net(&self, peak: f64) -> f32 {
        if peak <= 0.0 {
            return 0.0;
        }
        (self.net_bytes / peak).clamp(0.0, 1.0) as f32
    }
}

/// “23%”形式的百分比文本。
pub fn format_percent(value: f32) -> String {
    format!("{:.0}%", (value * 100.0).clamp(0.0, 100.0))
}

/// “1.5 KB/s”形式的速率文本。
pub fn format_rate(bytes: f64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let bytes = bytes.max(0.0);
    if bytes < KB {
        format!("{bytes:.0} B/s")
    } else if bytes < MB {
        format!("{:.1} KB/s", bytes / KB)
    } else if bytes < GB {
        format!("{:.1} MB/s", bytes / MB)
    } else {
        format!("{:.2} GB/s", bytes / GB)
    }
}

fn filetime_to_u64(time: &FILETIME) -> u64 {
    ((time.dwHighDateTime as u64) << 32) | time.dwLowDateTime as u64
}

/// 返回（总时间, 空闲时间）。内核时间包含空闲时间，因此总时间为内核 + 用户。
fn system_times() -> Option<(u64, u64)> {
    let mut idle = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
        return None;
    }
    Some((
        filetime_to_u64(&kernel) + filetime_to_u64(&user),
        filetime_to_u64(&idle),
    ))
}

fn memory_usage() -> f32 {
    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    if unsafe { GlobalMemoryStatusEx(&mut status) } == 0 {
        return 0.0;
    }
    (status.dwMemoryLoad as f32 / 100.0).clamp(0.0, 1.0)
}

/// 所有非回环网卡的收发字节累计值。
fn net_octets() -> Option<u64> {
    let mut size: u32 = 0;
    unsafe {
        GetIfTable(std::ptr::null_mut(), &mut size, 0);
    }
    if size == 0 {
        return None;
    }
    // 用 u32 缓冲保证与 MIB_IFTABLE 的对齐一致。
    let mut buffer: Vec<u32> = vec![0; size as usize / 4 + 1];
    let status = unsafe { GetIfTable(buffer.as_mut_ptr() as *mut MIB_IFTABLE, &mut size, 0) };
    if status != 0 {
        return None;
    }
    let table = unsafe { &*(buffer.as_ptr() as *const MIB_IFTABLE) };
    let rows = table.table.as_ptr();
    let mut total = 0u64;
    for index in 0..table.dwNumEntries as usize {
        let row = unsafe { &*rows.add(index) };
        if row.dwType == MIB_IF_TYPE_LOOPBACK {
            continue;
        }
        total += u64::from(row.dwInOctets) + u64::from(row.dwOutOctets);
    }
    Some(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_sample_has_no_rate() {
        let mut sampler = StatsSampler::new();
        let sample = sampler.sample();
        assert!(sample.cpu >= 0.0 && sample.cpu <= 1.0);
        assert!(sample.memory >= 0.0 && sample.memory <= 1.0);
        assert!(sample.net_bytes >= 0.0);
    }

    #[test]
    fn second_sample_reports_cpu_usage_in_range() {
        let mut sampler = StatsSampler::new();
        let _ = sampler.sample();
        std::thread::sleep(std::time::Duration::from_millis(50));
        let sample = sampler.sample();
        assert!((0.0..=1.0).contains(&sample.cpu));
        assert!(sample.net_bytes >= 0.0);
    }

    #[test]
    fn percent_and_rate_formatting() {
        assert_eq!(format_percent(0.234), "23%");
        assert_eq!(format_percent(1.5), "100%");
        assert_eq!(format_rate(0.0), "0 B/s");
        assert_eq!(format_rate(1536.0), "1.5 KB/s");
        assert_eq!(format_rate(2.5 * 1024.0 * 1024.0), "2.5 MB/s");
    }

    #[test]
    fn net_is_scaled_by_peak() {
        let sample = MonitorSample {
            net_bytes: 5.0,
            ..MonitorSample::default()
        };
        assert!((sample.normalized_net(10.0) - 0.5).abs() < f32::EPSILON);
        assert_eq!(sample.normalized_net(0.0), 0.0);
        assert_eq!(sample.normalized_net(2.0), 1.0);
    }
}
