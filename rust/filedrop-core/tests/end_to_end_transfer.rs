use filedrop_core::security::sha256_file;
use filedrop_core::transfer::{
    bind_tuned_listener, probe_peer_info, request_session_connect, send_file, send_file_optimal,
    serve_fast_data_plane, ConnectRequest, SendOptions, TransferDirection, TransferSession,
};
use filedrop_core::FileDropEngine;
use std::net::SocketAddr;
use std::time::Instant;
use uuid::Uuid;

#[tokio::test]
async fn sends_and_receives_a_real_file_over_tcp() {
    let dir = tempfile::tempdir().unwrap();
    let engine = FileDropEngine::init("TestReceiver".into(), dir.path().join("appdata"))
        .await
        .unwrap();

    let app = engine.router();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    engine.set_ports(addr.port(), 0);
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    let src_dir = tempfile::tempdir().unwrap();
    let src_path = src_dir.path().join("payload.bin");
    let payload: Vec<u8> = (0..(3 * 1024 * 1024 + 777))
        .map(|i| (i % 256) as u8)
        .collect();
    tokio::fs::write(&src_path, &payload).await.unwrap();
    let expected_hash = sha256_file(&src_path).await.unwrap();

    let transfer_id = Uuid::new_v4();
    let session = TransferSession::new(
        transfer_id,
        "payload.bin".to_string(),
        payload.len() as u64,
        TransferDirection::Send,
    );

    send_file(addr, transfer_id, &src_path, &session, SendOptions::default())
        .await
        .expect("send_file should succeed against the real server");

    let received_path = engine.paths.received_files_dir().join("payload.bin");
    assert!(tokio::fs::try_exists(&received_path).await.unwrap());

    let received_hash = sha256_file(&received_path).await.unwrap();
    assert_eq!(received_hash, expected_hash);

    let received_bytes = tokio::fs::read(&received_path).await.unwrap();
    assert_eq!(received_bytes, payload);
}

#[tokio::test]
async fn multi_stream_fast_transfer_and_handshake() {
    let dir = tempfile::tempdir().unwrap();
    let receiver = FileDropEngine::init("Pixel Receiver".into(), dir.path().join("receiver"))
        .await
        .unwrap();

    let http_listener = bind_tuned_listener(0).unwrap();
    let http_port = http_listener.local_addr().unwrap().port();
    let data_listener = bind_tuned_listener(0).unwrap();
    let data_port = data_listener.local_addr().unwrap().port();
    receiver.set_ports(http_port, data_port);

    let state = receiver.app_state();
    let app = receiver.router();
    let (_tx, rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        serve_fast_data_plane(data_listener, state, rx).await;
    });
    tokio::spawn(async move {
        axum::serve(
            http_listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    let control_addr: SocketAddr = format!("127.0.0.1:{http_port}").parse().unwrap();

    let info = probe_peer_info(control_addr).await.unwrap();
    assert_eq!(info.device_id, receiver.device_id);
    assert_eq!(info.data_port, data_port);

    let sender_id = Uuid::new_v4();
    let receiver_for_accept = receiver.clone();
    let mut events = receiver.event_tx.subscribe();
    tokio::spawn(async move {
        while let Ok(ev) = events.recv().await {
            if let filedrop_core::transfer::EngineEvent::PairingRequested { device_id, .. } = ev {
                let _ = receiver_for_accept.pairing.confirm(device_id, true).await;
                receiver_for_accept
                    .app_state()
                    .resolve_approval(device_id, true)
                    .await;
                break;
            }
        }
    });

    let connect_resp = request_session_connect(
        control_addr,
        &ConnectRequest {
            device_id: sender_id,
            device_name: "Pixel Sender".into(),
            address: Some("127.0.0.1".into()),
            http_port: 53399,
            data_port: 53400,
            platform: "android".into(),
            file_count: 1,
            total_bytes: 20 * 1024 * 1024,
        },
    )
    .await
    .unwrap();
    assert!(connect_resp.accepted);
    assert_eq!(connect_resp.data_port, data_port);

    let src_dir = tempfile::tempdir().unwrap();
    let src_path = src_dir.path().join("big_video.mp4");
    let size = 20 * 1024 * 1024 + 12345;
    let payload: Vec<u8> = (0..size).map(|i| ((i * 31) % 251) as u8).collect();
    tokio::fs::write(&src_path, &payload).await.unwrap();
    let expected_hash = sha256_file(&src_path).await.unwrap();

    let transfer_id = Uuid::new_v4();
    let session = TransferSession::new(
        transfer_id,
        "big_video.mp4".into(),
        size as u64,
        TransferDirection::Send,
    );

    let t0 = Instant::now();
    send_file_optimal(
        control_addr,
        Some(data_port),
        transfer_id,
        &src_path,
        sender_id,
        "Pixel Sender",
        &session,
    )
    .await
    .expect("fast multi-stream transfer should succeed");
    let elapsed = t0.elapsed();
    let mbps = (size as f64 / (1024.0 * 1024.0)) / elapsed.as_secs_f64().max(0.0001);
    eprintln!("20 MiB 4-stream loopback transfer: {:.1} MB/s ({:?})", mbps, elapsed);

    let received_path = receiver.paths.received_files_dir().join("big_video.mp4");
    assert!(tokio::fs::try_exists(&received_path).await.unwrap());
    let received_hash = sha256_file(&received_path).await.unwrap();
    assert_eq!(received_hash, expected_hash);
    assert_eq!(session.bytes_transferred(), size as u64);

    let history = receiver.history.list().await;
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].file_name, "big_video.mp4");
}
