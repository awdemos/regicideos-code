use std::time::Duration;

use serde_json::{Value, json};
use tokio::{net::TcpListener, process::Command};

#[tokio::test]
async fn backend_health_paid_execution_and_plan_gate_work() {
    let temp = tempfile::tempdir().expect("temp workspace");
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("port binds");
    let address = listener.local_addr().expect("port address");
    drop(listener);
    let mut child = Command::new(env!("CARGO_BIN_EXE_regicideos"))
        .current_dir(temp.path())
        .env("CODE_TRUSTED_SECRET", "secret")
        .arg("cloud")
        .arg("--listen")
        .arg(address.to_string())
        .spawn()
        .expect("cloud backend starts");
    let client = reqwest::Client::new();
    let mut healthy = false;
    for _ in 0..50 {
        if let Ok(response) = client
            .get(format!("http://{address}/v1/health"))
            .send()
            .await
        {
            healthy = response.status().is_success();
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(healthy, "backend did not become healthy");

    let response = client
        .post(format!("http://{address}/v1/code/execute"))
        .header("X-RegicideOS-Secret", "secret")
        .header("X-RegicideOS-Account", "42")
        .header("X-RegicideOS-Plan", "pro")
        .header("X-RegicideOS-Run-Id", "run-1")
        .json(&json!({"code": "1 + 1"}))
        .send()
        .await
        .expect("paid execution responds");
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.expect("execution JSON");
    assert_eq!(body["value"], 2);

    let response = client
        .post(format!("http://{address}/v1/code/execute"))
        .header("X-RegicideOS-Secret", "secret")
        .header("X-RegicideOS-Account", "42")
        .header("X-RegicideOS-Plan", "free")
        .header("X-RegicideOS-Run-Id", "run-2")
        .json(&json!({"code": "1 + 1"}))
        .send()
        .await
        .expect("free execution responds");
    assert_eq!(response.status(), 402);
    child.kill().await.expect("backend stops");
}
