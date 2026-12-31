//! 本机局域网地址探测：只读取，不修改任何网络设置。
//!
//! 用于在网站管理页展示「允许局域网访问」时的访问地址。

use std::net::UdpSocket;
use std::sync::OnceLock;

/// 探测本机在局域网中的 IPv4 地址；无可用网卡或完全离线时返回 `None`。
///
/// 做法是绑定一个临时 UDP 端口并 `connect` 一个外部地址：`connect` 不会真正发包，
/// 只让系统按路由表选出默认出口网卡，再读回本地地址。
pub fn lan_ip() -> Option<String> {
    static CACHE: OnceLock<Option<String>> = OnceLock::new();
    CACHE.get_or_init(detect).clone()
}

fn detect() -> Option<String> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("8.8.8.8:80").ok()?;
    let ip = socket.local_addr().ok()?.ip();
    if ip.is_loopback() || ip.is_unspecified() {
        return None;
    }
    Some(ip.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detected_address_is_a_real_ipv4() {
        if let Some(ip) = lan_ip() {
            assert!(
                ip.parse::<std::net::Ipv4Addr>().is_ok(),
                "应返回 IPv4：{ip}"
            );
            assert!(!ip.starts_with("127."), "不应返回回环地址：{ip}");
        }
    }
}
