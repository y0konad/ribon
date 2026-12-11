//! Link state and active IPv4 (preferring active VPNs like `tun0`/`wg0`), read natively
//! from `getifaddrs` + `/sys/class/net` and woken instantly by a `NETLINK_ROUTE` socket —
//! zero subprocesses, zero `nmcli`/`ip` calls.

use std::ffi::CStr;
use std::net::Ipv4Addr;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::Path;
use std::time::Duration;

use calloop::channel::SyncSender;

use crate::model::NetState;
use crate::sources::{Event, thread};

const RTMGRP_LINK: u32 = 1;
const RTMGRP_IPV4_IFADDR: u32 = 0x10;

/// One active non-loopback IPv4 interface reading.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IfaceAddr {
    pub name: String,
    pub ip: Ipv4Addr,
    pub up: bool,
    pub running: bool,
}

/// Interfaces created by containers/hypervisors that should not be shown as the host's IP.
fn is_ignored_iface(name: &str) -> bool {
    name == "lo"
        || name.starts_with("docker")
        || name.starts_with("br-")
        || name.starts_with("veth")
        || name.starts_with("virbr")
        || name.starts_with("cni")
        || name.starts_with("podman")
        || name.starts_with("kube")
}

/// Interfaces that represent an active VPN / tunnel (preferred when UP with an IPv4).
fn is_vpn_iface(name: &str) -> bool {
    name.starts_with("tun")
        || name.starts_with("tap")
        || name.starts_with("wg")
        || name.starts_with("ppp")
        || name.starts_with("tailscale")
        || name.starts_with("proton")
        || name.starts_with("mullvad")
        || name.starts_with("nordlynx")
        || name.starts_with("zt")
        || name.starts_with("ligolo")
}

/// Whether any real hardware interface is up in `base` (`/sys/class/net`).
pub fn link_up_in(base: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(base) else {
        return false;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.join("device").exists() {
            continue;
        }
        let Ok(state) = std::fs::read_to_string(dir.join("operstate")) else {
            continue;
        };
        if state.trim() == "up" {
            return true;
        }
    }
    false
}

/// Read all UP, non-loopback IPv4 interface addresses natively via `libc::getifaddrs`.
fn read_ifaces() -> Vec<IfaceAddr> {
    let mut out = Vec::new();
    let mut ptr: *mut libc::ifaddrs = std::ptr::null_mut();
    // Safety: `getifaddrs` allocates a linked list freed unconditionally by `freeifaddrs`.
    if unsafe { libc::getifaddrs(&mut ptr) } != 0 || ptr.is_null() {
        return out;
    }
    let mut cur = ptr;
    while !cur.is_null() {
        let ifa = unsafe { &*cur };
        cur = ifa.ifa_next;
        if ifa.ifa_name.is_null() || ifa.ifa_addr.is_null() {
            continue;
        }
        let flags = ifa.ifa_flags as i32;
        if (flags & libc::IFF_LOOPBACK) != 0 || (flags & libc::IFF_UP) == 0 {
            continue;
        }
        let sa_family = unsafe { (*ifa.ifa_addr).sa_family as i32 };
        if sa_family != libc::AF_INET {
            continue;
        }
        let sin = unsafe { &*(ifa.ifa_addr as *const libc::sockaddr_in) };
        let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
        if ip.is_loopback() || ip.is_link_local() || ip.is_unspecified() {
            continue;
        }
        let name = unsafe { CStr::from_ptr(ifa.ifa_name) }
            .to_string_lossy()
            .into_owned();
        out.push(IfaceAddr {
            name,
            ip,
            up: true,
            running: (flags & libc::IFF_RUNNING) != 0,
        });
    }
    unsafe { libc::freeifaddrs(ptr) };
    out
}

/// Priority score `(vpn_group, active, sub_tier)` for picking the primary IP to display:
/// active VPN > active wired hardware > active wireless hardware > other active non-ignored iface
/// > inactive (carrier-off) interfaces.
fn iface_priority(iface: &IfaceAddr, sys_net: &Path) -> Option<(u8, bool, u8)> {
    if !iface.up || is_ignored_iface(&iface.name) {
        return None;
    }
    if iface.ip.is_loopback() || iface.ip.is_link_local() || iface.ip.is_unspecified() {
        return None;
    }
    if is_vpn_iface(&iface.name) {
        return Some((1, true, u8::from(iface.running)));
    }
    let is_hw = sys_net.join(&iface.name).join("device").exists();
    if is_hw {
        let wired = iface.name.starts_with("en") || iface.name.starts_with("eth");
        let sub_tier = if wired { 2 } else { 1 };
        return Some((0, iface.running, sub_tier));
    }
    Some((0, iface.running, 0))
}

/// Pure resolver: picks the best IP (preferring active VPNs) and link state.
pub fn resolve_net_state(ifaces: &[IfaceAddr], sys_net: &Path) -> NetState {
    let mut best: Option<(&IfaceAddr, (u8, bool, u8))> = None;
    for iface in ifaces {
        let Some(score) = iface_priority(iface, sys_net) else {
            continue;
        };
        let replace = match best {
            None => true,
            Some((cur, cur_score)) => {
                score > cur_score || (score == cur_score && iface.name < cur.name)
            }
        };
        if replace {
            best = Some((iface, score));
        }
    }
    if let Some((winner, (vpn_group, _, _))) = best {
        return NetState {
            up: true,
            ip: Some(winner.ip.to_string()),
            vpn: vpn_group == 1,
        };
    }
    NetState {
        up: link_up_in(sys_net),
        ip: None,
        vpn: false,
    }
}

fn current_net_state() -> NetState {
    resolve_net_state(&read_ifaces(), Path::new("/sys/class/net"))
}

/// Open a `NETLINK_ROUTE` socket subscribed to link and IPv4 address events.
fn open_netlink() -> Option<OwnedFd> {
    let fd = unsafe {
        libc::socket(
            libc::AF_NETLINK,
            libc::SOCK_RAW | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
            libc::NETLINK_ROUTE,
        )
    };
    if fd < 0 {
        return None;
    }
    let owned = unsafe { OwnedFd::from_raw_fd(fd) };
    let mut addr: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
    addr.nl_family = libc::AF_NETLINK as libc::sa_family_t;
    addr.nl_groups = RTMGRP_LINK | RTMGRP_IPV4_IFADDR;
    let rc = unsafe {
        libc::bind(
            owned.as_raw_fd(),
            &addr as *const libc::sockaddr_nl as *const libc::sockaddr,
            std::mem::size_of::<libc::sockaddr_nl>() as libc::socklen_t,
        )
    };
    if rc < 0 {
        return None;
    }
    Some(owned)
}

fn drain_netlink(fd: i32) {
    let mut buf = [0u8; 4096];
    loop {
        let n = unsafe { libc::recv(fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len(), 0) };
        if n <= 0 {
            break;
        }
    }
}

pub fn spawn(tx: SyncSender<Event>) {
    thread("network", move || {
        let mut last: Option<NetState> = None;
        let publish = |state: NetState, last: &mut Option<NetState>| -> bool {
            if last.as_ref() != Some(&state) {
                *last = Some(state.clone());
                if tx.send(Event::Net(Some(state))).is_err() {
                    return false;
                }
            }
            true
        };

        if !publish(current_net_state(), &mut last) {
            return;
        }

        if let Some(nl) = open_netlink() {
            let fd = nl.as_raw_fd();
            loop {
                let mut fds = [libc::pollfd {
                    fd,
                    events: libc::POLLIN,
                    revents: 0,
                }];
                // Wakes immediately on any link/IPv4/VPN event; 30s safety net otherwise.
                let ready = unsafe { libc::poll(fds.as_mut_ptr(), 1, 30_000) };
                if ready < 0 {
                    let err = std::io::Error::last_os_error();
                    if err.kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    break;
                }
                if ready > 0 {
                    drain_netlink(fd);
                    // Tiny settle window so rapid add-link + add-addr sequences coalesce.
                    std::thread::sleep(Duration::from_millis(80));
                    drain_netlink(fd);
                }
                if !publish(current_net_state(), &mut last) {
                    return;
                }
            }
        }

        // Fallback polling if netlink is unavailable.
        loop {
            std::thread::sleep(Duration::from_millis(2000));
            if !publish(current_net_state(), &mut last) {
                return;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_up_interface_with_a_device_counts() {
        let dir = std::env::temp_dir().join(format!("ribon-net-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("eth0/device")).unwrap();
        std::fs::write(dir.join("eth0/operstate"), "up\n").unwrap();
        assert!(link_up_in(&dir));
        std::fs::write(dir.join("eth0/operstate"), "down\n").unwrap();
        assert!(!link_up_in(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_virtual_interface_does_not_count() {
        let dir = std::env::temp_dir().join(format!("ribon-net2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("docker0")).unwrap();
        std::fs::write(dir.join("docker0/operstate"), "up\n").unwrap();
        assert!(!link_up_in(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn vpn_ip_takes_priority_over_wifi_and_docker_is_ignored() {
        let dir = std::env::temp_dir().join(format!("ribon-net3-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("wlo1/device")).unwrap();
        std::fs::write(dir.join("wlo1/operstate"), "up\n").unwrap();

        let ifaces = vec![
            IfaceAddr {
                name: "docker0".into(),
                ip: Ipv4Addr::new(172, 17, 0, 1),
                up: true,
                running: true,
            },
            IfaceAddr {
                name: "wlo1".into(),
                ip: Ipv4Addr::new(192, 168, 1, 50),
                up: true,
                running: true,
            },
            IfaceAddr {
                name: "tun0".into(),
                ip: Ipv4Addr::new(10, 10, 14, 23),
                up: true,
                running: true,
            },
        ];

        let state = resolve_net_state(&ifaces, &dir);
        assert_eq!(
            state,
            NetState {
                up: true,
                ip: Some("10.10.14.23".into()),
                vpn: true,
            }
        );

        // Once VPN drops, it immediately falls back to Wi-Fi IP (not docker0).
        let no_vpn = resolve_net_state(&ifaces[..2], &dir);
        assert_eq!(
            no_vpn,
            NetState {
                up: true,
                ip: Some("192.168.1.50".into()),
                vpn: false,
            }
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
