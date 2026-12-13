use crate::error::Result;
use std::net::{IpAddr, Ipv4Addr, UdpSocket};

pub fn local_ipv4_addresses() -> Result<Vec<IpAddr>> {
    if let Ok(Some(lan)) = usable_lan_ipv4() {
        return Ok(vec![lan]);
    }
    let socket = UdpSocket::bind("0.0.0.0:0")?;
    match socket.connect("203.0.113.1:80") {
        Ok(()) => {
            let addr = socket.local_addr()?;
            Ok(vec![addr.ip()])
        }
        Err(_) => Ok(Vec::new()),
    }
}

fn is_private_ipv4(addr: &Ipv4Addr) -> bool {
    let o = addr.octets();
    match o[0] {
        10 => true,
        172 => (16..=31).contains(&o[1]),
        192 => o[1] == 168,
        _ => false,
    }
}

fn is_excluded_iface(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.starts_with("rmnet")
        || n.starts_with("ccmni")
        || n.starts_with("tun")
        || n.starts_with("tap")
        || n.starts_with("utun")
        || n.starts_with("ppp")
        || n.starts_with("dummy")
        || n.starts_with("pdp_ip")
        || n.starts_with("lo")
        || n.starts_with("awdl")
        || n.starts_with("llw")
}

fn is_p2p_iface(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.starts_with("p2p") || n.contains("p2p-")
}

fn is_preferred_wifi_iface(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.starts_with("wlan") || n.starts_with("wlp") || n.starts_with("en") || n.starts_with("eth")
}

pub fn usable_lan_ipv4() -> Result<Option<IpAddr>> {
    let interfaces = if_addrs::get_if_addrs()?;
    let mut fallback: Option<IpAddr> = None;

    for iface in interfaces {
        if iface.is_loopback() || is_excluded_iface(&iface.name) || is_p2p_iface(&iface.name) {
            continue;
        }
        if let IpAddr::V4(v4) = iface.ip() {
            if is_private_ipv4(&v4) {
                if is_preferred_wifi_iface(&iface.name) {
                    return Ok(Some(IpAddr::V4(v4)));
                }
                if fallback.is_none() {
                    fallback = Some(IpAddr::V4(v4));
                }
            }
        }
    }
    Ok(fallback)
}

pub fn lan_broadcast_addresses() -> Vec<Ipv4Addr> {
    let mut addrs = Vec::new();
    if let Ok(interfaces) = if_addrs::get_if_addrs() {
        for iface in interfaces {
            if iface.is_loopback() || is_excluded_iface(&iface.name) {
                continue;
            }
            if let if_addrs::IfAddr::V4(v4_if) = iface.addr {
                if !is_private_ipv4(&v4_if.ip) {
                    continue;
                }
                let bcast = v4_if.broadcast.unwrap_or_else(|| {
                    let ip_u32 = u32::from(v4_if.ip);
                    let mask_u32 = u32::from(v4_if.netmask);
                    Ipv4Addr::from(ip_u32 | !mask_u32)
                });
                if !addrs.contains(&bcast) {
                    addrs.push(bcast);
                }
            }
        }
    }
    if !addrs.contains(&Ipv4Addr::BROADCAST) {
        addrs.push(Ipv4Addr::BROADCAST);
    }
    addrs
}
