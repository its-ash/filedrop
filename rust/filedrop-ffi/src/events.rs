use filedrop_core::discovery::DiscoveredDevice;
use filedrop_core::transfer::TransferProgress;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "data")]
pub enum FileDropEvent {
    DeviceDiscovered {
        device: DiscoveredDevice,
    },
    DeviceConnected {
        device: DiscoveredDevice,
        data_port: u16,
    },
    PairingRequested {
        device_id: Uuid,
        device_name: String,
        token: String,
    },
    TransferStarted {
        transfer_id: Uuid,
        file_name: String,
        total_bytes: u64,
        outgoing: bool,
    },
    TransferProgress {
        progress: TransferProgress,
    },
    TransferPaused {
        transfer_id: Uuid,
    },
    TransferCompleted {
        transfer_id: Uuid,
        sha256: String,
        saved_path: Option<String>,
        outgoing: bool,
    },
    TransferFailed {
        transfer_id: Uuid,
        error: String,
        outgoing: bool,
    },
    DeviceDisconnected {
        device_id: Uuid,
    },
}

impl FileDropEvent {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".to_string())
    }
}
