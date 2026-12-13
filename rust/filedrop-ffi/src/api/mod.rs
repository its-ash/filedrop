use crate::events::FileDropEvent;
use crate::frb_generated::StreamSink;
use crate::runtime::runtime;
use filedrop_core::discovery::DiscoveredDevice;
use filedrop_core::networking::{ConnectionMode, PlatformDirectCapability};
use filedrop_core::pairing::QrPairingPayload;
use filedrop_core::storage::{TransferRecord, TransferRecordStatus};
use filedrop_core::transfer::{
    bind_tuned_listener, probe_peer_info, request_session_connect, send_file_optimal,
    serve_fast_data_plane, ConnectRequest, EngineEvent, QueuedTransfer, TransferDirection,
    TransferProgress, TransferSession, TransferStatus,
};
use filedrop_core::FileDropEngine;
use flutter_rust_bridge::frb;
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use uuid::Uuid;

#[frb(init)]
pub fn init_app() {
    flutter_rust_bridge::setup_default_user_utils();
}

pub async fn subscribe_events(sink: StreamSink<FileDropEventDto>) -> Result<(), String> {
    let mut rx = runtime().events_tx.subscribe();
    loop {
        match rx.recv().await {
            Ok(event) => {
                if sink.add(FileDropEventDto::from(event)).is_err() {
                    break;
                }
            }
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
        }
    }
    Ok(())
}

pub async fn init_engine(device_name: String, app_data_dir: String) -> Result<Uuid, String> {
    let _ = tracing_subscriber::fmt::try_init();

    let engine = FileDropEngine::init(device_name, PathBuf::from(app_data_dir))
        .await
        .map_err(|e| e.to_string())?;
    let device_id = engine.device_id;
    let mut core_rx = engine.event_tx.subscribe();

    runtime()
        .engine
        .set(Arc::new(engine))
        .map_err(|_| "engine already initialized".to_string())?;

    tokio::spawn(async move {
        loop {
            match core_rx.recv().await {
                Ok(ev) => {
                    if let EngineEvent::DeviceConnected {
                        ref device,
                        data_port,
                    } = ev
                    {
                        if data_port != 0 {
                            runtime()
                                .peer_data_ports
                                .write()
                                .await
                                .insert(device.device_id, data_port);
                        }
                        runtime()
                            .peer_names
                            .write()
                            .await
                            .insert(device.device_id, device.name.clone());
                    }
                    runtime().emit(convert_engine_event(ev));
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    Ok(device_id)
}

fn convert_engine_event(ev: EngineEvent) -> FileDropEvent {
    match ev {
        EngineEvent::PairingRequested {
            device_id,
            device_name,
            token,
        } => FileDropEvent::PairingRequested {
            device_id,
            device_name,
            token,
        },
        EngineEvent::DeviceConnected { device, data_port } => {
            FileDropEvent::DeviceConnected { device, data_port }
        }
        EngineEvent::TransferStarted {
            transfer_id,
            file_name,
            total_bytes,
            outgoing,
        } => FileDropEvent::TransferStarted {
            transfer_id,
            file_name,
            total_bytes,
            outgoing,
        },
        EngineEvent::TransferProgress { progress } => FileDropEvent::TransferProgress { progress },
        EngineEvent::TransferCompleted {
            transfer_id,
            sha256,
            saved_path,
            outgoing,
        } => FileDropEvent::TransferCompleted {
            transfer_id,
            sha256,
            saved_path: saved_path.map(|p| p.to_string_lossy().into_owned()),
            outgoing,
        },
        EngineEvent::TransferFailed {
            transfer_id,
            error,
            outgoing,
        } => FileDropEvent::TransferFailed {
            transfer_id,
            error,
            outgoing,
        },
    }
}

fn engine() -> Result<Arc<FileDropEngine>, String> {
    runtime()
        .engine
        .get()
        .cloned()
        .ok_or_else(|| "engine not initialized; call init_engine first".to_string())
}

pub async fn start_server() -> Result<ResolvedEndpointDto, String> {
    let eng = engine()?;
    let port = filedrop_core::networking::pick_server_port().map_err(|e| e.to_string())?;
    let data_port = filedrop_core::networking::pick_data_port().map_err(|e| e.to_string())?;

    let http_listener = bind_tuned_listener(port).map_err(|e| e.to_string())?;
    let local_addr = http_listener.local_addr().map_err(|e| e.to_string())?;
    let data_listener = bind_tuned_listener(data_port).map_err(|e| e.to_string())?;
    let actual_data_port = data_listener
        .local_addr()
        .map_err(|e| e.to_string())?
        .port();

    eng.set_ports(local_addr.port(), actual_data_port);
    let state = eng.app_state();
    let router = eng.router();

    let (http_tx, http_rx) = tokio::sync::oneshot::channel();
    *runtime().server_shutdown.lock().await = Some(http_tx);

    let (data_tx, data_rx) = tokio::sync::oneshot::channel();
    *runtime().data_server_shutdown.lock().await = Some(data_tx);

    tokio::spawn(async move {
        serve_fast_data_plane(data_listener, state, data_rx).await;
    });

    tokio::spawn(async move {
        let graceful = axum::serve(
            http_listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(async {
            let _ = http_rx.await;
        });
        if let Err(e) = graceful.await {
            tracing::error!("filedrop server error: {e}");
        }
    });

    let addresses = filedrop_core::networking::local_ipv4_addresses().unwrap_or_default();
    let address = addresses
        .first()
        .map(|a| a.to_string())
        .unwrap_or_else(|| local_addr.ip().to_string());

    Ok(ResolvedEndpointDto {
        address,
        port: local_addr.port(),
        data_port: actual_data_port,
    })
}

pub async fn stop_server() -> Result<(), String> {
    if let Some(tx) = runtime().server_shutdown.lock().await.take() {
        let _ = tx.send(());
    }
    if let Some(tx) = runtime().data_server_shutdown.lock().await.take() {
        let _ = tx.send(());
    }
    if let Ok(eng) = engine() {
        eng.set_ports(0, 0);
    }
    Ok(())
}

pub async fn start_discovery(self_device: DiscoveredDeviceDto) -> Result<(), String> {
    if let Some(prev) = runtime().discovery.lock().await.take() {
        let _ = prev.stop().await;
    }
    let service = Arc::new(
        filedrop_core::discovery::DiscoveryService::new("filedrop").map_err(|e| e.to_string())?,
    );
    let (tx, mut rx) = tokio::sync::mpsc::channel(32);

    service
        .start(self_device.into(), tx)
        .await
        .map_err(|e| e.to_string())?;

    *runtime().discovery.lock().await = Some(service);

    tokio::spawn(async move {
        while let Some(device) = rx.recv().await {
            runtime()
                .peer_names
                .write()
                .await
                .insert(device.device_id, device.name.clone());
            runtime().emit(FileDropEvent::DeviceDiscovered { device });
        }
    });

    Ok(())
}

pub async fn stop_discovery() -> Result<(), String> {
    if let Some(service) = runtime().discovery.lock().await.take() {
        service.stop().await.map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub async fn get_nearby_devices() -> Result<Vec<DiscoveredDeviceDto>, String> {
    match runtime().discovery.lock().await.as_ref() {
        Some(service) => Ok(service
            .nearby_devices()
            .await
            .into_iter()
            .map(DiscoveredDeviceDto::from)
            .collect()),
        None => Ok(Vec::new()),
    }
}

pub async fn probe_peer(address: String, port: u16) -> Result<DiscoveredDeviceDto, String> {
    let ports: Vec<u16> = if port != 0 {
        vec![port]
    } else {
        (filedrop_core::networking::DEFAULT_PORT..=filedrop_core::networking::DEFAULT_PORT + 5)
            .collect()
    };

    let mut last_err = String::from("peer unreachable");
    for p in ports {
        let addr: SocketAddr = format!("{address}:{p}")
            .parse()
            .map_err(|e| format!("invalid peer address: {e}"))?;
        match probe_peer_info(addr).await {
            Ok(info) => {
                let actual_port = if info.http_port != 0 { info.http_port } else { p };
                if info.data_port != 0 {
                    runtime()
                        .peer_data_ports
                        .write()
                        .await
                        .insert(info.device_id, info.data_port);
                }
                runtime()
                    .peer_names
                    .write()
                    .await
                    .insert(info.device_id, info.name.clone());
                let paired = engine()
                    .map(|e| e.pairing.clone())
                    .ok();
                let is_paired = match paired {
                    Some(pm) => pm.is_paired(info.device_id).await,
                    None => false,
                };
                return Ok(DiscoveredDeviceDto {
                    device_id: info.device_id,
                    name: info.name,
                    address,
                    port: actual_port,
                    platform: info.platform,
                    paired: is_paired,
                });
            }
            Err(e) => {
                last_err = e.to_string();
            }
        }
    }
    Err(last_err)
}

pub async fn connect_peer(
    peer_address: String,
    peer_port: u16,
    file_count: u32,
    total_bytes: u64,
) -> Result<DiscoveredDeviceDto, String> {
    let eng = engine()?;
    let addr: SocketAddr = format!("{peer_address}:{peer_port}")
        .parse()
        .map_err(|e| format!("invalid peer address: {e}"))?;

    let local_ip = filedrop_core::networking::local_ipv4_addresses()
        .ok()
        .and_then(|v| v.into_iter().next())
        .map(|ip| ip.to_string());

    let req = ConnectRequest {
        device_id: eng.device_id,
        device_name: eng.device_name.clone(),
        address: local_ip,
        http_port: eng.http_port.load(Ordering::Relaxed),
        data_port: eng.data_port.load(Ordering::Relaxed),
        platform: std::env::consts::OS.to_string(),
        file_count,
        total_bytes,
    };

    let resp = request_session_connect(addr, &req)
        .await
        .map_err(|e| e.to_string())?;

    if !resp.accepted {
        return Err("Receiver declined the connection.".into());
    }

    if resp.data_port != 0 {
        runtime()
            .peer_data_ports
            .write()
            .await
            .insert(resp.device_id, resp.data_port);
    }
    runtime()
        .peer_names
        .write()
        .await
        .insert(resp.device_id, resp.device_name.clone());

    let token = filedrop_core::pairing::generate_pairing_token();
    eng.pairing
        .create_request(resp.device_id, resp.device_name.clone(), token, 3600)
        .await;
    let _ = eng.pairing.confirm(resp.device_id, true).await;

    let actual_port = if resp.http_port != 0 {
        resp.http_port
    } else {
        peer_port
    };
    let device = DiscoveredDevice {
        device_id: resp.device_id,
        name: resp.device_name,
        address: peer_address,
        port: actual_port,
        platform: resp.platform,
        paired: true,
    };

    Ok(DiscoveredDeviceDto::from(device))
}

pub async fn pair_device(
    peer_device_id: Uuid,
    peer_name: String,
) -> Result<QrPairingPayloadDto, String> {
    let eng = engine()?;
    let token = filedrop_core::pairing::generate_pairing_token();
    eng.pairing
        .create_request(peer_device_id, peer_name.clone(), token.clone(), 300)
        .await;

    runtime().emit(FileDropEvent::PairingRequested {
        device_id: peer_device_id,
        device_name: peer_name,
        token: token.clone(),
    });

    let addresses = filedrop_core::networking::local_ipv4_addresses().unwrap_or_default();
    let address = addresses
        .first()
        .map(|a| a.to_string())
        .unwrap_or_default();

    let port = {
        let p = eng.http_port.load(Ordering::Relaxed);
        if p != 0 {
            p
        } else {
            filedrop_core::networking::DEFAULT_PORT
        }
    };

    Ok(QrPairingPayloadDto {
        version: 1,
        device_id: eng.device_id,
        device_name: eng.device_name.clone(),
        address,
        port,
        token,
        expires_at: chrono_now_plus_secs(300),
    })
}

pub async fn send_files(
    peer_address: String,
    peer_port: u16,
    peer_device_id: Uuid,
    file_paths: Vec<String>,
) -> Result<Vec<Uuid>, String> {
    let eng = engine()?;
    let addr: SocketAddr = format!("{peer_address}:{peer_port}")
        .parse()
        .map_err(|e| format!("invalid peer address: {e}"))?;

    let mut ids = Vec::with_capacity(file_paths.len());
    for path_str in file_paths {
        let path = PathBuf::from(&path_str);
        let metadata = tokio::fs::metadata(&path)
            .await
            .map_err(|e| format!("cannot read {path_str}: {e}"))?;
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("unnamed_file")
            .to_string();

        let transfer_id = Uuid::new_v4();
        ids.push(transfer_id);

        eng.queue
            .enqueue(QueuedTransfer {
                id: transfer_id,
                file_path: path,
                file_name,
                total_bytes: metadata.len(),
                peer_device_id,
                direction: TransferDirection::Send,
                status: TransferStatus::Queued,
            })
            .await;

        let eng_clone = eng.clone();
        tokio::spawn(async move {
            run_queued_send(eng_clone, addr).await;
        });
    }

    Ok(ids)
}

async fn run_queued_send(eng: Arc<FileDropEngine>, addr: SocketAddr) {
    let Some((queued, session, _permit)) = eng.queue.next().await else {
        return;
    };

    let transfer_id = queued.id;
    let path = queued.file_path;
    let file_name = queued.file_name;
    let total_bytes = queued.total_bytes;
    let peer_device_id = queued.peer_device_id;
    let started_at = now_unix();

    let data_port = runtime()
        .peer_data_ports
        .read()
        .await
        .get(&peer_device_id)
        .copied();
    let peer_name = runtime()
        .peer_names
        .read()
        .await
        .get(&peer_device_id)
        .cloned()
        .unwrap_or_else(|| addr.ip().to_string());

    runtime().emit(FileDropEvent::TransferStarted {
        transfer_id,
        file_name: file_name.clone(),
        total_bytes,
        outgoing: true,
    });

    let stop_progress = Arc::new(AtomicBool::new(false));
    let progress_handle = spawn_send_progress_emitter(session.clone(), stop_progress.clone());

    let result = send_file_optimal(
        addr,
        data_port,
        transfer_id,
        &path,
        eng.device_id,
        &eng.device_name,
        &session,
    )
    .await;

    stop_progress.store(true, Ordering::Relaxed);
    let _ = progress_handle.await;

    match result {
        Ok(sha256) => {
            let _ = eng
                .history
                .add(TransferRecord {
                    id: transfer_id,
                    file_name,
                    file_size_bytes: total_bytes,
                    peer_device_id,
                    peer_name,
                    outgoing: true,
                    status: TransferRecordStatus::Completed,
                    sha256: if sha256.is_empty() {
                        None
                    } else {
                        Some(sha256.clone())
                    },
                    started_at,
                    completed_at: now_unix(),
                    saved_path: None,
                })
                .await;
            runtime().emit(FileDropEvent::TransferProgress {
                progress: session.progress(TransferStatus::Completed, None),
            });
            runtime().emit(FileDropEvent::TransferCompleted {
                transfer_id,
                sha256,
                saved_path: None,
                outgoing: true,
            });
        }
        Err(e) => {
            let err_str = e.to_string();
            let status = if session.is_cancelled() {
                TransferRecordStatus::Cancelled
            } else {
                TransferRecordStatus::Failed
            };
            let _ = eng
                .history
                .add(TransferRecord {
                    id: transfer_id,
                    file_name,
                    file_size_bytes: total_bytes,
                    peer_device_id,
                    peer_name,
                    outgoing: true,
                    status,
                    sha256: None,
                    started_at,
                    completed_at: now_unix(),
                    saved_path: None,
                })
                .await;
            runtime().emit(FileDropEvent::TransferFailed {
                transfer_id,
                error: err_str,
                outgoing: true,
            });
        }
    }

    eng.queue.mark_finished(transfer_id).await;
}

fn spawn_send_progress_emitter(
    session: TransferSession,
    stop: Arc<AtomicBool>,
) -> tokio::task::JoinHandle<()> {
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
            runtime().emit(FileDropEvent::TransferProgress {
                progress: session.progress(status, None),
            });
        }
    })
}

pub async fn accept_transfer(transfer_id: Uuid) -> Result<(), String> {
    let eng = engine()?;
    let _ = eng.pairing.confirm(transfer_id, true).await;
    eng.app_state().resolve_approval(transfer_id, true).await;
    Ok(())
}

pub async fn reject_transfer(transfer_id: Uuid) -> Result<(), String> {
    let eng = engine()?;
    let _ = eng.pairing.confirm(transfer_id, false).await;
    eng.app_state().resolve_approval(transfer_id, false).await;
    Ok(())
}

async fn find_any_session(eng: &FileDropEngine, transfer_id: Uuid) -> Option<TransferSession> {
    if let Some(s) = eng.queue.find_session(transfer_id).await {
        return Some(s);
    }
    eng.sessions.read().await.get(&transfer_id).cloned()
}

pub async fn pause_transfer(transfer_id: Uuid) -> Result<(), String> {
    let eng = engine()?;
    match find_any_session(&eng, transfer_id).await {
        Some(session) => {
            session.pause();
            runtime().emit(FileDropEvent::TransferPaused { transfer_id });
            Ok(())
        }
        None => Err(format!("transfer {transfer_id} not active")),
    }
}

pub async fn resume_transfer(transfer_id: Uuid) -> Result<(), String> {
    let eng = engine()?;
    match find_any_session(&eng, transfer_id).await {
        Some(session) => {
            session.resume();
            Ok(())
        }
        None => Err(format!("transfer {transfer_id} not active")),
    }
}

pub async fn cancel_transfer(transfer_id: Uuid) -> Result<(), String> {
    let eng = engine()?;
    match find_any_session(&eng, transfer_id).await {
        Some(session) => {
            session.cancel();
            Ok(())
        }
        None => Err(format!("transfer {transfer_id} not active")),
    }
}

pub async fn get_transfer_status(transfer_id: Uuid) -> Result<TransferProgressDto, String> {
    let eng = engine()?;
    find_any_session(&eng, transfer_id)
        .await
        .map(|s| TransferProgressDto::from(s.progress(TransferStatus::InProgress, None)))
        .ok_or_else(|| format!("transfer {transfer_id} not found"))
}

pub async fn get_transfer_history() -> Result<Vec<TransferRecordDto>, String> {
    let eng = engine()?;
    Ok(eng
        .history
        .list()
        .await
        .into_iter()
        .map(TransferRecordDto::from)
        .collect())
}

pub async fn platform_direct_capability(target_os: String) -> PlatformDirectCapabilityDto {
    PlatformDirectCapabilityDto::from(ConnectionMode::platform_capability(&target_os))
}

pub async fn check_usable_lan() -> Result<Option<String>, String> {
    filedrop_core::networking::usable_lan_ipv4()
        .map(|opt| opt.map(|ip| ip.to_string()))
        .map_err(|e| e.to_string())
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn chrono_now_plus_secs(secs: i64) -> i64 {
    now_unix() + secs
}

// --- DTOs -------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolvedEndpointDto {
    pub address: String,
    pub port: u16,
    pub data_port: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveredDeviceDto {
    pub device_id: Uuid,
    pub name: String,
    pub address: String,
    pub port: u16,
    pub platform: String,
    pub paired: bool,
}

impl From<DiscoveredDeviceDto> for DiscoveredDevice {
    fn from(dto: DiscoveredDeviceDto) -> Self {
        DiscoveredDevice {
            device_id: dto.device_id,
            name: dto.name,
            address: dto.address,
            port: dto.port,
            platform: dto.platform,
            paired: dto.paired,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QrPairingPayloadDto {
    pub version: u8,
    pub device_id: Uuid,
    pub device_name: String,
    pub address: String,
    pub port: u16,
    pub token: String,
    pub expires_at: i64,
}

impl From<QrPairingPayloadDto> for QrPairingPayload {
    fn from(dto: QrPairingPayloadDto) -> Self {
        QrPairingPayload {
            version: dto.version,
            device_id: dto.device_id,
            device_name: dto.device_name,
            address: dto.address,
            port: dto.port,
            token: dto.token,
            expires_at: dto.expires_at,
        }
    }
}

impl From<DiscoveredDevice> for DiscoveredDeviceDto {
    fn from(d: DiscoveredDevice) -> Self {
        DiscoveredDeviceDto {
            device_id: d.device_id,
            name: d.name,
            address: d.address,
            port: d.port,
            platform: d.platform,
            paired: d.paired,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransferStatusDto {
    Queued,
    Connecting,
    InProgress,
    Paused,
    Completed,
    Failed,
    Cancelled,
}

impl From<TransferStatus> for TransferStatusDto {
    fn from(s: TransferStatus) -> Self {
        match s {
            TransferStatus::Queued => Self::Queued,
            TransferStatus::Connecting => Self::Connecting,
            TransferStatus::InProgress => Self::InProgress,
            TransferStatus::Paused => Self::Paused,
            TransferStatus::Completed => Self::Completed,
            TransferStatus::Failed => Self::Failed,
            TransferStatus::Cancelled => Self::Cancelled,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferProgressDto {
    pub transfer_id: Uuid,
    pub file_name: String,
    pub bytes_transferred: u64,
    pub total_bytes: u64,
    pub status: TransferStatusDto,
    pub bytes_per_sec: f64,
    pub error: Option<String>,
    pub outgoing: bool,
}

impl From<TransferProgress> for TransferProgressDto {
    fn from(p: TransferProgress) -> Self {
        TransferProgressDto {
            transfer_id: p.transfer_id,
            file_name: p.file_name,
            bytes_transferred: p.bytes_transferred,
            total_bytes: p.total_bytes,
            status: p.status.into(),
            bytes_per_sec: p.bytes_per_sec,
            error: p.error,
            outgoing: p.outgoing,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransferRecordStatusDto {
    Completed,
    Failed,
    Cancelled,
}

impl From<TransferRecordStatus> for TransferRecordStatusDto {
    fn from(s: TransferRecordStatus) -> Self {
        match s {
            TransferRecordStatus::Completed => Self::Completed,
            TransferRecordStatus::Failed => Self::Failed,
            TransferRecordStatus::Cancelled => Self::Cancelled,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferRecordDto {
    pub id: Uuid,
    pub file_name: String,
    pub file_size_bytes: u64,
    pub peer_device_id: Uuid,
    pub peer_name: String,
    pub outgoing: bool,
    pub status: TransferRecordStatusDto,
    pub sha256: Option<String>,
    pub started_at: i64,
    pub completed_at: i64,
    pub saved_path: Option<String>,
}

impl From<TransferRecord> for TransferRecordDto {
    fn from(r: TransferRecord) -> Self {
        TransferRecordDto {
            id: r.id,
            file_name: r.file_name,
            file_size_bytes: r.file_size_bytes,
            peer_device_id: r.peer_device_id,
            peer_name: r.peer_name,
            outgoing: r.outgoing,
            status: r.status.into(),
            sha256: r.sha256,
            started_at: r.started_at,
            completed_at: r.completed_at,
            saved_path: r.saved_path.map(|p| p.to_string_lossy().into_owned()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConnectionModeDto {
    ExistingLan,
    LocalOnlyHotspot,
    WifiDirect,
}

impl From<ConnectionMode> for ConnectionModeDto {
    fn from(m: ConnectionMode) -> Self {
        match m {
            ConnectionMode::ExistingLan => Self::ExistingLan,
            ConnectionMode::LocalOnlyHotspot => Self::LocalOnlyHotspot,
            ConnectionMode::WifiDirect => Self::WifiDirect,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum PlatformDirectCapabilityDto {
    Available {
        mode: ConnectionModeDto,
    },
    RequiresPlatformChannel {
        mode: ConnectionModeDto,
        reason: String,
    },
    Unsupported,
}

impl From<PlatformDirectCapability> for PlatformDirectCapabilityDto {
    fn from(c: PlatformDirectCapability) -> Self {
        match c {
            PlatformDirectCapability::Available { mode } => {
                Self::Available { mode: mode.into() }
            }
            PlatformDirectCapability::RequiresPlatformChannel { mode, reason } => {
                Self::RequiresPlatformChannel {
                    mode: mode.into(),
                    reason,
                }
            }
            PlatformDirectCapability::Unsupported => Self::Unsupported,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum FileDropEventDto {
    DeviceDiscovered {
        device: DiscoveredDeviceDto,
    },
    DeviceConnected {
        device: DiscoveredDeviceDto,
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
        progress: TransferProgressDto,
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

impl From<FileDropEvent> for FileDropEventDto {
    fn from(e: FileDropEvent) -> Self {
        match e {
            FileDropEvent::DeviceDiscovered { device } => Self::DeviceDiscovered {
                device: device.into(),
            },
            FileDropEvent::DeviceConnected { device, data_port } => Self::DeviceConnected {
                device: device.into(),
                data_port,
            },
            FileDropEvent::PairingRequested {
                device_id,
                device_name,
                token,
            } => Self::PairingRequested {
                device_id,
                device_name,
                token,
            },
            FileDropEvent::TransferStarted {
                transfer_id,
                file_name,
                total_bytes,
                outgoing,
            } => Self::TransferStarted {
                transfer_id,
                file_name,
                total_bytes,
                outgoing,
            },
            FileDropEvent::TransferProgress { progress } => Self::TransferProgress {
                progress: progress.into(),
            },
            FileDropEvent::TransferPaused { transfer_id } => {
                Self::TransferPaused { transfer_id }
            }
            FileDropEvent::TransferCompleted {
                transfer_id,
                sha256,
                saved_path,
                outgoing,
            } => Self::TransferCompleted {
                transfer_id,
                sha256,
                saved_path,
                outgoing,
            },
            FileDropEvent::TransferFailed {
                transfer_id,
                error,
                outgoing,
            } => Self::TransferFailed {
                transfer_id,
                error,
                outgoing,
            },
            FileDropEvent::DeviceDisconnected { device_id } => {
                Self::DeviceDisconnected { device_id }
            }
        }
    }
}
