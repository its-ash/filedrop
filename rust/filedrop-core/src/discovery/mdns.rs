use super::device::DiscoveredDevice;
use crate::error::{FileDropError, Result};
use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use std::collections::HashMap;
use tokio::sync::mpsc;
use uuid::Uuid;

const SERVICE_TYPE: &str = "_filedrop._tcp.local.";

pub struct MdnsDiscovery {
    daemon: ServiceDaemon,
    service_name: String,
}

impl MdnsDiscovery {
    pub fn new(service_name: &str) -> Result<Self> {
        let daemon = ServiceDaemon::new()
            .map_err(|e| FileDropError::Discovery(format!("mdns daemon init failed: {e}")))?;
        Ok(Self {
            daemon,
            service_name: service_name.to_string(),
        })
    }

    pub async fn advertise(&self, device: &DiscoveredDevice) -> Result<()> {
        let mut properties: HashMap<String, String> = HashMap::new();
        properties.insert("device_id".to_string(), device.device_id.to_string());
        properties.insert("name".to_string(), device.name.clone());
        properties.insert("platform".to_string(), device.platform.clone());

        let short_id = &device.device_id.to_string()[..8];
        let base_label = if device.name.trim().is_empty() {
            self.service_name.as_str()
        } else {
            device.name.as_str()
        };
        let instance_name = format!("{}-{short_id}", sanitize_instance(base_label));
        let host_name = format!("fd-{short_id}.local.");
        let ip: std::net::IpAddr = device
            .address
            .parse()
            .map_err(|_| FileDropError::Discovery("invalid advertise address".into()))?;

        let info = ServiceInfo::new(
            SERVICE_TYPE,
            &instance_name,
            &host_name,
            ip,
            device.port,
            Some(properties),
        )
        .map_err(|e| FileDropError::Discovery(format!("service info build failed: {e}")))?;

        self.daemon
            .register(info)
            .map_err(|e| FileDropError::Discovery(format!("mdns register failed: {e}")))?;
        Ok(())
    }

    pub async fn browse(&self, self_device_id: Uuid) -> Result<mpsc::Receiver<DiscoveredDevice>> {
        let receiver = self
            .daemon
            .browse(SERVICE_TYPE)
            .map_err(|e| FileDropError::Discovery(format!("mdns browse failed: {e}")))?;

        let (tx, rx) = mpsc::channel(32);
        tokio::spawn(async move {
            while let Ok(event) = receiver.recv_async().await {
                if let ServiceEvent::ServiceResolved(info) = event {
                    let device_id = info
                        .get_property_val_str("device_id")
                        .and_then(|s| Uuid::parse_str(s).ok())
                        .unwrap_or_else(Uuid::new_v4);
                    if device_id == self_device_id {
                        continue;
                    }
                    let platform = info
                        .get_property_val_str("platform")
                        .unwrap_or("unknown")
                        .to_string();
                    let name = info
                        .get_property_val_str("name")
                        .map(str::to_string)
                        .unwrap_or_else(|| {
                            info.get_fullname()
                                .trim_end_matches(SERVICE_TYPE)
                                .trim_end_matches('.')
                                .to_string()
                        });
                    let addr = info.get_addresses_v4().into_iter().next();

                    if let Some(addr) = addr {
                        let device = DiscoveredDevice {
                            device_id,
                            name,
                            address: addr.to_string(),
                            port: info.get_port(),
                            platform,
                            paired: false,
                        };
                        if tx.send(device).await.is_err() {
                            break;
                        }
                    }
                }
            }
        });

        Ok(rx)
    }

    pub async fn stop(&self) -> Result<()> {
        let _ = self.daemon.stop_browse(SERVICE_TYPE);
        let _ = self.daemon.shutdown();
        Ok(())
    }
}

fn sanitize_instance(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == ' ' { c } else { '-' })
        .collect();
    cleaned.trim().chars().take(48).collect()
}
