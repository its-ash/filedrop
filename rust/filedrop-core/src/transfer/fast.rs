use super::server::AppState;
use super::session::TransferSession;
use crate::error::{FileDropError, Result};
use crate::security::Sha256Hasher;
use serde::{Deserialize, Serialize};
use socket2::{Domain, Protocol, Socket, Type};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::sync::{mpsc, oneshot, Mutex};
use tokio::task::JoinSet;
use uuid::Uuid;

pub const SOCKET_BUF_SIZE: usize = 4 * 1024 * 1024;
pub const FAST_CHUNK_SIZE: usize = 2 * 1024 * 1024;
pub const MAX_FAST_STREAMS: u32 = 4;

const MULTI_STREAM_2_THRESHOLD: u64 = 2 * 1024 * 1024;
const MULTI_STREAM_4_THRESHOLD: u64 = 16 * 1024 * 1024;
const STRIPE_MAGIC: [u8; 4] = *b"FDS2";
const STRIPE_HEADER_LEN: usize = 40;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrepareTransferRequest {
    pub filename: String,
    pub total_size: u64,
    pub sender_device_id: Uuid,
    pub sender_name: String,
    pub stripe_count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrepareTransferResponse {
    pub transfer_id: Uuid,
    pub data_port: u16,
    pub stripe_count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommitTransferRequest {
    pub stripe_hashes: Vec<StripeHash>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StripeHash {
    pub index: u32,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommitTransferResponse {
    pub sha256: String,
    pub saved_path: String,
}

pub struct ActiveFastTransfer {
    pub transfer_id: Uuid,
    pub safe_name: String,
    pub staging_path: PathBuf,
    pub final_path: PathBuf,
    pub total_size: u64,
    pub expected_stripes: u32,
    pub sender_device_id: Uuid,
    pub sender_name: String,
    pub started_at_unix: i64,
    pub file: Arc<std::fs::File>,
    pub session: TransferSession,
    pub stripe_hashes: Arc<Mutex<HashMap<u32, String>>>,
    pub progress_stop: Arc<AtomicBool>,
}

pub fn choose_stripe_count(total_size: u64) -> u32 {
    if total_size >= MULTI_STREAM_4_THRESHOLD {
        MAX_FAST_STREAMS
    } else if total_size >= MULTI_STREAM_2_THRESHOLD {
        2
    } else {
        1
    }
}

pub fn bind_tuned_listener(port: u16) -> std::io::Result<TcpListener> {
    let sock = Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP))?;
    sock.set_reuse_address(true)?;
    let _ = sock.set_recv_buffer_size(SOCKET_BUF_SIZE);
    let _ = sock.set_send_buffer_size(SOCKET_BUF_SIZE);
    let _ = sock.set_tcp_nodelay(true);
    let addr: SocketAddr = ([0, 0, 0, 0], port).into();
    sock.bind(&addr.into())?;
    sock.listen(128)?;
    sock.set_nonblocking(true)?;
    TcpListener::from_std(sock.into())
}

pub async fn connect_tuned_stream(addr: SocketAddr) -> std::io::Result<TcpStream> {
    let sock = match addr {
        SocketAddr::V4(_) => TcpSocket::new_v4()?,
        SocketAddr::V6(_) => TcpSocket::new_v6()?,
    };
    let _ = sock.set_send_buffer_size(SOCKET_BUF_SIZE as u32);
    let _ = sock.set_recv_buffer_size(SOCKET_BUF_SIZE as u32);
    let _ = sock.set_nodelay(true);
    let stream = sock.connect(addr).await?;
    let _ = stream.set_nodelay(true);
    Ok(stream)
}

pub fn combine_stripe_hashes(hashes: &[(u32, String)]) -> String {
    if hashes.len() == 1 {
        return hashes[0].1.clone();
    }
    let mut ordered = hashes.to_vec();
    ordered.sort_by_key(|(idx, _)| *idx);
    let mut hasher = Sha256Hasher::new();
    for (idx, h) in &ordered {
        hasher.update(&idx.to_be_bytes());
        hasher.update(h.as_bytes());
    }
    hasher.finalize_hex()
}

pub async fn serve_fast_data_plane(
    listener: TcpListener,
    state: AppState,
    mut shutdown_rx: oneshot::Receiver<()>,
) {
    loop {
        tokio::select! {
            _ = &mut shutdown_rx => break,
            accepted = listener.accept() => {
                let Ok((stream, _peer)) = accepted else { continue };
                let _ = stream.set_nodelay(true);
                let state = state.clone();
                tokio::spawn(async move {
                    if let Err(e) = handle_fast_stripe(stream, state).await {
                        tracing::debug!("fast stripe ended: {e}");
                    }
                });
            }
        }
    }
}

async fn handle_fast_stripe(mut stream: TcpStream, state: AppState) -> Result<()> {
    let mut hdr = [0u8; STRIPE_HEADER_LEN];
    stream.read_exact(&mut hdr).await?;
    if hdr[0..4] != STRIPE_MAGIC {
        let _ = stream.write_all(&[1u8]).await;
        return Err(FileDropError::Network("invalid fast-stream header magic".into()));
    }

    let mut id_bytes = [0u8; 16];
    id_bytes.copy_from_slice(&hdr[4..20]);
    let transfer_id = Uuid::from_bytes(id_bytes);
    let stripe_index = u32::from_be_bytes([hdr[20], hdr[21], hdr[22], hdr[23]]);
    let offset = u64::from_be_bytes([
        hdr[24], hdr[25], hdr[26], hdr[27], hdr[28], hdr[29], hdr[30], hdr[31],
    ]);
    let length = u64::from_be_bytes([
        hdr[32], hdr[33], hdr[34], hdr[35], hdr[36], hdr[37], hdr[38], hdr[39],
    ]);

    let transfer = {
        let map = state.fast_transfers.read().await;
        map.get(&transfer_id).cloned()
    };
    let Some(transfer) = transfer else {
        let _ = stream.write_all(&[1u8]).await;
        return Err(FileDropError::Network(format!("unknown fast transfer {transfer_id}")));
    };

    if offset.checked_add(length).map_or(true, |end| end > transfer.total_size) {
        let _ = stream.write_all(&[1u8]).await;
        return Err(FileDropError::Network("stripe out of bounds".into()));
    }

    let (tx, mut rx) = mpsc::channel::<(u64, Vec<u8>)>(2);
    let file_for_writer = transfer.file.clone();

    let writer_handle = tokio::task::spawn_blocking(move || -> std::io::Result<String> {
        let mut hasher = Sha256Hasher::new();
        while let Some((pos, buf)) = rx.blocking_recv() {
            hasher.update(&buf);
            write_all_at(&file_for_writer, &buf, pos)?;
        }
        Ok(hasher.finalize_hex())
    });

    let mut remaining = length;
    let mut pos = offset;
    let mut read_err: Option<FileDropError> = None;

    while remaining > 0 {
        if transfer.session.is_cancelled() {
            read_err = Some(FileDropError::TransferCancelled);
            break;
        }
        while transfer.session.is_paused() {
            if transfer.session.is_cancelled() {
                read_err = Some(FileDropError::TransferCancelled);
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(80)).await;
        }
        if read_err.is_some() {
            break;
        }

        let want = (remaining as usize).min(FAST_CHUNK_SIZE);
        let mut buf = vec![0u8; want];
        let mut filled = 0usize;

        while filled < want {
            match stream.read(&mut buf[filled..want]).await {
                Ok(0) => {
                    read_err = Some(FileDropError::Network("unexpected EOF in fast stripe".into()));
                    break;
                }
                Ok(n) => {
                    filled += n;
                    transfer.session.add_bytes(n as u64);
                }
                Err(e) => {
                    read_err = Some(FileDropError::Io(e));
                    break;
                }
            }
        }
        if read_err.is_some() {
            break;
        }

        buf.truncate(filled);
        if tx.send((pos, buf)).await.is_err() {
            read_err = Some(FileDropError::Network("disk writer closed unexpectedly".into()));
            break;
        }
        pos += filled as u64;
        remaining -= filled as u64;
    }

    drop(tx);
    let writer_res = writer_handle
        .await
        .map_err(|e| FileDropError::Network(format!("writer task failed: {e}")))?;

    if let Some(err) = read_err {
        let _ = stream.write_all(&[1u8]).await;
        return Err(err);
    }

    let stripe_sha = writer_res?;
    transfer
        .stripe_hashes
        .lock()
        .await
        .insert(stripe_index, stripe_sha);

    stream.write_all(&[0u8]).await?;
    stream.flush().await?;
    Ok(())
}

pub async fn send_file_fast(
    client: &reqwest::Client,
    control_addr: SocketAddr,
    data_port_hint: Option<u16>,
    transfer_id: Uuid,
    file_path: &Path,
    sender_device_id: Uuid,
    sender_name: &str,
    session: &TransferSession,
) -> Result<String> {
    let metadata = tokio::fs::metadata(file_path).await?;
    let total_size = metadata.len();
    let file_name = file_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("unnamed_file")
        .to_string();

    let requested_stripes = choose_stripe_count(total_size);
    let prepare_url = format!("http://{control_addr}/api/v1/transfer/{transfer_id}/prepare");
    let prepare_body = serde_json::to_vec(&PrepareTransferRequest {
        filename: file_name,
        total_size,
        sender_device_id,
        sender_name: sender_name.to_string(),
        stripe_count: requested_stripes,
    })?;
    let prepare_resp = client
        .post(&prepare_url)
        .header("Content-Type", "application/json")
        .body(prepare_body)
        .send()
        .await
        .map_err(|e| FileDropError::Network(format!("prepare failed: {e}")))?;

    if !prepare_resp.status().is_success() {
        let status = prepare_resp.status();
        let body = prepare_resp.text().await.unwrap_or_default();
        return Err(FileDropError::Network(format!(
            "prepare rejected ({status}): {body}"
        )));
    }

    let prepare_bytes = prepare_resp
        .bytes()
        .await
        .map_err(|e| FileDropError::Network(format!("bad prepare response: {e}")))?;
    let prepared: PrepareTransferResponse = serde_json::from_slice(&prepare_bytes)?;

    let data_port = if prepared.data_port != 0 {
        prepared.data_port
    } else {
        data_port_hint.ok_or_else(|| FileDropError::Network("receiver has no data_port".into()))?
    };
    let data_addr = SocketAddr::new(control_addr.ip(), data_port);
    let stripe_count = prepared.stripe_count.max(1);

    let mut stripe_hashes: Vec<(u32, String)> = Vec::with_capacity(stripe_count as usize);

    if total_size > 0 {
        let path_owned = file_path.to_path_buf();
        let file = Arc::new(
            tokio::task::spawn_blocking(move || std::fs::File::open(path_owned))
                .await
                .map_err(|e| FileDropError::Network(format!("open task failed: {e}")))??,
        );

        let base_len = total_size / stripe_count as u64;
        let remainder = total_size % stripe_count as u64;
        let mut join_set: JoinSet<Result<(u32, String)>> = JoinSet::new();
        let mut offset = 0u64;

        for idx in 0..stripe_count {
            let len = base_len + if (idx as u64) < remainder { 1 } else { 0 };
            if len == 0 {
                continue;
            }
            let stripe_offset = offset;
            offset += len;

            let file_clone = file.clone();
            let session_clone = session.clone();
            join_set.spawn(async move {
                send_single_stripe(
                    data_addr,
                    transfer_id,
                    idx,
                    stripe_offset,
                    len,
                    file_clone,
                    session_clone,
                )
                .await
            });
        }

        while let Some(res) = join_set.join_next().await {
            match res {
                Ok(Ok(pair)) => stripe_hashes.push(pair),
                Ok(Err(e)) => {
                    join_set.abort_all();
                    return Err(e);
                }
                Err(e) => {
                    join_set.abort_all();
                    return Err(FileDropError::Network(format!("stripe task panicked: {e}")));
                }
            }
        }
    }

    stripe_hashes.sort_by_key(|(idx, _)| *idx);
    let commit_url = format!("http://{control_addr}/api/v1/transfer/{transfer_id}/commit");
    let commit_body = serde_json::to_vec(&CommitTransferRequest {
        stripe_hashes: stripe_hashes
            .iter()
            .map(|(index, sha256)| StripeHash {
                index: *index,
                sha256: sha256.clone(),
            })
            .collect(),
    })?;
    let commit_resp = client
        .post(&commit_url)
        .header("Content-Type", "application/json")
        .body(commit_body)
        .send()
        .await
        .map_err(|e| FileDropError::Network(format!("commit failed: {e}")))?;

    if !commit_resp.status().is_success() {
        let status = commit_resp.status();
        let body = commit_resp.text().await.unwrap_or_default();
        return Err(FileDropError::Network(format!(
            "commit rejected ({status}): {body}"
        )));
    }

    let commit_bytes = commit_resp
        .bytes()
        .await
        .map_err(|e| FileDropError::Network(format!("bad commit response: {e}")))?;
    let committed: CommitTransferResponse = serde_json::from_slice(&commit_bytes)?;

    Ok(committed.sha256)
}

async fn send_single_stripe(
    data_addr: SocketAddr,
    transfer_id: Uuid,
    stripe_index: u32,
    offset: u64,
    length: u64,
    file: Arc<std::fs::File>,
    session: TransferSession,
) -> Result<(u32, String)> {
    let mut stream = connect_tuned_stream(data_addr).await?;

    let mut hdr = [0u8; STRIPE_HEADER_LEN];
    hdr[0..4].copy_from_slice(&STRIPE_MAGIC);
    hdr[4..20].copy_from_slice(transfer_id.as_bytes());
    hdr[20..24].copy_from_slice(&stripe_index.to_be_bytes());
    hdr[24..32].copy_from_slice(&offset.to_be_bytes());
    hdr[32..40].copy_from_slice(&length.to_be_bytes());
    stream.write_all(&hdr).await?;

    let (tx, mut rx) = mpsc::channel::<Vec<u8>>(2);
    let session_reader = session.clone();

    let reader_handle = tokio::task::spawn_blocking(move || -> std::io::Result<String> {
        let mut hasher = Sha256Hasher::new();
        let mut remaining = length;
        let mut pos = offset;

        while remaining > 0 {
            if session_reader.is_cancelled() {
                break;
            }
            let want = (remaining as usize).min(FAST_CHUNK_SIZE);
            let mut buf = vec![0u8; want];
            read_exact_at(&file, &mut buf, pos)?;
            hasher.update(&buf);
            if tx.blocking_send(buf).is_err() {
                break;
            }
            pos += want as u64;
            remaining -= want as u64;
        }
        Ok(hasher.finalize_hex())
    });

    while let Some(buf) = rx.recv().await {
        if session.is_cancelled() {
            drop(rx);
            let _ = reader_handle.await;
            return Err(FileDropError::TransferCancelled);
        }
        while session.is_paused() {
            if session.is_cancelled() {
                drop(rx);
                let _ = reader_handle.await;
                return Err(FileDropError::TransferCancelled);
            }
            tokio::time::sleep(std::time::Duration::from_millis(80)).await;
        }

        stream.write_all(&buf).await?;
        session.add_bytes(buf.len() as u64);
    }

    stream.flush().await?;

    let hash = reader_handle
        .await
        .map_err(|e| FileDropError::Network(format!("reader task failed: {e}")))??;

    let mut ack = [0u8; 1];
    stream.read_exact(&mut ack).await?;
    if ack[0] != 0 {
        return Err(FileDropError::Network(format!(
            "receiver nack on stripe {stripe_index}"
        )));
    }

    Ok((stripe_index, hash))
}

#[cfg(unix)]
fn read_exact_at(file: &std::fs::File, mut buf: &mut [u8], mut offset: u64) -> std::io::Result<()> {
    use std::os::unix::fs::FileExt;
    while !buf.is_empty() {
        let n = file.read_at(buf, offset)?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "unexpected EOF while reading file stripe",
            ));
        }
        buf = &mut buf[n..];
        offset += n as u64;
    }
    Ok(())
}

#[cfg(not(unix))]
fn read_exact_at(file: &std::fs::File, buf: &mut [u8], offset: u64) -> std::io::Result<()> {
    use std::io::{Read, Seek, SeekFrom};
    let mut cloned = file.try_clone()?;
    cloned.seek(SeekFrom::Start(offset))?;
    cloned.read_exact(buf)
}

#[cfg(unix)]
fn write_all_at(file: &std::fs::File, mut buf: &[u8], mut offset: u64) -> std::io::Result<()> {
    use std::os::unix::fs::FileExt;
    while !buf.is_empty() {
        let n = file.write_at(buf, offset)?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WriteZero,
                "failed to write stripe bytes",
            ));
        }
        buf = &buf[n..];
        offset += n as u64;
    }
    Ok(())
}

#[cfg(not(unix))]
fn write_all_at(file: &std::fs::File, buf: &[u8], offset: u64) -> std::io::Result<()> {
    use std::io::{Seek, SeekFrom, Write};
    let mut cloned = file.try_clone()?;
    cloned.seek(SeekFrom::Start(offset))?;
    cloned.write_all(buf)
}
