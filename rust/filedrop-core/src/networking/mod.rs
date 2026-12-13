mod local_iface;
mod mode;
mod resolve;

pub use local_iface::{lan_broadcast_addresses, local_ipv4_addresses, usable_lan_ipv4};
pub use mode::{ConnectionMode, PlatformDirectCapability};
pub use resolve::{pick_data_port, pick_server_port, ResolvedEndpoint, DEFAULT_PORT};
