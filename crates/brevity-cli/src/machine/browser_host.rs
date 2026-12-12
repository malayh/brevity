use std::path::PathBuf;
use std::time::Duration;

use anyhow::Result;
use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncWrite};
#[cfg(unix)]
use tokio::net::UnixStream;
use tokio::sync::mpsc;

use crate::machine::browser_bridge::{
    bridge_socket_path, read_framed_json, write_framed_json, ChunkAssembler,
};

pub async fn run_browser_host() -> Result<()> {
    let sock_path = bridge_socket_path()?;
    let stdin = tokio::io::stdin();
    let stdout = tokio::io::stdout();
    run_browser_host_io(sock_path, stdin, stdout).await
}

pub async fn run_browser_host_io<R, W>(sock_path: PathBuf, mut stdin: R, mut stdout: W) -> Result<()>
where
    R: AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let (ext_out_tx, mut ext_out_rx) = mpsc::channel::<Value>(256);
    let (from_ext_tx, mut from_ext_rx) = mpsc::channel::<Value>(256);

    let writer_task = tokio::spawn(async move {
        while let Some(msg) = ext_out_rx.recv().await {
            if write_framed_json(&mut stdout, &msg).await.is_err() {
                break;
            }
        }
    });

    let reader_task = tokio::spawn(async move {
        let mut assembler = ChunkAssembler::default();
        loop {
            match read_framed_json(&mut stdin, &mut assembler).await {
                Ok(Some(msg)) => {
                    if from_ext_tx.send(msg).await.is_err() {
                        break;
                    }
                }
                Ok(None) | Err(_) => break,
            }
        }
    });

    let mut cached_hello: Option<Value> = None;
    let mut backoff_ms: u64 = 250;

    #[cfg(unix)]
    loop {
        if reader_task.is_finished() {
            break;
        }
        match UnixStream::connect(&sock_path).await {
            Ok(stream) => {
                backoff_ms = 250;
                let (mut sock_r, mut sock_w) = stream.into_split();
                let mut sock_asm = ChunkAssembler::default();

                if let Some(ref hello) = cached_hello {
                    if write_framed_json(&mut sock_w, hello).await.is_err() {
                        let _ = ext_out_tx
                            .send(json!({ "t": "daemon_status", "connected": false }))
                            .await;
                        tokio::time::sleep(Duration::from_millis(backoff_ms)).await;
                        continue;
                    }
                }

                let mut stdin_eof = false;
                loop {
                    tokio::select! {
                        ext_msg = from_ext_rx.recv() => {
                            let Some(msg) = ext_msg else {
                                stdin_eof = true;
                                break;
                            };
                            update_cached_hello(&mut cached_hello, &msg);
                            if write_framed_json(&mut sock_w, &msg).await.is_err() {
                                break;
                            }
                        }
                        daemon_msg = read_framed_json(&mut sock_r, &mut sock_asm) => {
                            match daemon_msg {
                                Ok(Some(msg)) => {
                                    if ext_out_tx.send(msg).await.is_err() {
                                        stdin_eof = true;
                                        break;
                                    }
                                }
                                Ok(None) | Err(_) => break,
                            }
                        }
                    }
                }

                if stdin_eof {
                    break;
                }
                let _ = ext_out_tx
                    .send(json!({ "t": "daemon_status", "connected": false }))
                    .await;
            }
            Err(_) => {
                let _ = ext_out_tx
                    .send(json!({ "t": "daemon_status", "connected": false }))
                    .await;
                let sleep = tokio::time::sleep(Duration::from_millis(backoff_ms));
                tokio::pin!(sleep);
                let mut stdin_eof = false;
                loop {
                    tokio::select! {
                        _ = &mut sleep => break,
                        ext_msg = from_ext_rx.recv() => {
                            match ext_msg {
                                Some(msg) => update_cached_hello(&mut cached_hello, &msg),
                                None => {
                                    stdin_eof = true;
                                    break;
                                }
                            }
                        }
                    }
                }
                if stdin_eof {
                    break;
                }
                backoff_ms = (backoff_ms * 2).min(3000);
            }
        }
    }

    #[cfg(not(unix))]
    {
        let _ = (&sock_path, &mut from_ext_rx, &ext_out_tx, &mut cached_hello, backoff_ms);
    }

    reader_task.abort();
    writer_task.abort();
    Ok(())
}

fn update_cached_hello(cached: &mut Option<Value>, msg: &Value) {
    match msg.get("t").and_then(|v| v.as_str()) {
        Some("hello") => {
            *cached = Some(msg.clone());
        }
        Some("state_update") => {
            if let Some(hello) = cached.as_mut() {
                if let Some(label) = msg.get("label") {
                    hello["label"] = label.clone();
                }
                if let Some(def) = msg.get("is_default") {
                    hello["is_default"] = def.clone();
                }
                if let Some(paused) = msg.get("paused") {
                    hello["paused"] = paused.clone();
                }
            }
        }
        _ => {}
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::machine::browser_bridge::{query_local_status, BrowserBridge};

    #[tokio::test]
    async fn browser_host_registers_and_reconnects_across_daemon_restart() {
        let dir = std::env::temp_dir().join(format!("brv-host-test-{}", rand::random::<u32>()));
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("bridge.sock");

        let bridge1 = BrowserBridge::new();
        bridge1.set_machine_slug("test-pc".to_owned());
        let listener1 = bridge1.clone().start_listener_at(sock.clone()).unwrap();

        let (mut ext_w, host_r) = tokio::io::duplex(64 * 1024);
        let (host_w, mut ext_r) = tokio::io::duplex(64 * 1024);
        let sock_for_host = sock.clone();
        let host_task =
            tokio::spawn(async move { run_browser_host_io(sock_for_host, host_r, host_w).await });

        write_framed_json(
            &mut ext_w,
            &json!({
                "t": "hello",
                "instance_id": "abc12345",
                "label": "brave",
                "browser_name": "Brave 136",
                "chromium_product": "Chrome/136.0.0.0",
                "is_default": true,
                "paused": false,
            }),
        )
        .await
        .unwrap();

        let mut asm = ChunkAssembler::default();
        let first = tokio::time::timeout(
            Duration::from_secs(3),
            read_framed_json(&mut ext_r, &mut asm),
        )
        .await
        .unwrap()
        .unwrap()
        .unwrap();
        assert_eq!(first["t"], "welcome");
        assert_eq!(first["machine_slug"], "test-pc");
        assert_eq!(first["assigned_label"], "brave");

        let st = query_local_status(&sock).await.unwrap();
        assert_eq!(st["browsers"].as_array().unwrap().len(), 1);
        assert_eq!(st["browsers"][0]["label"], "brave");

        listener1.abort();
        bridge1.shutdown();
        let _ = std::fs::remove_file(&sock);

        let bridge2 = BrowserBridge::new();
        bridge2.set_machine_slug("test-pc-2".to_owned());
        let listener2 = bridge2.clone().start_listener_at(sock.clone()).unwrap();

        let mut saw_new_welcome = false;
        for _ in 0..10 {
            let msg = tokio::time::timeout(
                Duration::from_secs(3),
                read_framed_json(&mut ext_r, &mut asm),
            )
            .await
            .unwrap()
            .unwrap()
            .unwrap();
            if msg["t"] == "welcome" && msg["machine_slug"] == "test-pc-2" {
                saw_new_welcome = true;
                break;
            }
        }
        assert!(saw_new_welcome);
        assert_eq!(bridge2.snapshots().len(), 1);

        drop(ext_w);
        tokio::time::timeout(Duration::from_secs(2), host_task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        listener2.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
