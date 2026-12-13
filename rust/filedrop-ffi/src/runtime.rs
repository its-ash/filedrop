use filedrop_core::discovery::DiscoveryService;
use filedrop_core::FileDropEngine;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use tokio::runtime::Runtime;
use tokio::sync::{broadcast, RwLock};
use uuid::Uuid;

use crate::events::FileDropEvent;

const EVENT_CHANNEL_CAPACITY: usize = 1024;

pub struct FfiRuntime {
    pub tokio: Runtime,
    pub engine: tokio::sync::OnceCell<Arc<FileDropEngine>>,
    pub events_tx: broadcast::Sender<FileDropEvent>,
    pub poll_rx: tokio::sync::Mutex<broadcast::Receiver<FileDropEvent>>,
    pub server_shutdown: tokio::sync::Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    pub data_server_shutdown: tokio::sync::Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    pub discovery: tokio::sync::Mutex<Option<Arc<DiscoveryService>>>,
    pub peer_data_ports: RwLock<HashMap<Uuid, u16>>,
    pub peer_names: RwLock<HashMap<Uuid, String>>,
}

impl FfiRuntime {
    fn new() -> Self {
        let tokio_rt = Runtime::new().expect("failed to start tokio runtime for filedrop-ffi");
        let (events_tx, poll_rx) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
        Self {
            tokio: tokio_rt,
            engine: tokio::sync::OnceCell::new(),
            events_tx,
            poll_rx: tokio::sync::Mutex::new(poll_rx),
            server_shutdown: tokio::sync::Mutex::new(None),
            data_server_shutdown: tokio::sync::Mutex::new(None),
            discovery: tokio::sync::Mutex::new(None),
            peer_data_ports: RwLock::new(HashMap::new()),
            peer_names: RwLock::new(HashMap::new()),
        }
    }

    pub fn emit(&self, event: FileDropEvent) {
        let _ = self.events_tx.send(event);
    }
}

static RUNTIME: OnceLock<FfiRuntime> = OnceLock::new();

pub fn runtime() -> &'static FfiRuntime {
    RUNTIME.get_or_init(FfiRuntime::new)
}
