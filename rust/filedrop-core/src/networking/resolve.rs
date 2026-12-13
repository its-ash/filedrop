use crate::error::{FileDropError, Result};
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, SocketAddr, TcpListener};

pub const DEFAULT_PORT: u16 = 53317;
const PORT_SCAN_RANGE: std::ops::RangeInclusive<u16> = 53317..=53350;
const DATA_PORT_SCAN_RANGE: std::ops::RangeInclusive<u16> = 53351..=53400;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolvedEndpoint {
    pub address: IpAddr,
    pub port: u16,
}

impl ResolvedEndpoint {
    pub fn socket_addr(&self) -> SocketAddr {
        SocketAddr::new(self.address, self.port)
    }
}

pub fn pick_server_port() -> Result<u16> {
    pick_port_in(PORT_SCAN_RANGE)
}

pub fn pick_data_port() -> Result<u16> {
    pick_port_in(DATA_PORT_SCAN_RANGE)
}

fn pick_port_in(range: std::ops::RangeInclusive<u16>) -> Result<u16> {
    let start = *range.start();
    let end = *range.end();
    for port in range {
        if TcpListener::bind(("0.0.0.0", port)).is_ok() {
            return Ok(port);
        }
    }
    Err(FileDropError::Network(format!(
        "no free port found in range {start}-{end}"
    )))
}
