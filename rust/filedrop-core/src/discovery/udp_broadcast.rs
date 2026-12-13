use super::device::DiscoveredDevice;
use crate::error::Result;
use crate::networking::lan_broadcast_addresses;
use serde::{Deserialize, Serialize};
use socket2::{Domain, Protocol, Socket, Type};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::UdpSocket;
use tokio::sync::{mpsc, Mutex};
use tokio::task::JoinHandle;

pub const BROADCAST_PORT: u16 = 53318;
const ANNOUNCE_INTERVAL: Duration = Duration::from_millis(1500);

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AnnouncePacket {
    magic: String,
    device_id: uuid::Uuid,
    name: String,
    port: u16,
    platform: String,
}

const MAGIC: &str = "FILEDROP_ANNOUNCE_V1";

fn parse_announce(bytes: &[u8]) -> Option<AnnouncePacket> {
    serde_json::from_slice(bytes).ok()
}

fn bind_reusable_udp(port: u16) -> std::io::Result<UdpSocket> {
    let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    sock.set_reuse_address(true)?;
    #[cfg(unix)]
    let _ = sock.set_reuse_port(true);
    sock.set_broadcast(true)?;
    sock.set_nonblocking(true)?;
    let addr: SocketAddr = ([0, 0, 0, 0], port).into();
    sock.bind(&addr.into())?;
    UdpSocket::from_std(sock.into())
}

pub struct UdpBroadcastDiscovery {
    running: Arc<AtomicBool>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
}

impl UdpBroadcastDiscovery {
    pub fn new() -> Self {
        Self {
            running: Arc::new(AtomicBool::new(false)),
            tasks: Mutex::new(Vec::new()),
        }
    }

    pub async fn start(
        &self,
        self_device: DiscoveredDevice,
    ) -> Result<mpsc::Receiver<DiscoveredDevice>> {
        self.stop().await?;
        self.running.store(true, Ordering::SeqCst);

        let listen_socket = bind_reusable_udp(BROADCAST_PORT)?;

        let (tx, rx) = mpsc::channel(32);
        let mut handles = Vec::new();

        if self_device.port != 0 {
            let send_socket = UdpSocket::bind(("0.0.0.0", 0)).await?;
            send_socket.set_broadcast(true)?;

            let running_announce = self.running.clone();
            let announce_device = self_device.clone();
            handles.push(tokio::spawn(async move {
                let packet = AnnouncePacket {
                    magic: MAGIC.to_string(),
                    device_id: announce_device.device_id,
                    name: announce_device.name.clone(),
                    port: announce_device.port,
                    platform: announce_device.platform.clone(),
                };
                let Ok(payload) = serde_json::to_vec(&packet) else {
                    return;
                };

                while running_announce.load(Ordering::Relaxed) {
                    for bcast_ip in lan_broadcast_addresses() {
                        let dest: SocketAddr = (bcast_ip, BROADCAST_PORT).into();
                        let _ = send_socket.send_to(&payload, dest).await;
                    }
                    tokio::time::sleep(ANNOUNCE_INTERVAL).await;
                }
            }));
        }

        let running_listen = self.running.clone();
        let self_id = self_device.device_id;
        handles.push(tokio::spawn(async move {
            let mut buf = vec![0u8; 4096];
            while running_listen.load(Ordering::Relaxed) {
                let Ok((n, from)) = listen_socket.recv_from(&mut buf).await else {
                    continue;
                };
                let Some(packet) = parse_announce(&buf[..n]) else {
                    continue;
                };
                if packet.magic != MAGIC || packet.device_id == self_id || packet.port == 0 {
                    continue;
                }
                let device = DiscoveredDevice {
                    device_id: packet.device_id,
                    name: packet.name,
                    address: from.ip().to_string(),
                    port: packet.port,
                    platform: packet.platform,
                    paired: false,
                };
                if tx.send(device).await.is_err() {
                    break;
                }
            }
        }));

        *self.tasks.lock().await = handles;

        Ok(rx)
    }

    pub async fn stop(&self) -> Result<()> {
        self.running.store(false, Ordering::SeqCst);
        let handles: Vec<_> = self.tasks.lock().await.drain(..).collect();
        for handle in handles {
            handle.abort();
            let _ = handle.await;
        }
        Ok(())
    }
}

impl Default for UdpBroadcastDiscovery {
    fn default() -> Self {
        Self::new()
    }
}

pub fn broadcast_port() -> u16 {
    BROADCAST_PORT
}
