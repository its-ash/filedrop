mod client;
mod fast;
mod progress;
mod queue;
mod server;
mod session;

pub use client::{probe_peer_info, request_session_connect, send_file, send_file_optimal, SendOptions};
pub use fast::{
    bind_tuned_listener, choose_stripe_count, send_file_fast, serve_fast_data_plane,
    ActiveFastTransfer, FAST_CHUNK_SIZE, MAX_FAST_STREAMS, SOCKET_BUF_SIZE,
};
pub use progress::{TransferProgress, TransferStatus};
pub use queue::{QueuedTransfer, TransferQueue};
pub use server::{
    build_router, AppState, ConnectRequest, ConnectResponse, EngineEvent, PeerInfoResponse,
};
pub use session::{TransferDirection, TransferSession};

pub const CHUNK_SIZE: usize = 1024 * 1024;
