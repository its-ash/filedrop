use super::progress::{TransferProgress, TransferStatus};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransferDirection {
    Send,
    Receive,
}

struct RateTracker {
    last_bytes: u64,
    last_time: Instant,
    ema_bps: f64,
}

#[derive(Clone)]
pub struct TransferSession {
    pub id: Uuid,
    pub file_name: String,
    pub total_bytes: u64,
    pub direction: TransferDirection,
    bytes_transferred: Arc<AtomicU64>,
    paused: Arc<AtomicBool>,
    cancelled: Arc<AtomicBool>,
    started_at: Instant,
    rate: Arc<Mutex<RateTracker>>,
}

impl TransferSession {
    pub fn new(id: Uuid, file_name: String, total_bytes: u64, direction: TransferDirection) -> Self {
        let now = Instant::now();
        Self {
            id,
            file_name,
            total_bytes,
            direction,
            bytes_transferred: Arc::new(AtomicU64::new(0)),
            paused: Arc::new(AtomicBool::new(false)),
            cancelled: Arc::new(AtomicBool::new(false)),
            started_at: now,
            rate: Arc::new(Mutex::new(RateTracker {
                last_bytes: 0,
                last_time: now,
                ema_bps: 0.0,
            })),
        }
    }

    pub fn with_initial_bytes(self, initial: u64) -> Self {
        self.bytes_transferred.store(initial, Ordering::Relaxed);
        if let Ok(mut guard) = self.rate.lock() {
            guard.last_bytes = initial;
        }
        self
    }

    pub fn add_bytes(&self, n: u64) {
        self.bytes_transferred.fetch_add(n, Ordering::Relaxed);
    }

    pub fn bytes_transferred(&self) -> u64 {
        self.bytes_transferred.load(Ordering::Relaxed)
    }

    pub fn pause(&self) {
        self.paused.store(true, Ordering::Release);
    }

    pub fn resume(&self) {
        self.paused.store(false, Ordering::Release);
        if let Ok(mut guard) = self.rate.lock() {
            guard.last_time = Instant::now();
            guard.last_bytes = self.bytes_transferred();
        }
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Acquire)
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    pub fn progress(&self, status: TransferStatus, error: Option<String>) -> TransferProgress {
        let transferred = self.bytes_transferred();
        let bps = if status == TransferStatus::Paused {
            0.0
        } else if let Ok(mut guard) = self.rate.lock() {
            let now = Instant::now();
            let dt = now.duration_since(guard.last_time).as_secs_f64();
            if dt >= 0.08 {
                let delta = transferred.saturating_sub(guard.last_bytes) as f64;
                let instant = delta / dt;
                guard.ema_bps = if guard.ema_bps <= 0.0 {
                    instant
                } else {
                    guard.ema_bps * 0.45 + instant * 0.55
                };
                guard.last_bytes = transferred;
                guard.last_time = now;
            }
            if guard.ema_bps > 0.0 {
                guard.ema_bps
            } else {
                let elapsed = self.started_at.elapsed().as_secs_f64().max(0.001);
                transferred as f64 / elapsed
            }
        } else {
            let elapsed = self.started_at.elapsed().as_secs_f64().max(0.001);
            transferred as f64 / elapsed
        };

        TransferProgress {
            transfer_id: self.id,
            file_name: self.file_name.clone(),
            bytes_transferred: transferred,
            total_bytes: self.total_bytes,
            status,
            bytes_per_sec: bps,
            error,
            outgoing: self.direction == TransferDirection::Send,
        }
    }
}
