use super::fast::{send_file_fast, FAST_CHUNK_SIZE};
use super::server::{ConnectRequest, ConnectResponse, PeerInfoResponse};
use super::session::TransferSession;
use crate::error::{FileDropError, Result};
use crate::security::sha256_file;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;
use tokio::fs::File;
use tokio::io::AsyncSeekExt;
use tokio_util::io::ReaderStream;
use uuid::Uuid;

fn shared_http_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .tcp_nodelay(true)
            .pool_max_idle_per_host(8)
            .connect_timeout(Duration::from_secs(5))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}

pub async fn probe_peer_info(addr: SocketAddr) -> Result<PeerInfoResponse> {
    let url = format!("http://{addr}/api/v1/info");
    let resp = shared_http_client()
        .get(&url)
        .timeout(Duration::from_secs(3))
        .send()
        .await
        .map_err(|e| FileDropError::Network(format!("probe failed: {e}")))?;

    if !resp.status().is_success() {
        return Err(FileDropError::Network(format!(
            "probe returned {}",
            resp.status()
        )));
    }

    let bytes = resp
        .bytes()
        .await
        .map_err(|e| FileDropError::Network(format!("probe body error: {e}")))?;
    Ok(serde_json::from_slice(&bytes)?)
}

pub async fn request_session_connect(
    peer_addr: SocketAddr,
    req: &ConnectRequest,
) -> Result<ConnectResponse> {
    let url = format!("http://{peer_addr}/api/v1/session/connect");
    let payload = serde_json::to_vec(req)?;
    let resp = shared_http_client()
        .post(&url)
        .timeout(Duration::from_secs(65))
        .header("Content-Type", "application/json")
        .body(payload)
        .send()
        .await
        .map_err(|e| FileDropError::Network(format!("connect failed: {e}")))?;

    if !resp.status().is_success() {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        return Err(FileDropError::Network(if text.is_empty() {
            format!("connection rejected ({status})")
        } else {
            text
        }));
    }

    let bytes = resp
        .bytes()
        .await
        .map_err(|e| FileDropError::Network(format!("connect response error: {e}")))?;
    Ok(serde_json::from_slice(&bytes)?)
}

pub struct SendOptions {
    pub resume_from: u64,
    pub verify_checksum: bool,
}

impl Default for SendOptions {
    fn default() -> Self {
        Self {
            resume_from: 0,
            verify_checksum: true,
        }
    }
}

pub async fn send_file_optimal(
    receiver_addr: SocketAddr,
    data_port: Option<u16>,
    transfer_id: Uuid,
    file_path: &Path,
    sender_device_id: Uuid,
    sender_name: &str,
    session: &TransferSession,
) -> Result<String> {
    let resolved_data_port = match data_port {
        Some(p) if p != 0 => Some(p),
        _ => probe_peer_info(receiver_addr)
            .await
            .ok()
            .filter(|info| info.data_port != 0)
            .map(|info| info.data_port),
    };

    if let Some(dp) = resolved_data_port {
        return send_file_fast(
            shared_http_client(),
            receiver_addr,
            Some(dp),
            transfer_id,
            file_path,
            sender_device_id,
            sender_name,
            session,
        )
        .await;
    }

    send_file(
        receiver_addr,
        transfer_id,
        file_path,
        session,
        SendOptions::default(),
    )
    .await?;
    Ok(String::new())
}

pub async fn send_file(
    receiver_addr: SocketAddr,
    transfer_id: Uuid,
    file_path: &Path,
    session: &TransferSession,
    opts: SendOptions,
) -> Result<()> {
    let metadata = tokio::fs::metadata(file_path).await?;
    let total_size = metadata.len();
    let file_name = file_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("unnamed_file")
        .to_string();

    let checksum = if opts.verify_checksum {
        Some(sha256_file(file_path).await?)
    } else {
        None
    };

    let mut file = File::open(file_path).await?;
    if opts.resume_from > 0 {
        file.seek(std::io::SeekFrom::Start(opts.resume_from)).await?;
    }

    let progress_wrapped = ProgressReader {
        inner: file,
        session: session.clone(),
    };
    let stream = ReaderStream::with_capacity(progress_wrapped, FAST_CHUNK_SIZE);
    let body = reqwest::Body::wrap_stream(stream);

    let url = format!("http://{receiver_addr}/api/v1/transfer/{transfer_id}");
    let mut request = shared_http_client()
        .post(&url)
        .header("X-FileDrop-Filename", file_name)
        .header("X-FileDrop-Total-Size", total_size.to_string())
        .body(body);

    if let Some(hash) = &checksum {
        request = request.header("X-FileDrop-Sha256", hash);
    }
    if opts.resume_from > 0 {
        request = request.header(
            "Content-Range",
            format!(
                "bytes {}-{}/{}",
                opts.resume_from,
                total_size.saturating_sub(1),
                total_size
            ),
        );
    }

    let response = request
        .send()
        .await
        .map_err(|e| FileDropError::Network(format!("send failed: {e}")))?;

    if !response.status().is_success() {
        let status = response.status();
        let body_text = response.text().await.unwrap_or_default();
        return Err(FileDropError::Network(format!(
            "receiver rejected transfer ({status}): {body_text}"
        )));
    }

    Ok(())
}

struct ProgressReader {
    inner: File,
    session: TransferSession,
}

impl tokio::io::AsyncRead for ProgressReader {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let poll = std::pin::Pin::new(&mut self.inner).poll_read(cx, buf);
        if let std::task::Poll::Ready(Ok(())) = &poll {
            let read = buf.filled().len() - before;
            if read > 0 {
                self.session.add_bytes(read as u64);
            }
        }
        poll
    }
}
