//! Read-only device details for Settings: board, CPU, memory, disk, LAN, Wi-Fi and the share of
//! CPU and memory that Cantina's own services use.
//!
//! Values come from `/proc`, `/sys` and `statvfs("/")`; IP addresses from `getifaddrs`; the Wi-Fi
//! network name and signal from `nmcli`. A value the Pi cannot provide is `None`.
//!
//! CPU use is the change in the kernel's counters over [`CPU_WINDOW`]. A service's CPU is
//! `usage_usec` in its cgroup's `cpu.stat`; its memory is the `Pss` of its processes (shared pages
//! split between their users), because the Pi kernel boots with `cgroup_disable=memory`.

use std::fs;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use nix::ifaddrs::getifaddrs;
use nix::sys::statvfs::statvfs;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio::process::Command;

pub(crate) const LAN: &str = "eth0";
pub(crate) const WIFI: &str = "wlan0";
const NMCLI_TIMEOUT: Duration = Duration::from_secs(2);
// ponytail: each read waits this long to measure CPU; keep the last counters between reads if
// Live polling ever needs a faster answer.
const CPU_WINDOW: Duration = Duration::from_millis(250);
/// The systemd units that make up Cantina, in the order Settings lists them.
const UNITS: [&str; 5] = [
    "cantina",
    "shairport-sync",
    "nqptp",
    "pipewire",
    "wireplumber",
];

/// Names of the schemas below that the `OpenAPI` document must list every field of.
pub const VIEW_SCHEMAS: [&str; 7] = [
    "DeviceView",
    "BoardView",
    "CpuView",
    "MemoryView",
    "DiskView",
    "NetworkView",
    "ServiceView",
];

/// Payload of `GET /api/settings/device`. Sizes are in bytes.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DeviceView {
    pub board: BoardView,
    pub cpu: CpuView,
    pub memory: MemoryView,
    pub disk: Option<DiskView>,
    /// `null` when `eth0` does not exist.
    pub lan: Option<NetworkView>,
    /// `null` when `wlan0` does not exist.
    pub wifi: Option<NetworkView>,
    /// Cantina's services that are running, in a fixed order.
    pub services: Vec<ServiceView>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BoardView {
    pub model: Option<String>,
    pub os: Option<String>,
    pub uptime_seconds: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CpuView {
    pub model: Option<String>,
    pub cores: Option<u32>,
    /// Load average over 1, 5 and 15 minutes.
    pub load: Option<[f64; 3]>,
    pub temperature_c: Option<f64>,
    /// Share of all cores in use, 0 to 100, over a quarter of a second.
    pub usage_percent: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MemoryView {
    pub total_bytes: Option<u64>,
    /// Total minus available, as `free` counts it.
    pub used_bytes: Option<u64>,
    pub available_bytes: Option<u64>,
    pub zram_total_bytes: Option<u64>,
    pub zram_used_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DiskView {
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub free_bytes: u64,
}

/// One network interface. `ssid` and `signal_percent` are only ever set for Wi-Fi.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct NetworkView {
    pub connected: bool,
    pub ipv4: Vec<String>,
    pub ipv6: Vec<String>,
    pub mac: Option<String>,
    pub speed_mbps: Option<u32>,
    pub ssid: Option<String>,
    pub signal_percent: Option<u8>,
}

/// One systemd unit of Cantina.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ServiceView {
    /// The unit name without `.service`, such as `shairport-sync`.
    pub unit: String,
    /// Share of all cores the unit uses, 0 to 100, over the same window as `CpuView.usage_percent`.
    pub cpu_percent: Option<f64>,
    /// Proportional set size summed over the unit's processes: shared pages are split between
    /// the processes that map them. `null` when a process of the unit cannot be read.
    pub memory_bytes: Option<u64>,
}

/// Fixed values for mock mode, so the screen can be built and tested off the Pi.
#[must_use]
pub fn sample() -> DeviceView {
    DeviceView {
        board: BoardView {
            model: Some("Raspberry Pi 3 Model B Rev 1.2".into()),
            os: Some("Debian GNU/Linux 13 (trixie)".into()),
            uptime_seconds: Some(3 * 86_400 + 4 * 3_600 + 1_800),
        },
        cpu: CpuView {
            model: Some("Cortex-A53".into()),
            cores: Some(4),
            load: Some([0.52, 0.58, 0.59]),
            temperature_c: Some(48.3),
            usage_percent: Some(13.0),
        },
        memory: MemoryView {
            total_bytes: Some(948_304 * 1024),
            used_bytes: Some(310_000 * 1024),
            available_bytes: Some(638_304 * 1024),
            zram_total_bytes: Some(474_152 * 1024),
            zram_used_bytes: Some(12_000 * 1024),
        },
        disk: Some(DiskView {
            total_bytes: 29_000_000_000,
            used_bytes: 4_200_000_000,
            free_bytes: 24_100_000_000,
        }),
        lan: Some(NetworkView {
            connected: true,
            ipv4: vec!["192.168.1.20".into()],
            ipv6: vec!["fe80::1234:5678:9abc:def0".into()],
            mac: Some("b8:27:eb:12:34:56".into()),
            speed_mbps: Some(100),
            ..NetworkView::default()
        }),
        wifi: Some(NetworkView {
            connected: true,
            ipv4: vec!["192.168.1.21".into()],
            mac: Some("b8:27:eb:65:43:21".into()),
            ssid: Some("Home".into()),
            signal_percent: Some(72),
            ..NetworkView::default()
        }),
        // Measured on a Pi 3 with AirPlay.
        services: [
            ("cantina", 0.4, 6_894),
            ("shairport-sync", 3.5, 16_950),
            ("pipewire", 2.1, 5_143),
            ("wireplumber", 0.2, 16_214),
        ]
        .map(|(unit, cpu, kib)| ServiceView {
            unit: unit.into(),
            cpu_percent: Some(cpu),
            memory_bytes: Some(kib * 1024),
        })
        .into(),
    }
}

/// Reads the device details of this machine now. Never fails: what cannot be read is `None`.
pub async fn read() -> DeviceView {
    let blocking = tokio::task::spawn_blocking(|| {
        let root = Path::new("/");
        let units = unit_dirs(root);
        let before = counters(root, &units);
        std::thread::sleep(CPU_WINDOW);
        read_at(root, &addresses(), &units, &before)
    });
    let (view, wifi) = tokio::join!(blocking, nmcli_wifi("nmcli"));
    let mut view = view.unwrap_or_default();
    if let Some(net) = view.wifi.as_mut() {
        (net.ssid, net.signal_percent) = wifi;
    }
    view
}

/// Everything except the Wi-Fi name and signal, read from the file system under `root`. CPU use is
/// measured from `before` until now.
fn read_at(
    root: &Path,
    addrs: &[(String, IpAddr)],
    units: &[(&'static str, PathBuf)],
    before: &Counters,
) -> DeviceView {
    let text = |rel: &str| fs::read_to_string(root.join(rel)).ok();
    let cpuinfo = text("proc/cpuinfo");
    let meminfo = text("proc/meminfo");
    let zram = text("proc/swaps").map(|swaps| parse_zram(&swaps));
    let available = meminfo
        .as_deref()
        .and_then(|m| meminfo_bytes(m, "MemAvailable"));
    let total = meminfo
        .as_deref()
        .and_then(|m| meminfo_bytes(m, "MemTotal"));
    let cores = cpuinfo.as_deref().map(count_cores).filter(|&n| n > 0);
    let after = counters(root, units);
    let micros = u64::try_from(after.at.duration_since(before.at).as_micros()).unwrap_or(u64::MAX);
    let all_cores = cores.and_then(|n| micros.checked_mul(u64::from(n)));
    let usage = |i: usize| -> Option<f64> {
        let used = after
            .units
            .get(i)?
            .as_ref()?
            .checked_sub(*before.units.get(i)?.as_ref()?)?;
        percent(used, all_cores?)
    };
    DeviceView {
        board: BoardView {
            model: text("proc/device-tree/model").and_then(|t| non_empty(t.trim_end_matches('\0'))),
            os: text("etc/os-release").and_then(|t| parse_os_name(&t)),
            uptime_seconds: text("proc/uptime").and_then(|t| parse_uptime(&t)),
        },
        cpu: CpuView {
            model: cpuinfo.as_deref().and_then(parse_cpu_model),
            cores,
            load: text("proc/loadavg").and_then(|t| parse_loadavg(&t)),
            temperature_c: text("sys/class/thermal/thermal_zone0/temp")
                .and_then(|t| t.trim().parse::<i32>().ok())
                .map(|milli| f64::from(milli) / 1000.0),
            usage_percent: before.system.zip(after.system).and_then(
                |((busy0, total0), (busy1, total1))| {
                    percent(busy1.checked_sub(busy0)?, total1.checked_sub(total0)?)
                },
            ),
        },
        memory: MemoryView {
            total_bytes: total,
            used_bytes: total.zip(available).map(|(t, a)| t.saturating_sub(a)),
            available_bytes: available,
            zram_total_bytes: zram.map(|z| z.0),
            zram_used_bytes: zram.map(|z| z.1),
        },
        disk: disk(root),
        lan: network(root, LAN, addrs),
        wifi: network(root, WIFI, addrs),
        services: units
            .iter()
            .enumerate()
            .map(|(i, (unit, dir))| ServiceView {
                unit: (*unit).to_owned(),
                cpu_percent: usage(i),
                memory_bytes: unit_pss(root, dir),
            })
            .collect(),
    }
}

/// Cumulative CPU counters at one moment.
#[derive(Debug)]
struct Counters {
    at: Instant,
    /// Busy and total jiffies of all cores.
    system: Option<(u64, u64)>,
    /// `usage_usec` of each unit, in the order of the unit list.
    units: Vec<Option<u64>>,
}

fn counters(root: &Path, units: &[(&'static str, PathBuf)]) -> Counters {
    Counters {
        at: Instant::now(),
        system: fs::read_to_string(root.join("proc/stat"))
            .ok()
            .and_then(|t| parse_proc_stat(&t)),
        units: units
            .iter()
            .map(|(_, dir)| {
                let stat = fs::read_to_string(dir.join("cpu.stat")).ok()?;
                field(&stat, ' ', "usage_usec")?.parse().ok()
            })
            .collect(),
    }
}

/// The cgroup directory of each running unit of [`UNITS`]: a system unit, or a unit of the user
/// manager that Cantina itself runs under.
fn unit_dirs(root: &Path) -> Vec<(&'static str, PathBuf)> {
    let cgroup = root.join("sys/fs/cgroup");
    let manager = fs::read_to_string(root.join("proc/self/cgroup"))
        .ok()
        .and_then(|t| user_manager(&t))
        .map(|m| cgroup.join(m));
    UNITS
        .iter()
        .filter_map(|&unit| {
            let name = format!("{unit}.service");
            let mut dirs = vec![cgroup.join("system.slice").join(&name)];
            if let Some(m) = &manager {
                dirs.push(m.join("app.slice").join(&name));
                dirs.push(m.join("session.slice").join(&name));
            }
            dirs.into_iter().find(|d| d.is_dir()).map(|d| (unit, d))
        })
        .collect()
}

/// The user manager's cgroup in `/proc/self/cgroup`, such as
/// `user.slice/user-1000.slice/user@1000.service`.
fn user_manager(proc_cgroup: &str) -> Option<String> {
    let path = proc_cgroup.lines().find_map(|l| l.strip_prefix("0::/"))?;
    let end = path.split('/').position(|seg| seg.starts_with("user@"))?;
    Some(path.split('/').take(end + 1).collect::<Vec<_>>().join("/"))
}

/// `Pss` summed over the processes in a unit's cgroup; `None` when one of them cannot be read.
fn unit_pss(root: &Path, dir: &Path) -> Option<u64> {
    fs::read_to_string(dir.join("cgroup.procs"))
        .ok()?
        .lines()
        .map(|pid| {
            let rollup = root.join("proc").join(pid.trim()).join("smaps_rollup");
            meminfo_bytes(&fs::read_to_string(rollup).ok()?, "Pss")
        })
        .sum()
}

/// Busy and total jiffies from the `cpu` line of `/proc/stat`; idle and iowait are not busy.
fn parse_proc_stat(text: &str) -> Option<(u64, u64)> {
    let line = text.lines().find(|l| l.starts_with("cpu "))?;
    let ticks: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .take(8)
        .map(|n| n.parse().ok())
        .collect::<Option<_>>()?;
    let total: u64 = ticks.iter().sum();
    let idle = ticks.get(3)? + ticks.get(4).copied().unwrap_or(0);
    Some((total.checked_sub(idle)?, total))
}

#[allow(clippy::cast_precision_loss)]
fn percent(part: u64, whole: u64) -> Option<f64> {
    (whole > 0).then(|| (part as f64 / whole as f64 * 100.0).clamp(0.0, 100.0))
}

/// Block counts are `u32` on some platforms and `u64` on others.
#[allow(clippy::useless_conversion)]
fn disk(root: &Path) -> Option<DiskView> {
    let fs = statvfs(root).ok()?;
    let unit = u64::from(fs.fragment_size());
    Some(DiskView {
        total_bytes: u64::from(fs.blocks()) * unit,
        used_bytes: u64::from(fs.blocks() - fs.blocks_free()) * unit,
        free_bytes: u64::from(fs.blocks_available()) * unit,
    })
}

fn addresses() -> Vec<(String, IpAddr)> {
    getifaddrs()
        .into_iter()
        .flatten()
        .filter_map(|a| {
            let addr = a.address?;
            let ip = addr
                .as_sockaddr_in()
                .map(|v4| IpAddr::V4(v4.ip()))
                .or_else(|| addr.as_sockaddr_in6().map(|v6| IpAddr::V6(v6.ip())))?;
            Some((a.interface_name, ip))
        })
        .collect()
}

pub(crate) fn network(root: &Path, name: &str, addrs: &[(String, IpAddr)]) -> Option<NetworkView> {
    let dir = root.join("sys/class/net").join(name);
    if !dir.is_dir() {
        return None;
    }
    let text = |file: &str| fs::read_to_string(dir.join(file)).ok();
    let mine = || addrs.iter().filter(|(n, _)| n == name).map(|(_, ip)| *ip);
    Some(NetworkView {
        connected: text("operstate").is_some_and(|t| t.trim() == "up"),
        ipv4: mine()
            .filter(IpAddr::is_ipv4)
            .map(|ip| ip.to_string())
            .collect(),
        ipv6: mine()
            .filter(IpAddr::is_ipv6)
            .map(|ip| ip.to_string())
            .collect(),
        mac: text("address").and_then(|t| non_empty(&t)),
        speed_mbps: text("speed").and_then(|t| parse_speed(&t)),
        ssid: None,
        signal_percent: None,
    })
}

/// The network name and signal of the access point `wlan0` is using; `(None, None)` when `nmcli`
/// is missing, fails, or times out.
async fn nmcli_wifi(program: &str) -> (Option<String>, Option<u8>) {
    let run = Command::new(program)
        .args([
            "-t",
            "-f",
            "IN-USE,SIGNAL,SSID",
            "dev",
            "wifi",
            "list",
            "ifname",
            WIFI,
        ])
        .args(["--rescan", "no"])
        .kill_on_drop(true)
        .output();
    match tokio::time::timeout(NMCLI_TIMEOUT, run).await {
        Ok(Ok(out)) if out.status.success() => {
            parse_nmcli_wifi(&String::from_utf8_lossy(&out.stdout))
        }
        _ => (None, None),
    }
}

fn non_empty(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// The value of the first line `key<sep>value`, trimmed.
fn field<'a>(text: &'a str, sep: char, key: &str) -> Option<&'a str> {
    text.lines().find_map(|line| {
        let (k, v) = line.split_once(sep)?;
        (k.trim() == key).then(|| v.trim())
    })
}

/// `model name` on 32-bit kernels; 64-bit ARM kernels only give the core's `CPU part`.
fn parse_cpu_model(cpuinfo: &str) -> Option<String> {
    field(cpuinfo, ':', "model name")
        .and_then(non_empty)
        .or_else(|| match field(cpuinfo, ':', "CPU part")? {
            "0xc07" => Some("Cortex-A7".to_owned()),
            "0xd03" => Some("Cortex-A53".to_owned()),
            _ => None,
        })
}

fn count_cores(cpuinfo: &str) -> u32 {
    let n = cpuinfo
        .lines()
        .filter(|l| {
            l.split_once(':')
                .is_some_and(|(k, _)| k.trim() == "processor")
        })
        .count();
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn parse_os_name(os_release: &str) -> Option<String> {
    field(os_release, '=', "PRETTY_NAME").and_then(|v| non_empty(v.trim_matches('"')))
}

fn parse_loadavg(text: &str) -> Option<[f64; 3]> {
    let mut it = text.split_whitespace().map(str::parse::<f64>);
    Some([it.next()?.ok()?, it.next()?.ok()?, it.next()?.ok()?])
}

/// Whole seconds from `/proc/uptime` ("350735.47 234388.90").
fn parse_uptime(text: &str) -> Option<u64> {
    text.split_whitespace()
        .next()?
        .split('.')
        .next()?
        .parse()
        .ok()
}

/// A `/proc/meminfo` entry such as `MemTotal:  948304 kB`, in bytes.
fn meminfo_bytes(meminfo: &str, key: &str) -> Option<u64> {
    let kib: u64 = field(meminfo, ':', key)?
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    kib.checked_mul(1024)
}

/// Size and use, in bytes, summed over the zram devices in `/proc/swaps`.
fn parse_zram(swaps: &str) -> (u64, u64) {
    swaps
        .lines()
        .filter(|line| line.starts_with("/dev/zram"))
        .filter_map(|line| {
            let mut cols = line.split_whitespace().skip(2);
            let size: u64 = cols.next()?.parse().ok()?;
            let used: u64 = cols.next()?.parse().ok()?;
            Some((size * 1024, used * 1024))
        })
        .fold((0, 0), |(t, u), (size, used)| (t + size, u + used))
}

/// `/sys/class/net/<if>/speed`: -1 or an error while the link is down.
fn parse_speed(text: &str) -> Option<u32> {
    u32::try_from(text.trim().parse::<i32>().ok()?)
        .ok()
        .filter(|&mbps| mbps > 0)
}

/// The `*` line of `nmcli -t -f IN-USE,SIGNAL,SSID dev wifi list`; the terse mode escapes `:` and
/// `\` in the name.
fn parse_nmcli_wifi(output: &str) -> (Option<String>, Option<u8>) {
    output
        .lines()
        .find_map(|line| {
            let (in_use, rest) = line.split_once(':')?;
            let (signal, ssid) = rest.split_once(':')?;
            (in_use == "*").then(|| (non_empty(&unescape(ssid)), signal.parse().ok()))
        })
        .unwrap_or((None, None))
}

fn unescape(terse: &str) -> String {
    let mut out = String::with_capacity(terse.len());
    let mut chars = terse.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.extend(chars.next()),
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const CPUINFO_32: &str = "processor\t: 0\nmodel name\t: ARMv7 Processor rev 5 (v7l)\nBogoMIPS\t: 38.40\n\nprocessor\t: 1\nmodel name\t: ARMv7 Processor rev 5 (v7l)\n\nHardware\t: BCM2835\nModel\t\t: Raspberry Pi 2 Model B Rev 1.1\n";
    const CPUINFO_64: &str = "processor\t: 0\nBogoMIPS\t: 38.40\nCPU part\t: 0xd03\n\nprocessor\t: 1\nCPU part\t: 0xd03\n\nprocessor\t: 2\n\nprocessor\t: 3\n";
    const MEMINFO: &str = "MemTotal:         948304 kB\nMemFree:          100000 kB\nMemAvailable:     638304 kB\nSwapTotal:             0 kB\n";
    const SWAPS: &str = "Filename\t\t\t\tType\t\tSize\t\tUsed\t\tPriority\n/dev/zram0                              partition\t474152\t\t12000\t\t100\n/var/swap                               file\t\t102400\t\t5\t\t-2\n";

    #[test]
    fn cpu_model_and_cores() {
        assert_eq!(
            parse_cpu_model(CPUINFO_32).as_deref(),
            Some("ARMv7 Processor rev 5 (v7l)")
        );
        assert_eq!(count_cores(CPUINFO_32), 2);
        assert_eq!(parse_cpu_model(CPUINFO_64).as_deref(), Some("Cortex-A53"));
        assert_eq!(count_cores(CPUINFO_64), 4);
        assert_eq!(parse_cpu_model("CPU part\t: 0xd99\n"), None);
        assert_eq!(parse_cpu_model(""), None);
    }

    #[test]
    fn os_name_load_uptime_and_memory() {
        let os = "PRETTY_NAME=\"Debian GNU/Linux 12 (bookworm)\"\nNAME=\"Debian GNU/Linux\"\n";
        assert_eq!(
            parse_os_name(os).as_deref(),
            Some("Debian GNU/Linux 12 (bookworm)")
        );
        assert_eq!(parse_os_name("NAME=x\n"), None);
        assert_eq!(
            parse_loadavg("0.52 0.58 0.59 1/345 1234\n"),
            Some([0.52, 0.58, 0.59])
        );
        assert_eq!(parse_loadavg("0.52 oops"), None);
        assert_eq!(parse_uptime("350735.47 234388.90\n"), Some(350_735));
        assert_eq!(parse_uptime(""), None);
        assert_eq!(meminfo_bytes(MEMINFO, "MemTotal"), Some(948_304 * 1024));
        assert_eq!(meminfo_bytes(MEMINFO, "MemAvailable"), Some(638_304 * 1024));
        assert_eq!(meminfo_bytes(MEMINFO, "Nope"), None);
        assert_eq!(parse_zram(SWAPS), (474_152 * 1024, 12_000 * 1024));
        assert_eq!(parse_zram("Filename Type Size Used Priority\n"), (0, 0));
    }

    #[test]
    fn proc_stat_and_user_manager() {
        // user nice system idle iowait irq softirq steal guest guest_nice
        assert_eq!(
            parse_proc_stat("cpu  10 1 5 80 4 0 0 0 7 0\ncpu0 1\n"),
            Some((16, 100))
        );
        assert_eq!(parse_proc_stat("cpu0 1 2 3 4\n"), None);
        assert_eq!(parse_proc_stat("cpu  x\n"), None);
        assert_eq!(
            user_manager(
                "0::/user.slice/user-1000.slice/user@1000.service/app.slice/cantina.service\n"
            )
            .as_deref(),
            Some("user.slice/user-1000.slice/user@1000.service")
        );
        assert_eq!(user_manager("0::/system.slice/cantina.service\n"), None);
        assert_eq!(percent(1, 4), Some(25.0));
        assert_eq!(percent(1, 0), None);
    }

    #[test]
    fn link_speed_is_none_while_down() {
        assert_eq!(parse_speed("100\n"), Some(100));
        assert_eq!(parse_speed("-1\n"), None);
        assert_eq!(parse_speed(""), None);
    }

    #[test]
    fn nmcli_picks_the_line_in_use_and_unescapes_the_name() {
        let out = " :80:Neighbour\n*:72:My\\:Home \\\\ net\n :30:Cafe\n";
        assert_eq!(
            parse_nmcli_wifi(out),
            (Some("My:Home \\ net".into()), Some(72))
        );
        assert_eq!(parse_nmcli_wifi(" :80:Neighbour\n"), (None, None));
        assert_eq!(parse_nmcli_wifi("*:55:\n"), (None, Some(55)));
        assert_eq!(parse_nmcli_wifi(""), (None, None));
        assert_eq!(parse_nmcli_wifi("garbage"), (None, None));
    }

    #[tokio::test]
    async fn nmcli_failing_or_missing_gives_no_name_or_signal() {
        assert_eq!(nmcli_wifi("cantina-no-such-nmcli").await, (None, None));
        assert_eq!(nmcli_wifi("false").await, (None, None));
    }

    const USER_APPS: &str = "sys/fs/cgroup/user.slice/user-1000.slice/user@1000.service/app.slice";

    fn tree(files: &[(&str, &str)]) -> PathBuf {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "cantina-test-device-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        for (rel, body) in files {
            let path = root.join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, body).unwrap();
        }
        root
    }

    #[test]
    fn reads_a_file_tree_and_leaves_missing_files_empty() {
        let root = tree(&[
            ("proc/device-tree/model", "Raspberry Pi 3 Model B Rev 1.2\0"),
            ("proc/cpuinfo", CPUINFO_64),
            ("proc/meminfo", MEMINFO),
            ("proc/swaps", SWAPS),
            ("proc/loadavg", "1.00 2.00 3.00 1/2 3\n"),
            ("sys/class/thermal/thermal_zone0/temp", "48312\n"),
            ("sys/class/net/eth0/operstate", "up\n"),
            ("sys/class/net/eth0/address", "b8:27:eb:12:34:56\n"),
            ("sys/class/net/eth0/speed", "100\n"),
            ("sys/class/net/wlan0/operstate", "down\n"),
        ]);
        let addrs = [
            ("eth0".to_owned(), "192.168.1.20".parse().unwrap()),
            ("eth0".to_owned(), "fe80::1".parse().unwrap()),
            ("wlan0".to_owned(), "192.168.1.21".parse().unwrap()),
            ("lo".to_owned(), "127.0.0.1".parse().unwrap()),
        ];
        let view = read_at(&root, &addrs, &[], &no_counters());

        assert_eq!(
            view.board.model.as_deref(),
            Some("Raspberry Pi 3 Model B Rev 1.2")
        );
        assert_eq!((view.board.os, view.board.uptime_seconds), (None, None));
        assert_eq!(view.cpu.cores, Some(4));
        assert_eq!(view.cpu.load, Some([1.0, 2.0, 3.0]));
        assert_eq!(view.cpu.temperature_c, Some(48.312));
        assert_eq!(view.memory.used_bytes, Some((948_304 - 638_304) * 1024));
        assert_eq!(view.memory.zram_used_bytes, Some(12_000 * 1024));
        assert!(
            view.disk
                .is_some_and(|d| d.total_bytes > 0 && d.used_bytes + d.free_bytes <= d.total_bytes)
        );
        assert_eq!(
            view.lan,
            Some(NetworkView {
                connected: true,
                ipv4: vec!["192.168.1.20".into()],
                ipv6: vec!["fe80::1".into()],
                mac: Some("b8:27:eb:12:34:56".into()),
                speed_mbps: Some(100),
                ..NetworkView::default()
            })
        );
        let wifi = view.wifi.unwrap();
        assert!(!wifi.connected);
        assert_eq!((wifi.mac, wifi.speed_mbps), (None, None));
        assert_eq!(wifi.ipv4, ["192.168.1.21"]);

        // A Pi without wlan0 and with unreadable files.
        let bare_root = tree(&[("proc/loadavg", "x")]);
        assert!(unit_dirs(&bare_root).is_empty());
        let bare = read_at(&bare_root, &addrs, &[], &no_counters());
        assert!(bare.services.is_empty());
        assert_eq!(bare.wifi, None);
        assert_eq!(bare.lan, None);
        assert_eq!(bare.cpu, CpuView::default());
        assert_eq!(bare.memory, MemoryView::default());
    }

    fn no_counters() -> Counters {
        Counters {
            at: Instant::now(),
            system: None,
            units: vec![],
        }
    }

    #[test]
    fn measures_cpu_use_and_cantina_services() {
        let root = tree(&[
            ("proc/cpuinfo", CPUINFO_64),
            (
                "proc/stat",
                "cpu  300 0 100 500 100 0 0 0 0 0\ncpu0 1 2 3 4\n",
            ),
            (
                "proc/self/cgroup",
                "0::/user.slice/user-1000.slice/user@1000.service/app.slice/cantina.service\n",
            ),
            (
                &format!("{USER_APPS}/cantina.service/cpu.stat"),
                "usage_usec 400000\nuser_usec 1\n",
            ),
            (
                &format!("{USER_APPS}/cantina.service/cgroup.procs"),
                "123\n124\n",
            ),
            (
                "proc/123/smaps_rollup",
                "00400000-ffff ---p 00000000 00:00 0 [rollup]\nRss: 8432 kB\nPss: 6894 kB\n",
            ),
            ("proc/124/smaps_rollup", "Pss: 100 kB\nPss_Anon: 50 kB\n"),
            // A root process: its smaps_rollup cannot be read.
            (
                "sys/fs/cgroup/system.slice/nqptp.service/cpu.stat",
                "usage_usec 10\n",
            ),
            (
                "sys/fs/cgroup/system.slice/nqptp.service/cgroup.procs",
                "1\n",
            ),
        ]);
        let units = unit_dirs(&root);
        let names: Vec<_> = units.iter().map(|(u, _)| *u).collect();
        assert_eq!(names, ["cantina", "nqptp"]);
        let before = Counters {
            at: Instant::now().checked_sub(Duration::from_secs(1)).unwrap(),
            system: Some((200, 600)),
            units: vec![Some(0), None],
        };
        let view = read_at(&root, &[], &units, &before);

        assert_eq!(view.cpu.usage_percent, Some(50.0));
        // 0.4 s of CPU over a little more than 1 s on 4 cores.
        let cantina = &view.services[0];
        assert!(cantina.cpu_percent.is_some_and(|p| p > 9.0 && p <= 10.0));
        assert_eq!(cantina.memory_bytes, Some((6_894 + 100) * 1024));
        let nqptp = &view.services[1];
        assert_eq!((nqptp.cpu_percent, nqptp.memory_bytes), (None, None));
    }
}
