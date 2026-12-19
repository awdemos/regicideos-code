use std::{collections::BTreeMap, net::SocketAddr, sync::Arc};

use anyhow::Context;
use regicideos_runtime::{CodeRuntime, ExecutionPolicy, MontyRuntime, Workspace};
use regicideos_tools::WorkspaceHost;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::Semaphore,
};

const MAX_HEADERS: usize = 32 * 1024;
const MAX_BODY: usize = 256 * 1024;

pub async fn serve_with_timeout(
    listen: SocketAddr,
    secret: String,
    _workspace: Workspace,
    read_timeout: std::time::Duration,
) -> anyhow::Result<()> {
    let listener = TcpListener::bind(listen).await?;
    let secret = Arc::new(secret);
    let permits = Arc::new(Semaphore::new(2));
    loop {
        let (mut socket, _) = listener.accept().await?;
        let secret = secret.clone();
        let permits = permits.clone();
        let permit = permits.try_acquire_owned();
        if permit.is_err() {
            let _ = write_json(&mut socket, 429, json!({"error": "too_many_connections"})).await;
            continue;
        }
        tokio::spawn(async move {
            let _permit = permit;
            if let Err(error) = handle(socket, secret, read_timeout).await {
                tracing::warn!(%error, "cloud request failed");
            }
        });
    }
}

async fn handle(
    mut socket: TcpStream,
    secret: Arc<String>,
    read_timeout: std::time::Duration,
) -> anyhow::Result<()> {
    let request = tokio::time::timeout(read_timeout, read_request(&mut socket)).await??;
    if request.method == "GET" && request.path == "/v1/health" {
        return write_json(&mut socket, 200, json!({"ok": true})).await;
    }
    if request.method != "POST" || request.path != "/v1/code/execute" {
        return write_json(&mut socket, 404, json!({"error": "not_found"})).await;
    }
    if !constant_time_equal(
        secret.as_bytes(),
        request
            .header("x-regicideos-secret")
            .unwrap_or_default()
            .as_bytes(),
    ) {
        return write_json(&mut socket, 401, json!({"error": "unauthenticated"})).await;
    }
    let account = request.header("x-regicideos-account").unwrap_or_default();
    let plan = request.header("x-regicideos-plan").unwrap_or_default();
    let run_id = request.header("x-regicideos-run-id").unwrap_or_default();
    if account.is_empty() || account.len() > 256 || run_id.is_empty() || run_id.len() > 128 {
        return write_json(
            &mut socket,
            400,
            json!({"error": "invalid_account_or_run_id"}),
        )
        .await;
    }
    if plan != "pro" && plan != "business" {
        return write_json(&mut socket, 402, json!({"error": "payment_required"})).await;
    }
    let code = request
        .body
        .get("code")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow::anyhow!("missing code"))?;
    let run_directory = tempfile::tempdir()?;
    let run_workspace = Workspace::new(run_directory.path())?;
    let runtime = MontyRuntime::new(run_workspace.clone(), ExecutionPolicy::default()).await?;
    let host = std::sync::Arc::new(WorkspaceHost::new(run_workspace)?.with_bubblewrap());
    let output = runtime.run(code, host).await;
    match output {
        Ok(output) => {
            write_json(
                &mut socket,
                200,
                json!({
                    "value": output.value(),
                    "stdout": output.stdout(),
                    "stderr": output.stderr(),
                    "run_id": run_id,
                }),
            )
            .await
        }
        Err(error) => {
            write_json(
                &mut socket,
                422,
                json!({
                    "error": error.to_string(),
                    "run_id": run_id,
                }),
            )
            .await
        }
    }
}

struct Request {
    method: String,
    path: String,
    headers: BTreeMap<String, String>,
    body: Value,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(String::as_str)
    }
}

async fn read_request(socket: &mut TcpStream) -> anyhow::Result<Request> {
    let mut bytes = Vec::new();
    let mut chunk = [0_u8; 4096];
    let header_end = loop {
        let count = socket.read(&mut chunk).await?;
        if count == 0 {
            anyhow::bail!("connection closed before headers");
        }
        bytes.extend_from_slice(&chunk[..count]);
        if bytes.len() > MAX_HEADERS {
            anyhow::bail!("headers too large");
        }
        if let Some(position) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            break position;
        }
    };
    let headers = String::from_utf8(bytes[..header_end].to_vec())?;
    let mut lines = headers.lines();
    let start = lines.next().context("missing request line")?;
    let mut parts = start.split_whitespace();
    let method = parts.next().context("missing method")?.to_owned();
    let path = parts.next().context("missing path")?.to_owned();
    let mut content_length = 0;
    let mut headers = BTreeMap::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                content_length = value.trim().parse::<usize>()?;
            }
            headers.insert(name.to_ascii_lowercase(), value.trim().to_owned());
        }
    }
    if content_length > MAX_BODY {
        anyhow::bail!("body too large");
    }
    let mut body = bytes[header_end + 4..].to_vec();
    while body.len() < content_length {
        let count = socket.read(&mut chunk).await?;
        if count == 0 {
            anyhow::bail!("connection closed before body");
        }
        body.extend_from_slice(&chunk[..count]);
    }
    if body.len() != content_length {
        anyhow::bail!("pipelined requests are unsupported");
    }
    let body = if content_length == 0 {
        Value::Null
    } else {
        serde_json::from_slice(&body)?
    };
    Ok(Request {
        method,
        path,
        headers,
        body,
    })
}

fn constant_time_equal(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.iter()
        .zip(right)
        .fold(0, |difference, (a, b)| difference | (a ^ b))
        == 0
}

async fn write_json(socket: &mut TcpStream, status: u16, body: Value) -> anyhow::Result<()> {
    let body = serde_json::to_vec(&body)?;
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        402 => "Payment Required",
        404 => "Not Found",
        413 => "Payload Too Large",
        422 => "Unprocessable Entity",
        _ => "Internal Server Error",
    };
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    socket.write_all(response.as_bytes()).await?;
    socket.write_all(&body).await?;
    Ok(())
}
