//! Lets the sandboxed Switchblade plugin use this helper. launchd owns the loopback port and
//! starts one process per connection, with the socket as stdin, so nothing runs while idle.
use crate::{cmd_discover, config_dir, inspect_clipboard, log_debug, send_clipboard};
use reqwest::Url;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::os::fd::FromRawFd;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};
use uuid::Uuid;

pub const ORIGIN: &str = "127.0.0.1:53427";
const MAX_HEAD: usize = 8 * 1024;
// Shorter than the plugin's own request limit.
const STATUS_WAIT: Duration = Duration::from_secs(20);

struct Request {
    method: String,
    path: String,
    query: HashMap<String, String>,
}

type Reply = (u16, Value);

fn failure(status: u16, message: &str) -> Reply {
    (status, json!({ "error": message }))
}

/// A web page can reach a loopback port, but it cannot forge Host or send a custom header
/// without a CORS preflight, which is never approved here.
fn parse(head: &str) -> Result<Request, Reply> {
    let bad = || failure(400, "Invalid request");
    let mut lines = head.split("\r\n");
    let mut start = lines.next().unwrap_or_default().split(' ');
    let (Some(method), Some(target), Some("HTTP/1.1"), None) =
        (start.next(), start.next(), start.next(), start.next())
    else {
        return Err(bad());
    };
    let (mut hosts, mut marked) = (Vec::new(), false);
    for line in lines.filter(|l| !l.is_empty()) {
        let (name, value) = line.split_once(':').ok_or_else(bad)?;
        match name.to_ascii_lowercase().as_str() {
            "host" => hosts.push(value.trim()),
            "origin" => return Err(failure(403, "Forbidden")),
            "x-localsend-clipboard" => marked = value.trim() == "1",
            _ => {}
        }
    }
    if hosts != [ORIGIN] || !marked {
        return Err(failure(403, "Forbidden"));
    }
    if !target.starts_with('/') {
        return Err(bad());
    }
    let url = Url::parse(&format!("http://{ORIGIN}{target}")).map_err(|_| bad())?;
    let mut query = HashMap::new();
    for (key, value) in url.query_pairs() {
        if query.insert(key.into_owned(), value.into_owned()).is_some() {
            return Err(bad());
        }
    }
    Ok(Request {
        method: method.into(),
        path: url.path().into(),
        query,
    })
}

fn read_head(stream: &mut TcpStream) -> Result<String, Reply> {
    let mut head = Vec::new();
    let mut chunk = [0; 1024];
    loop {
        if let Some(end) = head.windows(4).position(|w| w == b"\r\n\r\n") {
            head.truncate(end);
            return String::from_utf8(head).map_err(|_| failure(400, "Invalid request"));
        }
        if head.len() > MAX_HEAD {
            return Err(failure(431, "Request too large"));
        }
        match stream.read(&mut chunk) {
            Ok(n) if n > 0 => head.extend_from_slice(&chunk[..n]),
            _ => return Err(failure(400, "Incomplete request")),
        }
    }
}

fn answer(stream: &mut TcpStream, (status, body): Reply) {
    let body = body.to_string();
    let _ = write!(
        stream,
        "HTTP/1.1 {status} Bridge\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.shutdown(std::net::Shutdown::Both);
}

fn port(query: &HashMap<String, String>) -> Result<u16, String> {
    let port = query.get("port").map_or("53317", String::as_str);
    let port = port.parse::<u16>().ok().filter(|p| *p != 0);
    port.ok_or("Invalid LocalSend port".into())
}

fn jobs_dir() -> Result<PathBuf, String> {
    let dir = config_dir()?.join("jobs");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

fn drop_old_jobs() {
    let old = |file: &fs::DirEntry| {
        let modified = file.metadata().and_then(|m| m.modified()).ok()?;
        SystemTime::now().duration_since(modified).ok()
    };
    let Ok(files) = jobs_dir().and_then(|d| fs::read_dir(d).map_err(|e| e.to_string())) else {
        return;
    };
    for file in files.flatten() {
        // No transfer is still being watched after a day.
        if old(&file).is_some_and(|age| age > Duration::from_secs(86_400)) {
            let _ = fs::remove_file(file.path());
        }
    }
}

/// The sender holds the lock until it has written the result, so an unlocked empty file
/// means that it stopped halfway.
async fn job_status(id: &str) -> Result<Value, String> {
    let id = Uuid::parse_str(id).map_err(|_| "Invalid transfer")?;
    let path = jobs_dir()?.join(id.to_string());
    let mut file = fs::File::open(path).map_err(|_| "Unknown transfer")?;
    let start = Instant::now();
    loop {
        match file.try_lock_shared() {
            Ok(()) => break,
            Err(fs::TryLockError::WouldBlock) if start.elapsed() < STATUS_WAIT => {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Err(fs::TryLockError::WouldBlock) => return Ok(json!({ "done": false })),
            Err(e) => return Err(e.to_string()),
        }
    }
    let mut text = String::new();
    file.read_to_string(&mut text).map_err(|e| e.to_string())?;
    Ok(serde_json::from_str(&text)
        .unwrap_or_else(|_| json!({ "done": true, "ok": false, "error": "Transfer stopped" })))
}

/// Answers with a transfer ID at once: a person may take longer to accept than a request lasts.
async fn start_send(stream: &mut TcpStream, query: &HashMap<String, String>) -> Result<(), String> {
    let get = |key: &str| query.get(key).map(String::as_str);
    let port = port(query)?;
    let ip = get("ip")
        .and_then(|s| s.parse::<Ipv4Addr>().ok())
        .filter(|v| v.is_private() || v.is_loopback())
        .ok_or("Invalid device IP")?;
    let peer = get("fingerprint")
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or("Missing device certificate. Refresh and retry.")?;
    let revision = get("revision")
        .and_then(|s| s.parse::<i64>().ok())
        .ok_or("Refresh clipboard first")?;
    let alias = get("alias").filter(|s| !s.is_empty()).unwrap_or("Mac");

    drop_old_jobs();
    let id = Uuid::new_v4().to_string();
    let mut job = fs::File::create_new(jobs_dir()?.join(&id)).map_err(|e| e.to_string())?;
    job.lock().map_err(|e| e.to_string())?;
    answer(stream, (202, json!({ "job": id })));
    let result = match send_clipboard(ip, port, peer, alias, revision, None).await {
        Ok((_, detail)) => json!({ "done": true, "ok": true, "detail": detail }),
        Err(error) => {
            log_debug("send failed");
            json!({ "done": true, "ok": false, "error": error })
        }
    };
    job.write_all(result.to_string().as_bytes())
        .map_err(|e| e.to_string())
}

async fn handle(stream: &mut TcpStream) -> Result<Option<Value>, Reply> {
    let request = parse(&read_head(stream)?)?;
    let query = &request.query;
    let value = match (request.method.as_str(), request.path.as_str()) {
        // Paths and sizes stay here: the plugin only needs to describe the clipboard.
        ("GET", "/clipboard") => inspect_clipboard()
            .map(|c| json!({ "kind": c.kind, "summary": c.summary, "revision": c.revision })),
        ("GET", "/devices") => {
            let known = query.get("known").map_or("", String::as_str);
            match port(query) {
                Ok(port) => cmd_discover(port, known.split(',').map(String::from).collect())
                    .await
                    .map(|found| json!(found)),
                Err(e) => Err(e),
            }
        }
        ("GET", "/status") => job_status(query.get("job").map_or("", String::as_str)).await,
        ("POST", "/send") => match start_send(stream, query).await {
            Ok(()) => return Ok(None),
            Err(e) => Err(e),
        },
        _ => return Err(failure(404, "Not found")),
    };
    value.map(Some).map_err(|e| failure(422, &e))
}

/// Serves the one connection that launchd passed on stdin.
pub async fn serve() -> Result<(), String> {
    // SAFETY: descriptor 0 is open for the whole process and nothing else reads stdin.
    let mut stream = unsafe { TcpStream::from_raw_fd(0) };
    let loopback = stream.peer_addr().map(|a| a.ip().is_loopback());
    if !matches!(loopback, Ok(true)) {
        return Err("The bridge is started by launchd. Run ./switchblade/setup.sh.".into());
    }
    let limit = Some(Duration::from_secs(5));
    stream.set_read_timeout(limit).map_err(|e| e.to_string())?;
    stream.set_write_timeout(limit).map_err(|e| e.to_string())?;
    match handle(&mut stream).await {
        Ok(Some(value)) => answer(&mut stream, (200, value)),
        Ok(None) => {}
        Err(reply) => answer(&mut stream, reply),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn head(target: &str, extra: &str) -> String {
        format!("GET {target} HTTP/1.1\r\nHost: {ORIGIN}\r\n{extra}")
    }

    #[test]
    fn only_the_plugin_is_answered() {
        let mark = "X-LocalSend-Clipboard: 1";
        let ok = parse(&head("/devices?known=1.2.3.4%2C5.6.7.8", mark)).unwrap();
        assert_eq!(ok.path, "/devices");
        assert_eq!(ok.query["known"], "1.2.3.4,5.6.7.8");
        let status = |text: &str| parse(text).err().map(|(status, _)| status);
        assert_eq!(status(&head("/devices", "")), Some(403));
        let page = format!("{mark}\r\nOrigin: https://example.com");
        assert_eq!(status(&head("/devices", &page)), Some(403));
        let rebound = head("/devices", mark).replace(ORIGIN, "example.com:53427");
        assert_eq!(status(&rebound), Some(403));
        let twice = format!("{mark}\r\nHost: {ORIGIN}");
        assert_eq!(status(&head("/devices", &twice)), Some(403));
        assert_eq!(status(&head("/devices?a=1&a=2", mark)), Some(400));
        assert_eq!(status("nonsense"), Some(400));
    }
}
