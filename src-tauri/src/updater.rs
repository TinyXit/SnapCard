//! SnapCard 更新检查：固定访问 BumpAPI `/api/v1/check`，强制验证响应 ECDSA P-256 签名。
//! 更新包只从已签名清单给出的地址下载并校验 SHA-256；安装由用户明确点击「安装更新并重启」触发。

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use p256::ecdsa::signature::Verifier;
use p256::ecdsa::{Signature, VerifyingKey};
use p256::pkcs8::DecodePublicKey;
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter};

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
/// BumpAPI 应用标识（公开值，不是管理密钥）。
pub const BUMP_APP_KEY: &str = "app_b243bd1218e3c8f8361bb5f4";
pub const BUMP_API_BASE: &str = "https://bump.tinyaii.cn";
const BUMP_CHANNEL: &str = "stable";
const BUMP_PLATFORM: &str = "windows-x64";
const BUMP_SIGNATURE_ALG: &str = "ecdsa-p256-sha256-v1";
const BUMP_KEY_ID: &str = "195f3d19";
const MAX_UPDATE_BYTES: u64 = 300 * 1024 * 1024;

/// 来自 `GET https://bump.tinyaii.cn/api/v1/pubkey` 的 SPKI PEM 公钥（ECDSA P-256）。
const BUMP_PUBLIC_KEY_PEM: &str = "-----BEGIN PUBLIC KEY-----\nMFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEZkABFuBFGkc/O9Q7HpUsjIzp9ybz\npyqHjqd5dhdcT6Cq8j7/6p/nunbRGIJMAeRfR4nVGJhjCp/7ZiiE6R4Nkg==\n-----END PUBLIC KEY-----\n";

#[derive(Debug, Clone, Serialize)]
pub struct UpdateStatus {
    pub current_version: String,
    pub latest_version: Option<String>,
    pub available: bool,
    pub force_update: bool,
    pub notes: String,
    pub published_at: String,
    pub channel: String,
    pub platform: String,
    pub asset_name: Option<String>,
    pub sha256: Option<String>,
    pub download_url: Option<String>,
    pub checked_at: u64,
    pub error: Option<String>,
    pub downloaded_path: Option<String>,
    pub downloaded_version: Option<String>,
    pub download_ready: bool,
}

impl UpdateStatus {
    fn initial() -> Self {
        Self {
            current_version: CURRENT_VERSION.to_string(),
            latest_version: None,
            available: false,
            force_update: false,
            notes: String::new(),
            published_at: String::new(),
            channel: BUMP_CHANNEL.to_string(),
            platform: BUMP_PLATFORM.to_string(),
            asset_name: None,
            sha256: None,
            download_url: None,
            checked_at: 0,
            error: None,
            downloaded_path: None,
            downloaded_version: None,
            download_ready: false,
        }
    }
}

static STATUS: Mutex<Option<UpdateStatus>> = Mutex::new(None);
static CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();

fn client() -> Result<reqwest::Client, String> {
    match CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .user_agent(format!("SnapCard/{CURRENT_VERSION}"))
            .build()
            .map_err(|e| format!("初始化更新客户端失败：{e}"))
    }) {
        Ok(c) => Ok(c.clone()),
        Err(e) => Err(e.clone()),
    }
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn get_status() -> Option<UpdateStatus> {
    STATUS.lock().ok().and_then(|g| g.clone())
}

fn emit_status(status: UpdateStatus, app: Option<&AppHandle>) {
    if let Ok(mut guard) = STATUS.lock() {
        *guard = Some(status.clone());
    }
    if let Some(app) = app {
        let _ = app.emit("update-status", &status);
        if status.available {
            if let (Some(tray), Some(version)) = (app.tray_by_id("snapcard-tray"), &status.latest_version) {
                let _ = tray.set_tooltip(Some(&format!("SnapCard · 发现新版本 v{version} · 双击设置")));
            }
        }
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    format!("{:x}", h.finalize())
}

fn canonical_assets(resp: &Value) -> String {
    let mut items: Vec<(String, String, String)> = resp
        .get("assets")
        .and_then(|a| a.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|a| {
                    let platform = a.get("platform")?.as_str()?.to_string();
                    let url = a.get("url")?.as_str()?.to_string();
                    let sha = a.get("sha256")?.as_str()?.to_string();
                    Some((platform, url, sha))
                })
                .collect()
        })
        .unwrap_or_default();
    items.sort_by(|a, b| a.0.cmp(&b.0));
    items
        .iter()
        .map(|(p, u, s)| format!("{p}|{u}|{s}"))
        .collect::<Vec<_>>()
        .join(";")
}

/// 按 `/api/v1/pubkey` 的 payload_format 重建待签名串（12 行，末尾无换行）。
fn build_signed_payload(resp: &Value) -> Result<String, String> {
    let get = |key: &str| -> Result<String, String> {
        resp.get(key)
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .ok_or_else(|| format!("BumpAPI 响应缺少字段 {key}"))
    };
    let app_key = get("app_key")?;
    let current_version = get("current_version")?;
    let latest_version = get("latest_version")?;
    let release_notes = resp.get("release_notes").and_then(|v| v.as_str()).unwrap_or("");
    let notes_hash = sha256_hex(release_notes.as_bytes());
    let force_update = resp.get("force_update").and_then(|v| v.as_bool()).unwrap_or(false);
    let publish_time = get("publish_time")?;
    let platform = get("platform")?;
    let download_url = get("download_url")?;
    let sha256 = get("sha256")?;
    let channel = get("channel")?;
    let assets = canonical_assets(resp);
    Ok(format!(
        "v1\napp_key={app_key}\ncurrent_version={current_version}\nlatest_version={latest_version}\nrelease_notes_sha256={notes_hash}\nforce_update={force_update}\npublish_time={publish_time}\nplatform={platform}\ndownload_url={download_url}\nsha256={sha256}\nchannel={channel}\nassets={assets}"
    ))
}

fn verify_bump_signature(payload: &str, signature_b64: &str) -> Result<(), String> {
    let key = VerifyingKey::from_public_key_pem(BUMP_PUBLIC_KEY_PEM)
        .map_err(|e| format!("内置验签公钥解析失败：{e}"))?;
    let raw = base64::engine::general_purpose::STANDARD
        .decode(signature_b64.trim())
        .map_err(|e| format!("签名 base64 解码失败：{e}"))?;
    if raw.len() != 64 {
        return Err(format!("签名长度错误：期望 64 字节 P1363，实际 {} 字节", raw.len()));
    }
    let sig = Signature::from_slice(&raw).map_err(|e| format!("签名格式无效：{e}"))?;
    key.verify(payload.as_bytes(), &sig)
        .map_err(|_| "ECDSA P-256 签名与清单内容不匹配".to_string())
}

fn extract_asset_name(url: &str, version: &str) -> String {
    let name = url
        .split('?')
        .next()
        .unwrap_or(url)
        .rsplit('/')
        .next()
        .unwrap_or("")
        .trim();
    if name.is_empty() {
        format!("SnapCard_{version}_x64-setup.exe")
    } else {
        name.to_string()
    }
}

fn valid_version(value: &str) -> bool {
    let parts: Vec<&str> = value.split('.').collect();
    (2..=4).contains(&parts.len())
        && parts.iter().all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()))
}

fn version_numbers(value: &str) -> Option<Vec<u64>> {
    if !valid_version(value) {
        return None;
    }
    value.split('.').map(|part| part.parse::<u64>().ok()).collect()
}

fn latest_is_newer(latest: &str, current: &str) -> bool {
    let (Some(a), Some(b)) = (version_numbers(latest), version_numbers(current)) else {
        return false;
    };
    let n = a.len().max(b.len());
    for i in 0..n {
        let (x, y) = (a.get(i).copied().unwrap_or(0), b.get(i).copied().unwrap_or(0));
        if x != y {
            return x > y;
        }
    }
    false
}

fn fail_check(mut status: UpdateStatus, app: Option<&AppHandle>, manual: bool, msg: String) -> Result<UpdateStatus, String> {
    crate::debug_log(format!("update: check failed: {msg}"));
    if manual {
        status.checked_at = now_millis();
        status.error = Some(msg.clone());
        emit_status(status, app);
    }
    Err(msg)
}

/// 查询更新。`manual = true` 时在界面保留失败原因；启动自动检查失败只写日志、不打扰截图。
pub async fn check_update(app: Option<AppHandle>, manual: bool) -> Result<UpdateStatus, String> {
    let client = client()?;
    let base = BUMP_API_BASE.to_string();
    #[cfg(debug_assertions)]
    let reported_version = std::env::var("SNAPCARD_UPDATE_TEST_VERSION")
        .ok()
        .filter(|v| valid_version(v))
        .unwrap_or_else(|| CURRENT_VERSION.to_string());
    #[cfg(not(debug_assertions))]
    let reported_version = CURRENT_VERSION.to_string();
    #[cfg(debug_assertions)]
    let app_key = std::env::var("SNAPCARD_UPDATE_TEST_APP_KEY")
        .ok()
        .filter(|v| v.starts_with("app_"))
        .unwrap_or_else(|| BUMP_APP_KEY.to_string());
    #[cfg(not(debug_assertions))]
    let app_key = BUMP_APP_KEY.to_string();
    let check_url = format!("{base}/api/v1/check");
    crate::debug_log(format!(
        "update: BumpAPI checking {check_url} app_key={app_key} current={reported_version} platform={BUMP_PLATFORM} channel={BUMP_CHANNEL}"
    ));
    let resp = match client
        .get(&check_url)
        .query(&[
            ("app_key", app_key.as_str()),
            ("current_version", reported_version.as_str()),
            ("platform", BUMP_PLATFORM),
            ("channel", BUMP_CHANNEL),
        ])
        .timeout(Duration::from_secs(15))
        .header("Accept", "application/json")
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => return fail_check(UpdateStatus::initial(), app.as_ref(), manual, format!("检查更新失败：{e}")),
    };
    let status_code = resp.status();
    let raw_text = resp.text().await.unwrap_or_default();
    if !status_code.is_success() {
        let detail = serde_json::from_str::<Value>(&raw_text)
            .ok()
            .and_then(|v| v.get("message").and_then(|m| m.as_str()).map(|s| s.to_string()))
            .unwrap_or_else(|| raw_text.chars().take(200).collect());
        return fail_check(
            UpdateStatus::initial(),
            app.as_ref(),
            manual,
            format!("检查更新失败：BumpAPI HTTP {}（{}）", status_code.as_u16(), detail),
        );
    }
    let value: Value = match serde_json::from_str(&raw_text) {
        Ok(v) => v,
        Err(e) => return fail_check(UpdateStatus::initial(), app.as_ref(), manual, format!("解析 BumpAPI 响应失败：{e}")),
    };
    let has_update = match value.get("has_update").and_then(|v| v.as_bool()) {
        Some(v) => v,
        None => return fail_check(UpdateStatus::initial(), app.as_ref(), manual, "BumpAPI 响应缺少 has_update".into()),
    };
    if !has_update {
        let st = UpdateStatus {
            current_version: reported_version.clone(),
            checked_at: now_millis(),
            ..UpdateStatus::initial()
        };
        crate::debug_log(format!("update: BumpAPI result has_update=false current={reported_version}"));
        emit_status(st.clone(), app.as_ref());
        return Ok(st);
    }

    let sig_alg = value.get("signature_alg").and_then(|v| v.as_str()).unwrap_or("");
    let key_id = value.get("key_id").and_then(|v| v.as_str()).unwrap_or("");
    let signature = value.get("signature").and_then(|v| v.as_str()).unwrap_or("");
    let app_key_echo = value.get("app_key").and_then(|v| v.as_str()).unwrap_or("");
    let current_echo = value.get("current_version").and_then(|v| v.as_str()).unwrap_or("");
    let rejected = |msg: String| -> Result<UpdateStatus, String> {
        let mut st = UpdateStatus::initial();
        st.current_version = reported_version.clone();
        fail_check(st, app.as_ref(), true, msg)
    };
    if sig_alg != BUMP_SIGNATURE_ALG {
        return rejected(format!("不支持的更新签名算法：{sig_alg}，已拒绝更新"));
    }
    if key_id != BUMP_KEY_ID {
        return rejected(format!("更新签名公钥 id 不匹配（收到 {key_id}，内置 {BUMP_KEY_ID}），已拒绝更新"));
    }
    if app_key_echo != app_key || current_echo != reported_version {
        return rejected("BumpAPI 响应回显的 app_key/current_version 与请求不一致，已拒绝更新".into());
    }
    let payload = match build_signed_payload(&value) {
        Ok(p) => p,
        Err(e) => return rejected(format!("更新响应字段不完整：{e}，已拒绝更新")),
    };
    if let Err(e) = verify_bump_signature(&payload, signature) {
        crate::debug_log(format!("update: BumpAPI verify failed ({e}); payload={payload:?}"));
        return rejected(format!("更新签名校验失败（{e}），已拒绝更新"));
    }
    crate::debug_log("update: BumpAPI signature verified OK (ecdsa-p256-sha256-v1)");

    let latest = value.get("latest_version").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let notes = value.get("release_notes").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let force_update = value.get("force_update").and_then(|v| v.as_bool()).unwrap_or(false);
    let publish_time = value.get("publish_time").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let download_url = value.get("download_url").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let sha256 = value.get("sha256").and_then(|v| v.as_str()).unwrap_or("").to_lowercase();
    let channel = value.get("channel").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let platform = value.get("platform").and_then(|v| v.as_str()).unwrap_or("").to_string();
    if !latest_is_newer(&latest, &reported_version) {
        return rejected(format!("已签名清单没有提供比当前 v{reported_version} 更新的版本（latest={latest}）"));
    }
    if !(download_url.starts_with("https://") || download_url.starts_with("http://")) {
        return rejected("更新清单下载地址不是 HTTP(S) 链接，已拒绝更新".into());
    }
    if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return rejected("更新清单缺少有效的 SHA-256，已拒绝更新".into());
    }
    if channel != BUMP_CHANNEL || platform != BUMP_PLATFORM {
        return rejected(format!("更新清单通道/平台不符（channel={channel}, platform={platform}）"));
    }
    let asset_name = Some(extract_asset_name(&download_url, &latest));
    let mut status = UpdateStatus {
        current_version: reported_version.clone(),
        latest_version: Some(latest.clone()),
        available: true,
        force_update,
        notes,
        published_at: publish_time,
        channel,
        platform,
        asset_name,
        sha256: Some(sha256),
        download_url: Some(download_url),
        checked_at: now_millis(),
        error: None,
        downloaded_path: None,
        downloaded_version: None,
        download_ready: false,
    };
    if let Ok(prev) = STATUS.lock() {
        if let Some(prev) = prev.as_ref() {
            if prev.downloaded_version.as_deref() == Some(latest.as_str()) && prev.download_ready {
                if let Some(path) = &prev.downloaded_path {
                    if std::path::Path::new(path).is_file() {
                        status.downloaded_path = Some(path.clone());
                        status.downloaded_version = Some(latest.clone());
                        status.download_ready = true;
                    }
                }
            }
        }
    }
    crate::debug_log(format!(
        "update: BumpAPI available latest={} current={} force={} asset={:?}",
        latest, reported_version, status.force_update, status.asset_name
    ));
    emit_status(status.clone(), app.as_ref());
    Ok(status)
}

fn safe_file_component(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' })
        .collect()
}

/// 下载当前已验签的安装器到 `%APPDATA%\\SnapCard\\updates`，写盘前校验 SHA-256。
pub async fn download_update(app: AppHandle) -> Result<UpdateStatus, String> {
    let mut status = get_status().ok_or_else(|| "请先检查更新".to_string())?;
    if !status.available {
        return Err("当前已是最新版本".into());
    }
    if status.download_ready {
        if let Some(path) = &status.downloaded_path {
            if std::path::Path::new(path).is_file() {
                return Ok(status);
            }
        }
    }
    let version = status.latest_version.clone().ok_or_else(|| "更新响应缺少版本号".to_string())?;
    if !valid_version(&version) {
        return Err("更新版本号格式无效".into());
    }
    let asset_name = status.asset_name.clone().unwrap_or_else(|| format!("SnapCard_{version}_x64-setup.exe"));
    let base_name = asset_name.rsplit(['/', '\\']).next().unwrap_or("SnapCard_update.exe");
    let safe_name = safe_file_component(base_name);
    let safe_name = if safe_name.to_ascii_lowercase().ends_with(".exe") {
        safe_name
    } else {
        format!("{safe_name}.exe")
    };
    let url = status.download_url.clone().ok_or_else(|| "更新响应缺少下载地址".to_string())?;
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("更新下载地址不是 HTTP(S) 链接".into());
    }
    let expected = status.sha256.clone().filter(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| "更新清单缺少有效 SHA-256，已拒绝下载".to_string())?;
    let dir = crate::data_dir().join("updates");
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建更新目录失败：{e}"))?;
    let path = dir.join(format!("{}-{}", safe_file_component(&version), safe_name));
    let client = client()?;
    crate::debug_log(format!("update: downloading {url} -> {}", path.display()));
    let resp = client.get(&url).timeout(Duration::from_secs(300)).send().await.map_err(|e| {
        let msg = format!("下载更新失败：{e}");
        status.error = Some(msg.clone());
        emit_status(status.clone(), Some(&app));
        msg
    })?;
    let code = resp.status();
    if !code.is_success() {
        let msg = format!("下载更新失败：HTTP {}", code.as_u16());
        status.error = Some(msg.clone());
        emit_status(status.clone(), Some(&app));
        return Err(msg);
    }
    if resp.content_length().unwrap_or(0) > MAX_UPDATE_BYTES {
        let msg = "更新安装包超过 300 MiB 安全上限，已拒绝下载".to_string();
        status.error = Some(msg.clone());
        emit_status(status.clone(), Some(&app));
        return Err(msg);
    }
    let bytes = resp.bytes().await.map_err(|e| {
        let msg = format!("读取更新包失败：{e}");
        status.error = Some(msg.clone());
        emit_status(status.clone(), Some(&app));
        msg
    })?;
    if bytes.len() as u64 > MAX_UPDATE_BYTES {
        let msg = "更新安装包超过 300 MiB 安全上限，已拒绝保存".to_string();
        status.error = Some(msg.clone());
        emit_status(status.clone(), Some(&app));
        return Err(msg);
    }
    let actual = sha256_hex(&bytes);
    if actual != expected {
        let msg = format!("安装包 SHA-256 校验失败：期望 {expected}，实际 {actual}");
        status.error = Some(msg.clone());
        emit_status(status.clone(), Some(&app));
        return Err(msg);
    }
    let tmp = path.with_extension("exe.part");
    std::fs::write(&tmp, &bytes).map_err(|e| format!("写入更新包失败：{e}"))?;
    if path.exists() {
        std::fs::remove_file(&path).map_err(|e| format!("替换旧更新包失败：{e}"))?;
    }
    std::fs::rename(&tmp, &path).map_err(|e| format!("保存更新包失败：{e}"))?;
    status.downloaded_path = Some(path.to_string_lossy().to_string());
    status.downloaded_version = Some(version);
    status.download_ready = true;
    status.error = None;
    emit_status(status.clone(), Some(&app));
    crate::debug_log(format!("update: downloaded {} bytes to {}", bytes.len(), path.display()));
    Ok(status)
}

fn ps_single_quote(s: &str) -> String {
    s.replace('\'', "''")
}

/// 用户明确确认后：启动隐藏 PowerShell 助手，等 SnapCard 退出，按当前安装目录静默升级并重启。
pub fn install_downloaded_update(app: &AppHandle) -> Result<(), String> {
    let status = get_status().ok_or_else(|| "请先检查更新".to_string())?;
    let path = status.downloaded_path.ok_or_else(|| "请先下载更新".to_string())?;
    if !status.download_ready || !std::path::Path::new(&path).is_file() {
        return Err("更新安装包不存在，请重新下载".into());
    }
    if !path.to_ascii_lowercase().ends_with(".exe") {
        return Err("更新包格式不正确".into());
    }
    let current = std::env::current_exe().map_err(|e| format!("获取当前程序路径失败：{e}"))?;
    let install_dir = current.parent().ok_or_else(|| "无法确定 SnapCard 安装目录".to_string())?;
    if !install_dir.join("uninstall.exe").is_file() {
        return Err("仅通过 NSIS 安装版支持一键安装更新，请手动运行下载的安装包".into());
    }
    let script = format!(
        "$ErrorActionPreference='Stop'\nStart-Sleep -Seconds 2\ntry {{\n  $p = Start-Process -FilePath '{installer}' -ArgumentList '/S','/D={dir}' -PassThru -Wait\n  if ($p.ExitCode -ne 0) {{ throw \"installer exit $($p.ExitCode)\" }}\n  if (Test-Path -LiteralPath '{exe}') {{ Start-Process -FilePath '{exe}' }}\n}} catch {{\n  Set-Content -LiteralPath '{log}' -Value $_.Exception.Message -Encoding UTF8\n}}",
        installer = ps_single_quote(&path),
        dir = ps_single_quote(&install_dir.to_string_lossy()),
        exe = ps_single_quote(&current.to_string_lossy()),
        log = ps_single_quote(&crate::data_dir().join("updates").join("install-error.log").to_string_lossy()),
    );
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let script_path = crate::data_dir().join("updates").join("install-update.ps1");
        // Windows PowerShell 5.1 对无 BOM 脚本按系统 ANSI 解码；安装路径常含中文（如 E:\截图\SnapCard），
        // 必须带 UTF-8 BOM，否则助手脚本读坏路径而静默无法升级。
        let mut script_bytes = Vec::with_capacity(script.len() + 3);
        script_bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
        script_bytes.extend_from_slice(script.as_bytes());
        std::fs::write(&script_path, script_bytes).map_err(|e| format!("写入更新助手脚本失败：{e}"))?;
        let ps = std::env::var("SystemRoot")
            .map(|r| format!("{r}\\System32\\WindowsPowerShell\\v1.0\\powershell.exe"))
            .unwrap_or_else(|_| "powershell.exe".to_string());
        Command::new(ps)
            .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-WindowStyle", "Hidden", "-File"])
            .arg(&script_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("启动更新助手失败：{e}"))?;
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = script;
        return Err("当前平台不支持自动安装更新".into());
    }
    crate::debug_log(format!("update: installer helper launched for {path}; exiting app"));
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(450));
        app.exit(0);
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_require_two_to_four_numeric_parts_and_strictly_newer() {
        assert!(valid_version("0.9.4"));
        assert!(valid_version("1.2.3.4"));
        assert!(!valid_version("1"));
        assert!(!valid_version("1.2.3.4.5"));
        assert!(!valid_version("1.2-beta"));
        assert!(latest_is_newer("0.9.5", "0.9.4"));
        assert!(latest_is_newer("0.10.0", "0.9.9"));
        assert!(latest_is_newer("1.0", "0.9.9.9"));
        assert!(!latest_is_newer("0.9.4", "0.9.4"));
        assert!(!latest_is_newer("0.9.3", "0.9.4"));
    }

    #[test]
    fn signed_payload_uses_response_echo_sorted_assets_and_exact_notes_bytes() {
        let v = serde_json::json!({
            "app_key": BUMP_APP_KEY, "current_version": "0.9.3", "latest_version": "0.9.4",
            "release_notes": "修复更新\n中文说明", "force_update": false, "publish_time": "2026-12-22T19:00:00+08:00",
            "platform": "windows-x64", "download_url": "https://example.test/SnapCard.exe",
            "sha256": "a".repeat(64), "channel": "stable",
            "assets": [
                {"platform": "windows-x64", "url": "https://example.test/SnapCard.exe", "sha256": "a".repeat(64)},
                {"platform": "macos-arm64", "url": "https://example.test/SnapCard.dmg", "sha256": "b".repeat(64)}
            ]
        });
        let p = build_signed_payload(&v).unwrap();
        assert!(p.starts_with("v1\napp_key=app_b243bd1218e3c8f8361bb5f4\ncurrent_version=0.9.3\nlatest_version=0.9.4\n"));
        assert!(p.contains(&format!("release_notes_sha256={}", sha256_hex("修复更新\n中文说明".as_bytes()))));
        assert!(p.ends_with("channel=stable\nassets=macos-arm64|https://example.test/SnapCard.dmg|bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb;windows-x64|https://example.test/SnapCard.exe|aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"));
    }

    #[test]
    fn tampered_payload_fails_ecdsa_verification() {
        let payload = "v1\napp_key=x";
        let fake = base64::engine::general_purpose::STANDARD.encode([0u8; 64]);
        assert!(verify_bump_signature(payload, &fake).is_err());
    }
}
