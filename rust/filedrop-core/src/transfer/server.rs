use super::fast::{
    combine_stripe_hashes, ActiveFastTransfer, CommitTransferRequest, CommitTransferResponse,
    PrepareTransferRequest, PrepareTransferResponse, FAST_CHUNK_SIZE, MAX_FAST_STREAMS,
};
use super::progress::{TransferProgress, TransferStatus};
use super::queue::TransferQueue;
use super::session::{TransferDirection, TransferSession};
use crate::discovery::DiscoveredDevice;
use crate::pairing::{generate_pairing_token, PairingStateMachine};
use crate::security::{safe_join, sanitize_filename, Sha256Hasher};
use crate::storage::{HistoryStore, StoragePaths, TransferRecord, TransferRecordStatus};
use axum::{
    extract::{ConnectInfo, Path as AxumPath, Request, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use futures::StreamExt;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::fs::OpenOptions;
use tokio::io::{AsyncSeekExt, AsyncWriteExt, BufWriter};
use tokio::sync::{broadcast, oneshot, Mutex, RwLock};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub enum EngineEvent {
    PairingRequested {
        device_id: Uuid,
        device_name: String,
        token: String,
    },
    DeviceConnected {
        device: DiscoveredDevice,
        data_port: u16,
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
    TransferCompleted {
        transfer_id: Uuid,
        sha256: String,
        saved_path: Option<PathBuf>,
        outgoing: bool,
    },
    TransferFailed {
        transfer_id: Uuid,
        error: String,
        outgoing: bool,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeerInfoResponse {
    pub device_id: Uuid,
    pub name: String,
    pub http_port: u16,
    pub data_port: u16,
    pub platform: String,
    pub protocol_version: u8,
    pub max_streams: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectRequest {
    pub device_id: Uuid,
    pub device_name: String,
    pub address: Option<String>,
    pub http_port: u16,
    pub data_port: u16,
    pub platform: String,
    pub file_count: u32,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectResponse {
    pub accepted: bool,
    pub device_id: Uuid,
    pub device_name: String,
    pub http_port: u16,
    pub data_port: u16,
    pub platform: String,
}

#[derive(Clone)]
pub struct AppState {
    pub device_id: Uuid,
    pub device_name: String,
    pub http_port: Arc<AtomicU16>,
    pub data_port: Arc<AtomicU16>,
    pub paths: Arc<StoragePaths>,
    pub queue: Arc<TransferQueue>,
    pub history: Arc<HistoryStore>,
    pub pairing: Arc<PairingStateMachine>,
    pub sessions: Arc<RwLock<HashMap<Uuid, TransferSession>>>,
    pub fast_transfers: Arc<RwLock<HashMap<Uuid, Arc<ActiveFastTransfer>>>>,
    pub pending_approvals: Arc<Mutex<HashMap<Uuid, oneshot::Sender<bool>>>>,
    pub event_tx: Option<broadcast::Sender<EngineEvent>>,
}

impl AppState {
    pub fn emit(&self, event: EngineEvent) {
        if let Some(tx) = &self.event_tx {
            let _ = tx.send(event);
        }
    }

    pub async fn resolve_approval(&self, device_id: Uuid, accept: bool) {
        if let Some(tx) = self.pending_approvals.lock().await.remove(&device_id) {
            let _ = tx.send(accept);
        }
    }
}

pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/api/v1/info", get(peer_info))
        .route("/api/v1/session/connect", post(session_connect))
        .route(
            "/api/v1/transfer/{transfer_id}/prepare",
            post(prepare_fast_transfer),
        )
        .route(
            "/api/v1/transfer/{transfer_id}/commit",
            post(commit_fast_transfer),
        )
        .route("/api/v1/transfer/{transfer_id}", post(receive_transfer))
        .route(
            "/api/v1/transfer/{transfer_id}/status",
            get(transfer_status),
        )
        .with_state(state)
}

async fn health() -> &'static str {
    "ok"
}

async fn peer_info(State(state): State<AppState>) -> Json<PeerInfoResponse> {
    Json(PeerInfoResponse {
        device_id: state.device_id,
        name: state.device_name.clone(),
        http_port: state.http_port.load(Ordering::Relaxed),
        data_port: state.data_port.load(Ordering::Relaxed),
        platform: std::env::consts::OS.to_string(),
        protocol_version: 2,
        max_streams: MAX_FAST_STREAMS,
    })
}

async fn session_connect(
    State(state): State<AppState>,
    request: Request,
) -> Response {
    let remote_ip = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ci| ci.0.ip().to_string());

    let body_bytes = match axum::body::to_bytes(request.into_body(), 64 * 1024).await {
        Ok(b) => b,
        Err(e) => return (StatusCode::BAD_REQUEST, format!("invalid body: {e}")).into_response(),
    };
    let req: ConnectRequest = match serde_json::from_slice(&body_bytes) {
        Ok(r) => r,
        Err(e) => return (StatusCode::BAD_REQUEST, format!("invalid json: {e}")).into_response(),
    };

    if !state.pairing.is_paired(req.device_id).await {
        let token = generate_pairing_token();
        state
            .pairing
            .create_request(req.device_id, req.device_name.clone(), token, 65)
            .await;

        let (tx, rx) = oneshot::channel();
        state
            .pending_approvals
            .lock()
            .await
            .insert(req.device_id, tx);

        let summary = if req.file_count > 0 {
            format!(
                "{} file{} · {}",
                req.file_count,
                if req.file_count == 1 { "" } else { "s" },
                format_bytes(req.total_bytes)
            )
        } else {
            "Wants to connect".to_string()
        };

        state.emit(EngineEvent::PairingRequested {
            device_id: req.device_id,
            device_name: req.device_name.clone(),
            token: summary,
        });

        let accepted = match tokio::time::timeout(Duration::from_secs(60), rx).await {
            Ok(Ok(true)) => true,
            _ => {
                state.pending_approvals.lock().await.remove(&req.device_id);
                let _ = state.pairing.confirm(req.device_id, false).await;
                false
            }
        };

        if !accepted {
            return (StatusCode::FORBIDDEN, "receiver declined connection").into_response();
        }
    }

    let peer_address = remote_ip
        .or(req.address)
        .unwrap_or_default();

    state.emit(EngineEvent::DeviceConnected {
        device: DiscoveredDevice {
            device_id: req.device_id,
            name: req.device_name,
            address: peer_address,
            port: req.http_port,
            platform: req.platform,
            paired: true,
        },
        data_port: req.data_port,
    });

    Json(ConnectResponse {
        accepted: true,
        device_id: state.device_id,
        device_name: state.device_name.clone(),
        http_port: state.http_port.load(Ordering::Relaxed),
        data_port: state.data_port.load(Ordering::Relaxed),
        platform: std::env::consts::OS.to_string(),
    })
    .into_response()
}

async fn prepare_fast_transfer(
    State(state): State<AppState>,
    AxumPath(transfer_id): AxumPath<Uuid>,
    Json(req): Json<PrepareTransferRequest>,
) -> Response {
    let data_port = state.data_port.load(Ordering::Relaxed);
    if data_port == 0 {
        return (StatusCode::SERVICE_UNAVAILABLE, "fast data plane not active").into_response();
    }

    let safe_name = sanitize_filename(&req.filename);
    let staging_path = match safe_join(&state.paths.staging_dir(), &format!("{transfer_id}.part")) {
        Ok(p) => p,
        Err(e) => return (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    };
    let final_path = match unique_dest_path(&state.paths.received_files_dir(), &safe_name).await {
        Ok(p) => p,
        Err(e) => return (StatusCode::BAD_REQUEST, e).into_response(),
    };

    if let Some(parent) = staging_path.parent() {
        if let Err(e) = tokio::fs::create_dir_all(parent).await {
            return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
        }
    }

    let staging_clone = staging_path.clone();
    let total_size = req.total_size;
    let std_file = match tokio::task::spawn_blocking(move || -> std::io::Result<std::fs::File> {
        let f = std::fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(true)
            .open(&staging_clone)?;
        f.set_len(total_size)?;
        Ok(f)
    })
    .await
    {
        Ok(Ok(f)) => Arc::new(f),
        Ok(Err(e)) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };

    let stripe_count = req.stripe_count.clamp(1, MAX_FAST_STREAMS);
    let session = TransferSession::new(
        transfer_id,
        safe_name.clone(),
        total_size,
        TransferDirection::Receive,
    );
    let progress_stop = Arc::new(AtomicBool::new(false));

    let active = Arc::new(ActiveFastTransfer {
        transfer_id,
        safe_name: safe_name.clone(),
        staging_path,
        final_path,
        total_size,
        expected_stripes: stripe_count,
        sender_device_id: req.sender_device_id,
        sender_name: req.sender_name,
        started_at_unix: now_unix(),
        file: std_file,
        session: session.clone(),
        stripe_hashes: Arc::new(Mutex::new(HashMap::new())),
        progress_stop: progress_stop.clone(),
    });

    state
        .sessions
        .write()
        .await
        .insert(transfer_id, session.clone());
    state
        .fast_transfers
        .write()
        .await
        .insert(transfer_id, active);

    state.emit(EngineEvent::TransferStarted {
        transfer_id,
        file_name: safe_name,
        total_bytes: total_size,
        outgoing: false,
    });

    spawn_progress_emitter(state.clone(), session, progress_stop);

    Json(PrepareTransferResponse {
        transfer_id,
        data_port,
        stripe_count,
    })
    .into_response()
}

async fn commit_fast_transfer(
    State(state): State<AppState>,
    AxumPath(transfer_id): AxumPath<Uuid>,
    Json(req): Json<CommitTransferRequest>,
) -> Response {
    let transfer = state.fast_transfers.write().await.remove(&transfer_id);
    state.sessions.write().await.remove(&transfer_id);

    let Some(transfer) = transfer else {
        return (StatusCode::NOT_FOUND, "unknown fast transfer").into_response();
    };
    transfer.progress_stop.store(true, Ordering::Relaxed);

    if transfer.session.is_cancelled() {
        let _ = tokio::fs::remove_file(&transfer.staging_path).await;
        state.emit(EngineEvent::TransferFailed {
            transfer_id,
            error: "Transfer cancelled".into(),
            outgoing: false,
        });
        return (StatusCode::from_u16(499).unwrap(), "transfer cancelled").into_response();
    }

    let received_hashes = transfer.stripe_hashes.lock().await;
    if transfer.total_size > 0 {
        let bytes = transfer.session.bytes_transferred();
        if bytes != transfer.total_size {
            let _ = tokio::fs::remove_file(&transfer.staging_path).await;
            let msg = format!("incomplete transfer: got {bytes} of {} bytes", transfer.total_size);
            state.emit(EngineEvent::TransferFailed {
                transfer_id,
                error: msg.clone(),
                outgoing: false,
            });
            return (StatusCode::PARTIAL_CONTENT, msg).into_response();
        }
        if received_hashes.len() != req.stripe_hashes.len() {
            let _ = tokio::fs::remove_file(&transfer.staging_path).await;
            let msg = "stripe count mismatch".to_string();
            state.emit(EngineEvent::TransferFailed {
                transfer_id,
                error: msg.clone(),
                outgoing: false,
            });
            return (StatusCode::UNPROCESSABLE_ENTITY, msg).into_response();
        }
        for sh in &req.stripe_hashes {
            match received_hashes.get(&sh.index) {
                Some(actual) if actual == &sh.sha256 => {}
                Some(actual) => {
                    let _ = tokio::fs::remove_file(&transfer.staging_path).await;
                    let msg = format!(
                        "stripe {} checksum mismatch: expected {}, got {actual}",
                        sh.index, sh.sha256
                    );
                    state.emit(EngineEvent::TransferFailed {
                        transfer_id,
                        error: msg.clone(),
                        outgoing: false,
                    });
                    return (StatusCode::UNPROCESSABLE_ENTITY, msg).into_response();
                }
                None => {
                    let _ = tokio::fs::remove_file(&transfer.staging_path).await;
                    let msg = format!("missing stripe {}", sh.index);
                    state.emit(EngineEvent::TransferFailed {
                        transfer_id,
                        error: msg.clone(),
                        outgoing: false,
                    });
                    return (StatusCode::UNPROCESSABLE_ENTITY, msg).into_response();
                }
            }
        }
    }

    let ordered_hashes: Vec<(u32, String)> = req
        .stripe_hashes
        .iter()
        .map(|s| (s.index, s.sha256.clone()))
        .collect();
    drop(received_hashes);

    let file_to_sync = transfer.file.clone();
    let _ = tokio::task::spawn_blocking(move || file_to_sync.sync_data()).await;

    if let Err(e) = tokio::fs::rename(&transfer.staging_path, &transfer.final_path).await {
        state.emit(EngineEvent::TransferFailed {
            transfer_id,
            error: e.to_string(),
            outgoing: false,
        });
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }

    let digest = if ordered_hashes.is_empty() {
        Sha256Hasher::new().finalize_hex()
    } else {
        combine_stripe_hashes(&ordered_hashes)
    };

    let saved_path_str = transfer.final_path.to_string_lossy().into_owned();
    let _ = state
        .history
        .add(TransferRecord {
            id: transfer_id,
            file_name: transfer.safe_name.clone(),
            file_size_bytes: transfer.total_size,
            peer_device_id: transfer.sender_device_id,
            peer_name: transfer.sender_name.clone(),
            outgoing: false,
            status: TransferRecordStatus::Completed,
            sha256: Some(digest.clone()),
            started_at: transfer.started_at_unix,
            completed_at: now_unix(),
            saved_path: Some(transfer.final_path.clone()),
        })
        .await;

    state.emit(EngineEvent::TransferProgress {
        progress: transfer
            .session
            .progress(TransferStatus::Completed, None),
    });
    state.emit(EngineEvent::TransferCompleted {
        transfer_id,
        sha256: digest.clone(),
        saved_path: Some(transfer.final_path.clone()),
        outgoing: false,
    });

    Json(CommitTransferResponse {
        sha256: digest,
        saved_path: saved_path_str,
    })
    .into_response()
}

#[derive(Serialize)]
struct TransferStatusResponse {
    transfer_id: Uuid,
    bytes_received: u64,
    total_bytes: u64,
    status: TransferStatus,
}

async fn transfer_status(
    State(state): State<AppState>,
    AxumPath(transfer_id): AxumPath<Uuid>,
) -> Response {
    let sessions = state.sessions.read().await;
    match sessions.get(&transfer_id) {
        Some(session) => Json(TransferStatusResponse {
            transfer_id,
            bytes_received: session.bytes_transferred(),
            total_bytes: session.total_bytes,
            status: if session.is_paused() {
                TransferStatus::Paused
            } else {
                TransferStatus::InProgress
            },
        })
        .into_response(),
        None => (StatusCode::NOT_FOUND, "unknown transfer").into_response(),
    }
}

async fn receive_transfer(
    State(state): State<AppState>,
    AxumPath(transfer_id): AxumPath<Uuid>,
    headers: HeaderMap,
    request: Request,
) -> Response {
    let raw_filename = match headers
        .get("X-FileDrop-Filename")
        .and_then(|v| v.to_str().ok())
    {
        Some(name) => name.to_string(),
        None => return (StatusCode::BAD_REQUEST, "missing X-FileDrop-Filename").into_response(),
    };
    let total_size: u64 = match headers
        .get("X-FileDrop-Total-Size")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse().ok())
    {
        Some(size) => size,
        None => {
            return (StatusCode::BAD_REQUEST, "missing X-FileDrop-Total-Size").into_response()
        }
    };
    let expected_sha256 = headers
        .get("X-FileDrop-Sha256")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);

    let safe_name = sanitize_filename(&raw_filename);
    let staging_path = match safe_join(&state.paths.staging_dir(), &format!("{transfer_id}.part")) {
        Ok(p) => p,
        Err(e) => return (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    };
    let final_path = match unique_dest_path(&state.paths.received_files_dir(), &safe_name).await {
        Ok(p) => p,
        Err(e) => return (StatusCode::BAD_REQUEST, e).into_response(),
    };

    let resume_offset = parse_resume_offset(&headers).unwrap_or(0);

    if let Some(parent) = staging_path.parent() {
        if let Err(e) = tokio::fs::create_dir_all(parent).await {
            return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
        }
    }

    let mut file = match OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(resume_offset == 0)
        .open(&staging_path)
        .await
    {
        Ok(f) => f,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };
    if resume_offset == 0 && total_size > 0 {
        let _ = file.set_len(total_size).await;
    } else if resume_offset > 0 {
        if let Err(e) = file.seek(std::io::SeekFrom::Start(resume_offset)).await {
            return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
        }
    }

    let mut writer = BufWriter::with_capacity(FAST_CHUNK_SIZE, file);
    let started_at_unix = now_unix();
    let session = TransferSession::new(
        transfer_id,
        safe_name.clone(),
        total_size,
        TransferDirection::Receive,
    )
    .with_initial_bytes(resume_offset);
    state
        .sessions
        .write()
        .await
        .insert(transfer_id, session.clone());

    let progress_stop = Arc::new(AtomicBool::new(false));
    state.emit(EngineEvent::TransferStarted {
        transfer_id,
        file_name: safe_name.clone(),
        total_bytes: total_size,
        outgoing: false,
    });
    spawn_progress_emitter(state.clone(), session.clone(), progress_stop.clone());

    let mut hasher = Sha256Hasher::new();
    let mut stream = request.into_body().into_data_stream();
    let mut written: u64 = resume_offset;

    while let Some(chunk) = stream.next().await {
        let chunk = match chunk {
            Ok(c) => c,
            Err(e) => {
                progress_stop.store(true, Ordering::Relaxed);
                state.sessions.write().await.remove(&transfer_id);
                state.emit(EngineEvent::TransferFailed {
                    transfer_id,
                    error: format!("stream error: {e}"),
                    outgoing: false,
                });
                return (StatusCode::BAD_REQUEST, format!("stream error: {e}")).into_response();
            }
        };
        if session.is_cancelled() {
            progress_stop.store(true, Ordering::Relaxed);
            state.sessions.write().await.remove(&transfer_id);
            let _ = tokio::fs::remove_file(&staging_path).await;
            state.emit(EngineEvent::TransferFailed {
                transfer_id,
                error: "Transfer cancelled".into(),
                outgoing: false,
            });
            return (StatusCode::from_u16(499).unwrap(), "transfer cancelled").into_response();
        }
        while session.is_paused() {
            tokio::time::sleep(Duration::from_millis(80)).await;
        }

        hasher.update(&chunk);
        if let Err(e) = writer.write_all(&chunk).await {
            progress_stop.store(true, Ordering::Relaxed);
            state.sessions.write().await.remove(&transfer_id);
            state.emit(EngineEvent::TransferFailed {
                transfer_id,
                error: e.to_string(),
                outgoing: false,
            });
            return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
        }
        written += chunk.len() as u64;
        session.add_bytes(chunk.len() as u64);
    }

    progress_stop.store(true, Ordering::Relaxed);

    if let Err(e) = writer.flush().await {
        state.sessions.write().await.remove(&transfer_id);
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }
    drop(writer);

    if written != total_size {
        state.sessions.write().await.remove(&transfer_id);
        return (
            StatusCode::PARTIAL_CONTENT,
            format!("received {written} of {total_size} bytes; resumable"),
        )
            .into_response();
    }

    let actual_digest = if resume_offset == 0 {
        hasher.finalize_hex()
    } else {
        match crate::security::sha256_file(&staging_path).await {
            Ok(h) => h,
            Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
        }
    };

    if let Some(expected) = &expected_sha256 {
        if &actual_digest != expected {
            state.sessions.write().await.remove(&transfer_id);
            let _ = tokio::fs::remove_file(&staging_path).await;
            state.emit(EngineEvent::TransferFailed {
                transfer_id,
                error: "checksum mismatch".into(),
                outgoing: false,
            });
            return (
                StatusCode::UNPROCESSABLE_ENTITY,
                format!("checksum mismatch: expected {expected}, got {actual_digest}"),
            )
                .into_response();
        }
    }

    if let Err(e) = tokio::fs::rename(&staging_path, &final_path).await {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }

    state.sessions.write().await.remove(&transfer_id);
    let _ = state
        .history
        .add(TransferRecord {
            id: transfer_id,
            file_name: safe_name,
            file_size_bytes: total_size,
            peer_device_id: Uuid::nil(),
            peer_name: "Nearby device".into(),
            outgoing: false,
            status: TransferRecordStatus::Completed,
            sha256: Some(actual_digest.clone()),
            started_at: started_at_unix,
            completed_at: now_unix(),
            saved_path: Some(final_path.clone()),
        })
        .await;

    state.emit(EngineEvent::TransferCompleted {
        transfer_id,
        sha256: actual_digest,
        saved_path: Some(final_path),
        outgoing: false,
    });

    (StatusCode::OK, "transfer complete").into_response()
}

fn spawn_progress_emitter(
    state: AppState,
    session: TransferSession,
    stop: Arc<AtomicBool>,
) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_millis(120));
        while !stop.load(Ordering::Relaxed) {
            interval.tick().await;
            if stop.load(Ordering::Relaxed) {
                break;
            }
            let status = if session.is_paused() {
                TransferStatus::Paused
            } else {
                TransferStatus::InProgress
            };
            state.emit(EngineEvent::TransferProgress {
                progress: session.progress(status, None),
            });
        }
    });
}

async fn unique_dest_path(dir: &Path, safe_name: &str) -> std::result::Result<PathBuf, String> {
    let base_path = safe_join(dir, safe_name).map_err(|e| e.to_string())?;
    if !tokio::fs::try_exists(&base_path).await.unwrap_or(false) {
        return Ok(base_path);
    }
    let stem = Path::new(safe_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(safe_name);
    let ext = Path::new(safe_name)
        .extension()
        .and_then(|s| s.to_str());
    for i in 1..=9999u32 {
        let candidate = match ext {
            Some(e) => format!("{stem} ({i}).{e}"),
            None => format!("{stem} ({i})"),
        };
        let path = safe_join(dir, &candidate).map_err(|e| e.to_string())?;
        if !tokio::fs::try_exists(&path).await.unwrap_or(false) {
            return Ok(path);
        }
    }
    Ok(base_path)
}

fn parse_resume_offset(headers: &HeaderMap) -> Option<u64> {
    let raw = headers.get("Content-Range")?.to_str().ok()?;
    let after_bytes = raw.strip_prefix("bytes ")?;
    let start = after_bytes.split('-').next()?;
    start.parse().ok()
}

fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b < KB {
        format!("{bytes} B")
    } else if b < MB {
        format!("{:.1} KB", b / KB)
    } else if b < GB {
        format!("{:.1} MB", b / MB)
    } else {
        format!("{:.2} GB", b / GB)
    }
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}
