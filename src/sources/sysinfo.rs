//! CPU load and RAM use, read straight from `/proc`. No child processes.

use std::time::Duration;

use calloop::channel::SyncSender;

use crate::model::Sys;
use crate::sources::{Event, thread};

/// Seconds between readings. The bar only repaints when the shown numbers move.
const EVERY: u64 = 2;

/// Busy and total jiffies from the aggregate `cpu ` line of `/proc/stat`.
pub fn parse_cpu(stat: &str) -> Option<(u64, u64)> {
    let line = stat.lines().find(|l| l.starts_with("cpu "))?;
    let v: Vec<u64> = line.split_whitespace().skip(1).filter_map(|n| n.parse().ok()).collect();
    if v.len() < 5 {
        return None;
    }
    let idle = v[3] + v[4];
    let total: u64 = v.iter().take(8).sum();
    Some((total.saturating_sub(idle), total))
}

/// CPU percent between two readings.
pub fn cpu_percent(prev: (u64, u64), now: (u64, u64)) -> u32 {
    let total = now.1.saturating_sub(prev.1);
    if total == 0 {
        return 0;
    }
    ((now.0.saturating_sub(prev.0)) * 100 / total).min(100) as u32
}

/// Used RAM in tenths of a GiB (`MemTotal - MemAvailable`) from `/proc/meminfo`.
pub fn parse_ram(meminfo: &str) -> Option<u32> {
    let kib = |key: &str| -> Option<u64> {
        meminfo
            .lines()
            .find(|l| l.starts_with(key))?
            .split_whitespace()
            .nth(1)?
            .parse()
            .ok()
    };
    let used = kib("MemTotal:")?.checked_sub(kib("MemAvailable:")?)?;
    Some((used * 10 / (1024 * 1024)) as u32)
}

pub fn spawn(tx: SyncSender<Event>) {
    thread("sysinfo", move || {
        let mut prev = std::fs::read_to_string("/proc/stat").ok().and_then(|s| parse_cpu(&s));
        loop {
            std::thread::sleep(Duration::from_secs(EVERY));
            let now = std::fs::read_to_string("/proc/stat").ok().and_then(|s| parse_cpu(&s));
            let cpu = match (prev, now) {
                (Some(p), Some(n)) => cpu_percent(p, n),
                _ => 0,
            };
            prev = now;
            let ram = std::fs::read_to_string("/proc/meminfo")
                .ok()
                .and_then(|s| parse_ram(&s))
                .unwrap_or(0);
            if tx.send(Event::Sys(Sys { cpu, ram_tenths_gib: ram })).is_err() {
                return;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_is_the_busy_share_between_two_readings() {
        let a = parse_cpu("cpu  100 0 100 700 100 0 0 0\n").unwrap();
        let b = parse_cpu("cpu  200 0 200 750 250 0 0 0\n").unwrap();
        // busy +200, total +400
        assert_eq!(cpu_percent(a, b), 50);
        assert_eq!(cpu_percent(a, a), 0);
    }

    #[test]
    fn ram_is_total_minus_available_in_tenths_of_a_gib() {
        let m = "MemTotal:       16777216 kB\nMemFree: 1 kB\nMemAvailable:   12582912 kB\n";
        assert_eq!(parse_ram(m), Some(40));
    }
}
