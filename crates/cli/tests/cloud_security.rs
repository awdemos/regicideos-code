use std::{net::SocketAddr, time::Duration};

use serde_json::{Value, json};
use tokio::{
    io::AsyncWriteExt,
    net::{TcpListener, TcpStream},
    process::{Child, Command},
};

async fn start(temp: &tempfile::TempDir, timeout_ms: u64) -> (SocketAddr, reqwest::Client, Child) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("port binds");
    let address = listener.local_addr().expect("port address");
    drop(listener);
    let child = Command::new(env!("CARGO_BIN_EXE_regicideos"))
        .current_dir(temp.path())
        .env("CODE_TRUSTED_SECRET", "secret")
        .arg("cloud")
        .arg("--listen")
        .arg(address.to_string())
        .arg("--read-timeout-ms")
        .arg(timeout_ms.to_string())
        .spawn()
        .expect("cloud backend starts");
    (address, reqwest::Client::new(), child)
}

async fn healthy(client: &reqwest::Client, address: SocketAddr) -> bool {
    for _ in 0..50 {
        if let Ok(response) = client
            .get(format!("http://{address}/v1/health"))
            .send()
            .await
        {
            return response.status().is_success();
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

fn execution(client: &reqwest::Client, address: SocketAddr, code: &str) -> reqwest::RequestBuilder {
    client
        .post(format!("http://{address}/v1/code/execute"))
        .header("X-RegicideOS-Secret", "secret")
        .header("X-RegicideOS-Account", "42")
        .header("X-RegicideOS-Plan", "pro")
        .header("X-RegicideOS-Run-Id", "run-1")
        .json(&json!({"code": code}))
}

#[tokio::test]
async fn commands_cannot_read_host_files_or_other_run_workspaces() {
    let temp = tempfile::tempdir().expect("temp workspace");
    let (address, client, mut child) = start(&temp, 100).await;
    assert!(healthy(&client, address).await);
    let response = execution(&client, address, "await bash(\"cat /etc/passwd\")")
        .send()
        .await
        .expect("host read responds");
    let status = response.status();
    let body: Value = response.json().await.expect("process result");
    assert_eq!(status, 200);
    assert_ne!(body["value"]["exit_code"], 0);
    assert!(
        !body["value"]["stdout"]
            .as_str()
            .unwrap_or_default()
            .contains("root:")
    );

    let response = execution(
        &client,
        address,
        "await write(\"secret.txt\", \"classified\")",
    )
    .send()
    .await
    .expect("write responds");
    assert_eq!(response.status(), 200);
    let response = execution(&client, address, "await read(\"secret.txt\")")
        .send()
        .await
        .expect("second workspace read responds");
    assert_eq!(response.status(), 422);
    child.kill().await.expect("backend stops");
}

#[tokio::test]
async fn output_and_slow_connection_limits_hold() {
    let temp = tempfile::tempdir().expect("temp workspace");
    let (address, client, mut child) = start(&temp, 50).await;
    assert!(healthy(&client, address).await);
    let response = execution(&client, address, "await bash(\"yes\")")
        .send()
        .await
        .expect("oversized output responds");
    assert_eq!(response.status(), 422);
    assert!(healthy(&client, address).await);

    let mut first = TcpStream::connect(address)
        .await
        .expect("first partial connection");
    let mut second = TcpStream::connect(address)
        .await
        .expect("second partial connection");
    first
        .write_all(b"POST /v1/code/execute HTTP/1.1\r\n")
        .await
        .expect("first partial write");
    second
        .write_all(b"POST /v1/code/execute HTTP/1.1\r\n")
        .await
        .expect("second partial write");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(healthy(&client, address).await);
    child.kill().await.expect("backend stops");
}
