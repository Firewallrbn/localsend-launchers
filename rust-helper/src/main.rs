mod bridge;
mod tls;
use reqwest::{Body, Client};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::CStr;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::os::raw::{c_char, c_long};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::AsyncReadExt;
use tokio::net::TcpStream;
use tokio::task::JoinSet;
use tokio_util::io::ReaderStream;
use uuid::Uuid;

extern "C" {
    fn pb_inspect_json() -> *mut c_char;
    fn pb_image(len: *mut usize) -> *mut c_char;
    fn pb_revision() -> c_long;
    fn pb_read_text() -> *mut c_char;
    fn pb_free_str(s: *mut c_char);
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClipboardInfo {
    kind: String,
    summary: String,
    revision: i64,
    #[serde(default)]
    paths: Vec<String>,
    #[serde(default)]
    ext: Option<String>,
    #[serde(default)]
    mime: Option<String>,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    length: Option<usize>,
    #[serde(default)]
    file_count: Option<usize>,
    #[serde(default)]
    dir_count: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeviceInfo {
    alias: String,
    version: String,
    device_model: String,
    device_type: String,
    fingerprint: String,
    ip: String,
    port: u16,
    protocol: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RemoteInfoResp {
    alias: Option<String>,
    version: Option<String>,
    device_model: Option<String>,
    device_type: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DiscoverOutput {
    self_alias: String,
    devices: Vec<DeviceInfo>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SenderInfo {
    alias: String,
    version: String,
    device_model: String,
    device_type: String,
    fingerprint: String,
    port: u16,
    protocol: String,
    download: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct FileMeta {
    id: String,
    file_name: String,
    size: u64,
    file_type: String,
    sha256: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    preview: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PrepareUploadRequest {
    info: SenderInfo,
    files: BTreeMap<String, FileMeta>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PrepareUploadResponse {
    session_id: Option<String>,
    #[serde(default)]
    files: HashMap<String, String>,
}

enum PayloadSource {
    Bytes(Vec<u8>),
    File(PathBuf, fs::Metadata),
}

struct OutgoingItem {
    meta: FileMeta,
    source: PayloadSource,
}

fn inspect_clipboard() -> Result<ClipboardInfo, String> {
    unsafe {
        let ptr = pb_inspect_json();
        if ptr.is_null() {
            return Err("Cannot read clipboard".into());
        }
        let info = serde_json::from_slice(CStr::from_ptr(ptr).to_bytes());
        pb_free_str(ptr);
        info.map_err(|_| "Clipboard unavailable, refresh and retry".into())
    }
}

fn read_clipboard_text() -> Option<String> {
    unsafe {
        let ptr = pb_read_text();
        if ptr.is_null() {
            return None;
        }
        let s = CStr::from_ptr(ptr).to_string_lossy().into_owned();
        pb_free_str(ptr);
        if s.is_empty() {
            None
        } else {
            Some(s)
        }
    }
}

fn config_dir() -> Result<PathBuf, String> {
    let home = std::env::var_os("HOME")
        .filter(|s| !s.is_empty())
        .ok_or("Missing HOME")?;
    Ok(PathBuf::from(home).join(".config/localsend-tinycast"))
}

fn log_debug(msg: &str) {
    let Ok(dir) = config_dir() else { return };
    let log_path = dir.join("debug.log");
    use std::os::unix::fs::OpenOptionsExt;
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if let Ok(mut f) = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(log_path)
    {
        let _ = writeln!(f, "[{ts}] {msg}");
    }
}

fn fast_hostname() -> String {
    Command::new("/bin/hostname")
        .arg("-s")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Mac".into())
}

fn get_local_ipv4_and_subnets() -> (HashSet<Ipv4Addr>, Vec<(u32, u32)>) {
    let mut locals = HashSet::new();
    locals.insert(Ipv4Addr::LOCALHOST);
    let mut subnets = Vec::new();

    if let Ok(out) = Command::new("/sbin/ifconfig").output() {
        let text = String::from_utf8_lossy(&out.stdout);
        for line in text.lines() {
            let trimmed = line.trim();
            if !trimmed.starts_with("inet ") {
                continue;
            }
            let parts: Vec<&str> = trimmed.split_whitespace().collect();
            if parts.len() < 4 {
                continue;
            }
            let Ok(ip) = parts[1].parse::<Ipv4Addr>() else {
                continue;
            };
            locals.insert(ip);
            if !ip.is_private() {
                continue;
            }
            let mask = parts
                .iter()
                .position(|&p| p == "netmask")
                .and_then(|i| parts.get(i + 1))
                .and_then(|hex| u32::from_str_radix(hex.trim_start_matches("0x"), 16).ok())
                .unwrap_or(0xFFFF_FF00);
            // Cap at /24 to keep sweep fast
            let capped_mask = mask | 0xFFFF_FF00;
            let net = u32::from(ip) & capped_mask;
            subnets.push((net, capped_mask));
        }
    }
    (locals, subnets)
}

fn get_arp_ips() -> Vec<Ipv4Addr> {
    let mut res = Vec::new();
    if let Ok(out) = Command::new("/usr/sbin/arp").arg("-an").output() {
        let text = String::from_utf8_lossy(&out.stdout);
        for token in text.split(&['(', ')'][..]) {
            if let Ok(ip) = token.parse::<Ipv4Addr>() {
                if !ip.is_multicast()
                    && !ip.is_loopback()
                    && !ip.is_link_local()
                    && ip.octets()[3] != 255
                {
                    res.push(ip);
                }
            }
        }
    }
    res
}

async fn response_bytes(mut response: reqwest::Response) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "Incomplete response")? {
        if bytes.len() + chunk.len() > 1024 * 1024 {
            return Err("Response too large".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

async fn probe_device(client: &Client, ip: Ipv4Addr, port: u16) -> Option<DeviceInfo> {
    let url = format!("https://{ip}:{port}/api/localsend/v2/info");
    let resp = client
        .get(url)
        .timeout(Duration::from_millis(3000))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let der = resp
        .extensions()
        .get::<reqwest::tls::TlsInfo>()?
        .peer_certificate()?;
    let fingerprint = tls::fingerprint(der);
    let info: RemoteInfoResp = serde_json::from_slice(&response_bytes(resp).await.ok()?).ok()?;
    let alias = info.alias?.trim().to_string();
    let version = info.version?;
    if alias.is_empty() || alias.len() > 256 || !version.starts_with("2.") {
        return None;
    }
    Some(DeviceInfo {
        alias,
        version,
        device_model: info.device_model.unwrap_or_default(),
        device_type: info.device_type.unwrap_or_else(|| "desktop".into()),
        fingerprint,
        ip: ip.to_string(),
        port,
        protocol: "https".into(),
    })
}

async fn cmd_discover(port: u16, known: Vec<String>) -> Result<DiscoverOutput, String> {
    let (client, _) = tls::client(&config_dir()?, None)?;
    let (local_ips, subnets) = get_local_ipv4_and_subnets();

    let mut candidates: HashSet<Ipv4Addr> = HashSet::new();
    // Devices seen before may be dozing, so they get longer to answer than a blind sweep.
    let mut seen = get_arp_ips();
    seen.extend(known.iter().filter_map(|k| k.parse::<Ipv4Addr>().ok()));
    let seen: HashSet<Ipv4Addr> = seen.into_iter().collect();
    candidates.extend(&seen);
    for (net, mask) in subnets {
        let host_count = (!mask).saturating_sub(1);
        for offset in 1..=host_count {
            candidates.insert(Ipv4Addr::from(net + offset));
        }
    }
    if cfg!(feature = "test-pasteboard") {
        candidates = HashSet::from([Ipv4Addr::LOCALHOST]);
    } else {
        candidates.retain(|ip| ip.is_private() && !local_ips.contains(ip));
    }

    // GUI apps on macOS can inherit a 256-descriptor limit.
    let slots = std::sync::Arc::new(tokio::sync::Semaphore::new(160));
    let candidate_count = candidates.len();
    let sweep = std::time::Instant::now();
    let mut tcp_tasks = JoinSet::new();
    for ip in candidates {
        let slots = slots.clone();
        let tcp_timeout = Duration::from_millis(if seen.contains(&ip) { 2500 } else { 650 });
        tcp_tasks.spawn(async move {
            let _permit = slots.acquire().await.ok()?;
            let addr = SocketAddrV4::new(ip, port);
            match tokio::time::timeout(tcp_timeout, TcpStream::connect(addr)).await {
                Ok(Ok(_)) => Some(Ok(ip)),
                Ok(Err(e)) => Some(Err(e.kind())),
                Err(_) => None,
            }
        });
    }

    let base_alias = fast_hostname();
    let self_client = client.clone();
    let self_handle = tokio::spawn(async move {
        probe_device(&self_client, Ipv4Addr::LOCALHOST, port)
            .await
            .map(|d| d.alias)
    });

    let mut open_ips = Vec::new();
    let mut refused_routes = 0;
    while let Some(res) = tcp_tasks.join_next().await {
        match res {
            Ok(Some(Ok(ip))) => open_ips.push(ip),
            Ok(Some(Err(std::io::ErrorKind::HostUnreachable))) => refused_routes += 1,
            _ => {}
        }
    }
    // Without the Local Network permission macOS rejects every address at once, while a real
    // sweep always waits for the silent ones.
    if candidate_count > 0
        && refused_routes == candidate_count
        && sweep.elapsed() < Duration::from_millis(500)
    {
        self_handle.abort();
        log_debug("discover blocked by local network privacy");
        return Err("macOS blocked the network scan. Allow it in System Settings › Privacy & Security › Local Network, then refresh.".into());
    }

    let self_alias = self_handle.await.ok().flatten().unwrap_or(base_alias);

    let mut probe_tasks = JoinSet::new();
    let open_count = open_ips.len();
    for ip in open_ips {
        let c = client.clone();
        probe_tasks.spawn(async move { probe_device(&c, ip, port).await });
    }

    let mut devices = Vec::new();
    while let Some(res) = probe_tasks.join_next().await {
        if let Ok(Some(dev)) = res {
            devices.push(dev);
        }
    }

    log_debug(&format!(
        "discover port={port} candidates={candidate_count} reachable={open_count} devices={}",
        devices.len()
    ));
    devices.sort_by(|a, b| {
        a.alias
            .to_lowercase()
            .cmp(&b.alias.to_lowercase())
            .then_with(|| a.ip.cmp(&b.ip))
    });

    Ok(DiscoverOutput {
        self_alias,
        devices,
    })
}

async fn sha256_file(path: &Path) -> Result<(fs::Metadata, String), String> {
    let mut f = tokio::fs::File::open(path)
        .await
        .map_err(|e| format!("open {}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let meta = f.metadata().await.map_err(|e| e.to_string())?;
    loop {
        let n = f
            .read(&mut buf)
            .await
            .map_err(|e| format!("read {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok((meta, format!("{:x}", hasher.finalize())))
}

fn collect_paths_recursive(
    root: &Path,
    base_prefix: &str,
    out: &mut Vec<(PathBuf, String)>,
) -> Result<(), String> {
    let entries = fs::read_dir(root).map_err(|e| format!("read dir {}: {e}", root.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
        if meta.file_type().is_symlink() {
            continue;
        }
        let rel = format!("{base_prefix}/{name}");
        if meta.is_dir() {
            collect_paths_recursive(&path, &rel, out)?;
        } else if meta.is_file() {
            out.push((path, rel));
        }
    }
    Ok(())
}

async fn build_items_from_paths(
    paths: &[String],
) -> Result<(Vec<OutgoingItem>, String, String), String> {
    let mut file_pairs: Vec<(PathBuf, String)> = Vec::new();
    let mut dir_count = 0usize;
    let mut top_file_count = 0usize;

    for raw in paths {
        let p = PathBuf::from(raw);
        let meta = fs::symlink_metadata(&p).map_err(|e| format!("stat {}: {e}", p.display()))?;
        let base_name = p
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .ok_or_else(|| format!("Invalid path: {raw}"))?;
        if meta.is_dir() {
            dir_count += 1;
            collect_paths_recursive(&p, &base_name, &mut file_pairs)?;
        } else if meta.is_file() {
            top_file_count += 1;
            file_pairs.push((p, base_name));
        } else {
            return Err("Unsupported file or symbolic link".into());
        }
    }

    if file_pairs.is_empty() {
        return Err("Selected folder is empty".into());
    }

    let mut items = Vec::with_capacity(file_pairs.len());
    let mut names = HashSet::new();
    for (disk_path, rel_name) in file_pairs {
        if rel_name.contains('\\') || !names.insert(rel_name.to_lowercase()) {
            return Err("Duplicate or unsupported file name".into());
        }
        let (meta, sha) = sha256_file(&disk_path).await?;
        let mime = mime_guess::from_path(&disk_path)
            .first_or_octet_stream()
            .essence_str()
            .to_string();
        let fid = Uuid::new_v4().to_string();
        items.push(OutgoingItem {
            meta: FileMeta {
                id: fid,
                file_name: rel_name,
                size: meta.len(),
                file_type: mime,
                sha256: sha,
                preview: None,
            },
            source: PayloadSource::File(disk_path, meta),
        });
    }

    let kind = if dir_count > 0 && top_file_count == 0 {
        "folder".to_string()
    } else if items.len() == 1 {
        "file".to_string()
    } else {
        "files".to_string()
    };

    let detail = if dir_count > 0 {
        format!("{} file(s) from {} folder(s)", items.len(), dir_count)
    } else if items.len() == 1 {
        items[0].meta.file_name.clone()
    } else {
        format!("{} files", items.len())
    };

    Ok((items, kind, detail))
}

// How long the person on the other device has to accept.
const ACCEPT_TIMEOUT: Duration = Duration::from_secs(if cfg!(feature = "test-pasteboard") {
    3
} else {
    120
});

// Frees the receiver, which otherwise stays busy. A pending request has no session ID yet.
async fn cancel_transfer(client: &Client, base_url: &str, session_id: Option<&str>) {
    let mut request = client
        .post(format!("{base_url}/cancel"))
        .timeout(Duration::from_secs(3));
    if let Some(id) = session_id {
        request = request.query(&[("sessionId", id)]);
    }
    let status = request.send().await.map(|r| r.status().as_u16());
    log_debug(&format!("cancel HTTP {}", status.unwrap_or(0)));
}

async fn execute_localsend_transfer(
    client: &Client,
    ip: Ipv4Addr,
    port: u16,
    self_alias: &str,
    fp: String,
    items: Vec<OutgoingItem>,
) -> Result<(), String> {
    let base_url = format!("https://{ip}:{port}/api/localsend/v2");
    let all_text_with_preview = !items.is_empty()
        && items
            .iter()
            .all(|it| it.meta.file_type == "text/plain" && it.meta.preview.is_some());

    let mut files_map = BTreeMap::new();
    let mut sources: HashMap<String, (PayloadSource, u64)> = HashMap::new();
    for item in items {
        let id = item.meta.id.clone();
        let size = item.meta.size;
        files_map.insert(id.clone(), item.meta);
        sources.insert(id, (item.source, size));
    }

    let req_body = PrepareUploadRequest {
        info: SenderInfo {
            alias: self_alias.to_string(),
            version: "2.1".into(),
            device_model: "macOS".into(),
            device_type: "desktop".into(),
            fingerprint: fp.to_string(),
            port,
            protocol: "https".into(),
            download: false,
        },
        files: files_map,
    };

    let resp = match client
        .post(format!("{base_url}/prepare-upload"))
        .json(&req_body)
        .timeout(ACCEPT_TIMEOUT)
        .send()
        .await
    {
        Ok(resp) => resp,
        Err(e) if e.is_connect() => {
            return Err("Could not connect or verify device. Refresh and retry.".into())
        }
        Err(e) => {
            cancel_transfer(client, &base_url, None).await;
            return Err(if e.is_timeout() {
                "No response. Accept the transfer on the device and retry.".into()
            } else {
                "Connection lost before the device answered".into()
            });
        }
    };
    let status = resp.status().as_u16();
    log_debug(&format!("prepare-upload HTTP {status}"));
    if status == 401 {
        return Err("Device requires a PIN".into());
    }
    if status == 403 {
        return Err("Declined on target device".into());
    }
    if status == 409 {
        return Err("Device is busy. Close any open LocalSend message on it and retry.".into());
    }
    if status == 429 {
        return Err("Too many requests".into());
    }
    if status == 204 {
        if all_text_with_preview {
            return Ok(());
        }
        return Err(
            "Target returned 204 without uploading file (check LocalSend on device)".into(),
        );
    }
    if status != 200 {
        return Err(format!("HTTP {status}"));
    }

    let prep: PrepareUploadResponse = serde_json::from_slice(&response_bytes(resp).await?)
        .map_err(|_| "Invalid prepare response")?;
    let session_id = prep
        .session_id
        .filter(|v| !v.trim().is_empty())
        .ok_or("Missing session ID")?;
    let result = upload_files(client, &base_url, &session_id, prep.files, sources).await;
    if result.is_err() {
        cancel_transfer(client, &base_url, Some(&session_id)).await;
    }
    result
}

async fn upload_files(
    client: &Client,
    base_url: &str,
    session_id: &str,
    accepted_files: HashMap<String, String>,
    mut sources: HashMap<String, (PayloadSource, u64)>,
) -> Result<(), String> {
    if accepted_files.is_empty()
        || accepted_files
            .iter()
            .any(|(id, token)| !sources.contains_key(id) || token.trim().is_empty())
    {
        return Err("Invalid file acceptance or upload token".into());
    }
    let total = sources.len();
    let accepted = accepted_files.len();
    for (file_id, token) in accepted_files {
        let (src, size) = sources.remove(&file_id).ok_or("Unexpected file ID")?;
        let body = match src {
            PayloadSource::Bytes(b) => Body::from(b),
            PayloadSource::File(p, expected) => {
                let f = tokio::fs::File::open(&p)
                    .await
                    .map_err(|e| format!("open {}: {e}", p.display()))?;
                use std::os::unix::fs::MetadataExt;
                let current = f.metadata().await.map_err(|e| e.to_string())?;
                if current.dev() != expected.dev()
                    || current.ino() != expected.ino()
                    || current.len() != size
                    || current.modified().ok() != expected.modified().ok()
                {
                    return Err("File changed during transfer".into());
                }
                Body::wrap_stream(ReaderStream::new(f.take(size)))
            }
        };

        let up_resp = client
            .post(format!("{base_url}/upload"))
            .query(&[
                ("sessionId", session_id),
                ("fileId", file_id.as_str()),
                ("token", token.as_str()),
            ])
            .header("Content-Type", "application/octet-stream")
            .header("Content-Length", size)
            .body(body)
            // Five minutes, plus time for large files on slow Wi-Fi (500 KB/s).
            .timeout(Duration::from_secs(300 + size / 500_000))
            .send()
            .await
            .map_err(|_| "Upload failed or timed out")?;
        let status = up_resp.status().as_u16();
        log_debug(&format!("upload HTTP {status}"));
        if status != 200 && status != 204 {
            return Err(format!("Upload HTTP {status}"));
        }
    }
    if accepted < total {
        return Err(format!(
            "Receiver accepted only {accepted} of {total} files"
        ));
    }
    Ok(())
}

fn memory_item(name: String, mime: String, data: Vec<u8>, preview: Option<String>) -> OutgoingItem {
    OutgoingItem {
        meta: FileMeta {
            id: Uuid::new_v4().to_string(),
            file_name: name,
            size: data.len() as u64,
            file_type: mime,
            sha256: format!("{:x}", Sha256::digest(&data)),
            preview,
        },
        source: PayloadSource::Bytes(data),
    }
}

async fn clipboard_items(revision: i64) -> Result<(Vec<OutgoingItem>, String, String), String> {
    let clip = inspect_clipboard()?;
    let changed = "Clipboard changed. Refresh with ⌘R and check before sending.";
    if clip.revision != revision {
        return Err(changed.into());
    }
    let items = match clip.kind.as_str() {
        "file" | "files" | "folder" => build_items_from_paths(&clip.paths).await?,
        "text" => {
            let text = read_clipboard_text().ok_or("Clipboard text unavailable")?;
            if Some(text.encode_utf16().count()) != clip.length {
                return Err("Invalid clipboard text".into());
            }
            let item = memory_item(
                "message.txt".into(),
                "text/plain".into(),
                text.as_bytes().to_vec(),
                Some(text),
            );
            (vec![item], clip.kind, "text".into())
        }
        "image" => {
            let bytes = unsafe {
                let mut len = 0;
                let ptr = pb_image(&mut len);
                if ptr.is_null() {
                    return Err("Clipboard image unavailable".into());
                }
                let data = std::slice::from_raw_parts(ptr.cast::<u8>(), len).to_vec();
                pb_free_str(ptr);
                data
            };
            let name = format!(
                "clipboard-{}.{}",
                Uuid::new_v4().simple(),
                clip.ext.ok_or("Missing image type")?
            );
            let item = memory_item(name, clip.mime.ok_or("Missing image type")?, bytes, None);
            (vec![item], clip.kind, clip.summary)
        }
        "missing" => return Err("Copied file unavailable".into()),
        _ => return Err("Clipboard is empty or unsupported".into()),
    };
    if unsafe { pb_revision() } != revision {
        return Err(changed.into());
    }
    Ok(items)
}

// Part of a name is enough, but never guess between several devices.
fn pick_device<'a>(devices: &'a [DeviceInfo], name: &str) -> Result<&'a DeviceInfo, String> {
    let name = name.trim().to_lowercase();
    let exact = devices
        .iter()
        .filter(|d| d.alias.to_lowercase() == name)
        .collect::<Vec<_>>();
    let matches = if exact.is_empty() {
        devices
            .iter()
            .filter(|d| d.alias.to_lowercase().contains(&name))
            .collect()
    } else {
        exact
    };
    let list = |found: &[&DeviceInfo]| {
        let names = found.iter().map(|d| d.alias.as_str());
        names.collect::<Vec<_>>().join(", ")
    };
    match matches.as_slice() {
        [device] => Ok(device),
        [] if devices.is_empty() => Err("No devices found. Open LocalSend on the device.".into()),
        [] => Err(format!(
            "Device not found. Available: {}",
            list(&devices.iter().collect::<Vec<_>>())
        )),
        several => Err(format!("Choose one device: {}", list(several))),
    }
}

async fn send_clipboard(
    ip: Ipv4Addr,
    port: u16,
    peer: &str,
    alias: &str,
    revision: i64,
    announce: Option<&str>,
) -> Result<(String, String), String> {
    let (items, kind, detail) = clipboard_items(revision).await?;
    let (client, fp) = tls::client(&config_dir()?, Some(peer.to_ascii_uppercase()))?;
    // A send can wait minutes for approval, so a repeated one must say why it cannot start.
    let lock = fs::File::create(config_dir()?.join(format!("send-{ip}.lock")))
        .map_err(|e| e.to_string())?;
    if let Err(fs::TryLockError::WouldBlock) = lock.try_lock() {
        return Err("Your previous send is still waiting. Accept it on the device.".into());
    }
    if let Some(device) = announce {
        println!("Sending {detail} to {device}. Accept it there if asked…");
    }
    log_debug(&format!("send {kind} count={}", items.len()));
    execute_localsend_transfer(&client, ip, port, alias, fp, items).await?;
    Ok((kind, detail))
}

async fn run(args: &[String]) -> Result<serde_json::Value, String> {
    use serde_json::json;
    let Some((sub, rest)) = args.split_first() else {
        return Err("Missing command".into());
    };
    let mut options = HashMap::new();
    for pair in rest.chunks(2) {
        if pair.len() != 2 || options.insert(pair[0].as_str(), pair[1].as_str()).is_some() {
            return Err("Invalid arguments".into());
        }
    }
    let port = options
        .remove("--port")
        .unwrap_or("53317")
        .parse::<u16>()
        .ok()
        .filter(|p| *p != 0)
        .ok_or("Invalid LocalSend port")?;
    match sub.as_str() {
        "version" if options.is_empty() => Ok(json!(env!("CARGO_PKG_VERSION"))),
        "clipboard" if options.is_empty() => Ok(json!(inspect_clipboard()?)),
        "discover" => {
            let known = options
                .remove("--known")
                .unwrap_or_default()
                .split(',')
                .map(String::from)
                .collect();
            if !options.is_empty() {
                return Err("Unknown option".into());
            }
            Ok(json!(cmd_discover(port, known).await?))
        }
        "send" => {
            let ip = options
                .remove("--ip")
                .and_then(|s| s.parse::<Ipv4Addr>().ok())
                .filter(|v| v.is_private() || v.is_loopback())
                .ok_or("Invalid device IP")?;
            let peer = options
                .remove("--fingerprint")
                .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                .ok_or("Missing device certificate. Refresh and retry.")?;
            let alias = options.remove("--alias").unwrap_or("Mac");
            let revision = options
                .remove("--revision")
                .and_then(|s| s.parse::<i64>().ok())
                .ok_or("Refresh clipboard first")?;
            if !options.is_empty() {
                return Err("Unknown option".into());
            }
            let (kind, detail) = send_clipboard(ip, port, peer, alias, revision, None).await?;
            Ok(json!({"ok":true, "kind":kind, "detail":detail}))
        }
        // One step for script commands: find the device by name, send, print a readable line.
        "quick" => {
            let name = options.remove("--to").unwrap_or_default();
            if !options.is_empty() {
                return Err("Unknown option".into());
            }
            let revision = inspect_clipboard()?.revision;
            let found = cmd_discover(port, Vec::new()).await?;
            let device = pick_device(&found.devices, name)?;
            let ip = device.ip.parse().map_err(|_| "Invalid device IP")?;
            let (_, detail) = send_clipboard(
                ip,
                port,
                &device.fingerprint,
                &found.self_alias,
                revision,
                Some(&device.alias),
            )
            .await?;
            Ok(json!(format!("Sent {detail} to {}", device.alias)))
        }
        _ => Err("Invalid command".into()),
    }
}

#[tokio::main]
async fn main() {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if args == ["bridge"] {
        if let Err(e) = bridge::serve().await {
            eprintln!("{e}");
            std::process::exit(1);
        }
        return;
    }
    match run(&args).await {
        Ok(serde_json::Value::String(line)) => println!("{line}"),
        Ok(out) => println!("{out}"),
        Err(e) if args.first().is_some_and(|s| s == "send") => {
            log_debug("send failed");
            println!("{}", serde_json::json!({"ok":false,"error":e}));
        }
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pick(names: &[&str], name: &str) -> Result<String, String> {
        let device = |alias: &&str| DeviceInfo {
            alias: alias.to_string(),
            version: "2.1".into(),
            device_model: String::new(),
            device_type: "mobile".into(),
            fingerprint: String::new(),
            ip: "192.168.0.2".into(),
            port: 53317,
            protocol: "https".into(),
        };
        let devices = names.iter().map(device).collect::<Vec<_>>();
        pick_device(&devices, name).map(|d| d.alias.clone())
    }

    #[test]
    fn picks_only_an_unambiguous_device() {
        assert_eq!(pick(&["Phone"], "").unwrap(), "Phone");
        assert_eq!(pick(&["Phone", "Laptop"], " lap ").unwrap(), "Laptop");
        assert_eq!(pick(&["Phone", "Phone 2"], "phone").unwrap(), "Phone");
        assert!(pick(&["Phone", "Laptop"], "")
            .unwrap_err()
            .contains("Phone, Laptop"));
        assert!(pick(&["Phone", "Phone"], "phone").is_err());
        assert!(pick(&["Phone"], "tablet")
            .unwrap_err()
            .contains("Available: Phone"));
        assert!(pick(&[], "").unwrap_err().starts_with("No devices"));
    }
}
