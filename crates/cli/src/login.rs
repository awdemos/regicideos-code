use std::{path::PathBuf, time::Duration};

use anyhow::Context;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Serialize, Deserialize)]
pub struct TokenFile {
    pub api_base: String,
    pub access_token: String,
}

pub async fn login(api_base: String) -> anyhow::Result<()> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
        .build()?;
    let base = api_base.trim_end_matches('/');
    let started: Value = client
        .post(format!("{base}/api/code/device/start"))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let device_code = started["device_code"]
        .as_str()
        .context("missing device_code")?;
    let user_code = started["user_code"].as_str().context("missing user_code")?;
    let verification_uri = started["verification_uri"]
        .as_str()
        .context("missing verification_uri")?;
    println!("Open {verification_uri} and approve code {user_code}");
    for _ in 0..300 {
        let response = client
            .post(format!("{base}/api/code/device/poll"))
            .json(&json!({"device_code": device_code}))
            .send()
            .await?;
        if response.status() == 428 {
            tokio::time::sleep(Duration::from_secs(2)).await;
            continue;
        }
        let body: Value = response.error_for_status()?.json().await?;
        let access_token = body["access_token"]
            .as_str()
            .context("missing access_token")?;
        save_token(&TokenFile {
            api_base: base.to_owned(),
            access_token: access_token.to_owned(),
        })?;
        println!("Device approved. Token saved.");
        return Ok(());
    }
    anyhow::bail!("device approval expired")
}

pub fn load_token() -> anyhow::Result<TokenFile> {
    let text = std::fs::read_to_string(token_path()?)
        .context("no CLI token found; run regicideos login first")?;
    Ok(serde_json::from_str(&text)?)
}

fn save_token(token: &TokenFile) -> anyhow::Result<()> {
    let directory = config_dir()?;
    std::fs::create_dir_all(&directory)?;
    let path = token_path()?;
    std::fs::write(&path, serde_json::to_string_pretty(token)?)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

fn config_dir() -> anyhow::Result<PathBuf> {
    if let Some(path) = std::env::var_os("REGICIDEOS_CONFIG_HOME") {
        return Ok(path.into());
    }
    let home = std::env::var_os("HOME").context("HOME is not set")?;
    Ok(PathBuf::from(home).join(".config").join("regicideos"))
}

fn token_path() -> anyhow::Result<PathBuf> {
    Ok(config_dir()?.join("token.json"))
}
