//! UDP 广播发现兜底（mDNS 不可用时）。
//!
//! 有些路由器/AP 隔离会过滤组播，Android 部分 ROM 的 mDNS 也时好时坏。这里用同网段
//! UDP 广播做一条**只交换身份与地址**的轻量通道：
//! - 每 5 秒向全局广播与各网段定向广播发出 `query`；
//! - 在线节点收到 query 后单播回 `reply`（离线、或 query 自报 id 被拉黑时静默）；
//! - 收到 reply 后复用 mDNS 的 `PeerEvent::Online` 路径，不另起一套设备登记。
//!
//! 它不替代 mDNS（跨网段还是要靠 `/discover` 单播或手动添加），也不传输任何共享项内容。

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::net::UdpSocket;
use tokio::sync::mpsc;
use tracing::{debug, info, warn};

use super::{PeerEvent, Scope};
use crate::state::AppState;

/// 固定的发现端口（与 LocalSend 的 53317 错开，避免抢占）。
pub const UDP_PORT: u16 = 53318;
const MAGIC: &str = "ORBDROP_DISC_V1";
const MAX_PACKET: usize = 2048;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct Packet {
    magic: String,
    kind: String,
    id: String,
    name: String,
    port: u16,
    #[serde(default)]
    nets: String,
    #[serde(default)]
    relay: bool,
    #[serde(default)]
    fp: String,
}

impl Packet {
    fn query(id: &str) -> Self {
        Packet {
            magic: MAGIC.into(),
            kind: "query".into(),
            id: id.into(),
            name: String::new(),
            port: 0,
            nets: String::new(),
            relay: false,
            fp: String::new(),
        }
    }

    fn reply(
        id: &str,
        name: &str,
        port: u16,
        nets: String,
        relay: bool,
        fp: String,
    ) -> Self {
        Packet {
            magic: MAGIC.into(),
            kind: "reply".into(),
            id: id.into(),
            name: name.into(),
            port,
            nets,
            relay,
            fp,
        }
    }
}

fn encode(packet: &Packet) -> Option<Vec<u8>> {
    serde_json::to_vec(packet).ok()
}

fn decode(raw: &[u8]) -> Option<Packet> {
    if raw.len() > MAX_PACKET {
        return None;
    }
    let packet: Packet = serde_json::from_slice(raw).ok()?;
    if packet.magic != MAGIC || packet.id.is_empty() || packet.id.len() > 160 {
        return None;
    }
    Some(packet)
}

fn broadcast_targets() -> Vec<SocketAddr> {
    let mut out = vec![SocketAddr::new(IpAddr::V4(Ipv4Addr::BROADCAST), UDP_PORT)];
    for cidr in crate::subnet::host_nets() {
        let ip = Ipv4Addr::from(cidr.network() | !cidr.mask());
        if ip.is_broadcast() || ip.is_unspecified() || ip.is_loopback() {
            continue;
        }
        let addr = SocketAddr::new(IpAddr::V4(ip), UDP_PORT);
        if !out.contains(&addr) {
            out.push(addr);
        }
    }
    out
}

/// 启动 UDP 发现任务：同一个 socket 既发 query，也回 reply / 收 reply。
pub async fn run(state: Arc<AppState>, tx: mpsc::Sender<PeerEvent>, scope: Scope) {
    if scope == Scope::Off {
        info!("UDP discovery disabled (scope=off)");
        return;
    }
    let bind: SocketAddr = if scope == Scope::Local {
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), UDP_PORT)
    } else {
        SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), UDP_PORT)
    };
    let socket = match UdpSocket::bind(bind).await {
        Ok(s) => s,
        Err(e) => {
            warn!(%bind, %e, "UDP discovery bind failed");
            return;
        }
    };
    if let Err(e) = socket.set_broadcast(true) {
        warn!(%e, "UDP discovery enable broadcast failed");
    }
    info!(port = UDP_PORT, ?scope, "UDP discovery fallback started");

    let mut interval = tokio::time::interval(Duration::from_secs(5));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut buf = vec![0u8; MAX_PACKET];
    loop {
        tokio::select! {
            _ = interval.tick() => {
                if !state.is_online() {
                    continue;
                }
                let own_id = state.config.lock().device_id.clone();
                let Some(payload) = encode(&Packet::query(&own_id)) else { continue; };
                let targets = if scope == Scope::Local {
                    vec![SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), UDP_PORT)]
                } else {
                    broadcast_targets()
                };
                for target in targets {
                    if let Err(e) = socket.send_to(&payload, target).await {
                        debug!(%target, %e, "UDP discovery query send failed");
                    }
                }
            }
            recv = socket.recv_from(&mut buf) => {
                let Ok((n, from)) = recv else { continue; };
                let Some(packet) = decode(&buf[..n]) else { continue; };
                let own_id = state.config.lock().device_id.clone();
                if packet.id == own_id {
                    continue;
                }
                if packet.kind == "query" {
                    // 离线 = 隐身；被 query 自报的 id 已被拉黑，也不回。
                    if !state.is_online() || state.is_blocked(&packet.id) {
                        continue;
                    }
                    let (device_name, allow_relay) = {
                        let config = state.config.lock();
                        (config.device_name.clone(), config.allow_relay)
                    };
                    let reply = Packet::reply(
                        &own_id,
                        &device_name,
                        state.listening_port(),
                        crate::subnet::format_list(&crate::subnet::host_nets()),
                        allow_relay,
                        crate::net::local_fingerprint().unwrap_or_default(),
                    );
                    if let Some(payload) = encode(&reply) {
                        let _ = socket.send_to(&payload, from).await;
                    }
                } else if packet.kind == "reply" {
                    let nets = crate::subnet::parse_list(&packet.nets)
                        .iter()
                        .map(|c| c.to_cidr_string())
                        .collect();
                    let _ = tx
                        .send(PeerEvent::Online {
                            id: packet.id,
                            name: packet.name,
                            ip: from.ip(),
                            port: packet.port,
                            nets,
                            relay: packet.relay,
                            fingerprint: packet.fp,
                        })
                        .await;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packet_roundtrip_and_validation() {
        let q = Packet::query("peer-a");
        let encoded = encode(&q).unwrap();
        assert_eq!(decode(&encoded), Some(q));
        let mut bad: serde_json::Value = serde_json::from_slice(&encoded).unwrap();
        bad["magic"] = serde_json::Value::String("nope".into());
        assert!(decode(&serde_json::to_vec(&bad).unwrap()).is_none());
    }
}
