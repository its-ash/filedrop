pub mod discovery;
pub mod error;
pub mod networking;
pub mod pairing;
pub mod security;
pub mod storage;
pub mod transfer;

pub use error::{FileDropError, Result};

use std::collections::HashMap;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::Arc;
use tokio::sync::{broadcast, oneshot, Mutex, RwLock};
use uuid::Uuid;

#[derive(Clone)]
pub struct FileDropEngine {
    pub device_id: Uuid,
    pub device_name: String,
    pub http_port: Arc<AtomicU16>,
    pub data_port: Arc<AtomicU16>,
    pub paths: Arc<storage::StoragePaths>,
    pub history: Arc<storage::HistoryStore>,
    pub queue: Arc<transfer::TransferQueue>,
    pub pairing: Arc<pairing::PairingStateMachine>,
    pub sessions: Arc<RwLock<HashMap<Uuid, transfer::TransferSession>>>,
    pub fast_transfers: Arc<RwLock<HashMap<Uuid, Arc<transfer::ActiveFastTransfer>>>>,
    pub pending_approvals: Arc<Mutex<HashMap<Uuid, oneshot::Sender<bool>>>>,
    pub event_tx: broadcast::Sender<transfer::EngineEvent>,
}

impl FileDropEngine {
    pub async fn init(
        device_name: String,
        app_data_dir: impl Into<std::path::PathBuf>,
    ) -> Result<Self> {
        let paths = storage::StoragePaths::new(app_data_dir);
        paths.ensure_dirs().await?;

        let history = storage::HistoryStore::load(paths.history_file()).await?;
        let (event_tx, _) = broadcast::channel(1024);

        Ok(Self {
            device_id: Uuid::new_v4(),
            device_name,
            http_port: Arc::new(AtomicU16::new(0)),
            data_port: Arc::new(AtomicU16::new(0)),
            paths: Arc::new(paths),
            history: Arc::new(history),
            queue: Arc::new(transfer::TransferQueue::new()),
            pairing: Arc::new(pairing::PairingStateMachine::new()),
            sessions: Arc::new(RwLock::new(HashMap::new())),
            fast_transfers: Arc::new(RwLock::new(HashMap::new())),
            pending_approvals: Arc::new(Mutex::new(HashMap::new())),
            event_tx,
        })
    }

    pub fn set_ports(&self, http_port: u16, data_port: u16) {
        self.http_port.store(http_port, Ordering::Relaxed);
        self.data_port.store(data_port, Ordering::Relaxed);
    }

    pub fn app_state(&self) -> transfer::AppState {
        transfer::AppState {
            device_id: self.device_id,
            device_name: self.device_name.clone(),
            http_port: self.http_port.clone(),
            data_port: self.data_port.clone(),
            paths: self.paths.clone(),
            queue: self.queue.clone(),
            history: self.history.clone(),
            pairing: self.pairing.clone(),
            sessions: self.sessions.clone(),
            fast_transfers: self.fast_transfers.clone(),
            pending_approvals: self.pending_approvals.clone(),
            event_tx: Some(self.event_tx.clone()),
        }
    }

    pub fn router(&self) -> axum::Router {
        transfer::build_router(self.app_state())
    }
}
