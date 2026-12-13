//! Native messaging host. Chrome starts it for the extension (stdio, 4-byte
//! length-prefixed JSON). It listens on a unix socket; any number of thunder-cu
//! MCP processes connect and their requests are multiplexed to the extension.

use serde_json::{Value as J, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub const HOST_NAME: &str = "com.thunder.computer_use";

pub fn socket_dir() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
    PathBuf::from(home).join("Library/Application Support/thunder-cu")
}

struct State {
    clients: Mutex<HashMap<u64, UnixStream>>,
    /// extension request id -> (client, client's request id)
    pending: Mutex<HashMap<u64, (u64, J)>>,
    to_ext: Mutex<std::io::Stdout>,
    next: AtomicU64,
    browser: String,
}

fn send_ext(st: &State, v: &J) {
    let bytes = v.to_string().into_bytes();
    let mut o = st.to_ext.lock().unwrap();
    let _ = o.write_all(&(bytes.len() as u32).to_ne_bytes());
    let _ = o.write_all(&bytes);
    let _ = o.flush();
}

fn browser_name() -> String {
    let ppid = unsafe { libc::getppid() };
    let mut buf = vec![0u8; 4096];
    let n = unsafe { libc::proc_pidpath(ppid, buf.as_mut_ptr() as *mut _, buf.len() as u32) };
    if n <= 0 {
        return "browser".into();
    }
    let path = String::from_utf8_lossy(&buf[..n as usize]).to_string();
    path.split('/').find(|c| c.ends_with(".app")).map(|c| c.trim_end_matches(".app").to_string()).unwrap_or(path)
}

pub fn run() -> ! {
    let dir = socket_dir();
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    let sock = dir.join(format!("browser-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&sock);
    let listener = match UnixListener::bind(&sock) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("thunder-cu native host: cannot bind {}: {e}", sock.display());
            std::process::exit(1);
        }
    };
    let _ = std::fs::set_permissions(&sock, std::fs::Permissions::from_mode(0o600));
    let st = Arc::new(State {
        clients: Mutex::new(HashMap::new()),
        pending: Mutex::new(HashMap::new()),
        to_ext: Mutex::new(std::io::stdout()),
        next: AtomicU64::new(1),
        browser: browser_name(),
    });

    {
        let st = st.clone();
        std::thread::spawn(move || {
            for (n, conn) in listener.incoming().flatten().enumerate() {
                let cid = n as u64 + 1;
                let Ok(writer) = conn.try_clone() else {
                    continue;
                };
                st.clients.lock().unwrap().insert(cid, writer);
                let st = st.clone();
                std::thread::spawn(move || serve_client(&st, cid, conn));
            }
        });
    }

    // Extension -> clients.
    let mut stdin = std::io::stdin().lock();
    loop {
        let mut len = [0u8; 4];
        if stdin.read_exact(&mut len).is_err() {
            break;
        }
        let mut buf = vec![0u8; u32::from_ne_bytes(len) as usize];
        if stdin.read_exact(&mut buf).is_err() {
            break;
        }
        let Ok(msg) = serde_json::from_slice::<J>(&buf) else {
            continue;
        };
        let Some(id) = msg.get("id").and_then(J::as_u64) else {
            continue;
        };
        let Some((cid, req_id)) = st.pending.lock().unwrap().remove(&id) else {
            continue;
        };
        let mut reply = msg;
        reply["id"] = req_id;
        if let Some(c) = st.clients.lock().unwrap().get_mut(&cid) {
            let _ = writeln!(c, "{reply}");
        }
    }
    let _ = std::fs::remove_file(&sock);
    std::process::exit(0)
}

fn serve_client(st: &State, cid: u64, conn: UnixStream) {
    for line in BufReader::new(conn).lines() {
        let Ok(line) = line else { break };
        let Ok(msg) = serde_json::from_str::<J>(&line) else {
            continue;
        };
        let req_id = msg.get("id").cloned().unwrap_or(J::Null);
        let method = msg.get("method").and_then(J::as_str).unwrap_or("");
        if method == "info" {
            if let Some(c) = st.clients.lock().unwrap().get_mut(&cid) {
                let _ = writeln!(
                    c,
                    "{}",
                    json!({"id": req_id, "result": {"browser": st.browser, "pid": std::process::id(), "browserPid": unsafe { libc::getppid() }}})
                );
            }
            continue;
        }
        let gid = st.next.fetch_add(1, Ordering::Relaxed);
        let out = json!({"id": gid, "method": method, "params": msg.get("params").cloned().unwrap_or(J::Null)});
        // Chrome drops the whole port for a message over 1 MB; refuse just this one.
        if out.to_string().len() > 1_000_000 {
            if let Some(c) = st.clients.lock().unwrap().get_mut(&cid) {
                let _ = writeln!(c, "{}", json!({"id": req_id, "error": "Request too large for the browser bridge (1 MB limit)."}));
            }
            continue;
        }
        st.pending.lock().unwrap().insert(gid, (cid, req_id));
        send_ext(st, &out);
    }
    let mut clients = st.clients.lock().unwrap();
    clients.remove(&cid);
    st.pending.lock().unwrap().retain(|_, (c, _)| *c != cid);
    if clients.is_empty() {
        // Nobody is driving the browser: drop the debugger (and its infobar).
        send_ext(st, &json!({"id": 0, "method": "detachAll", "params": {}}));
    }
}

/// Register the native messaging host with every Chromium-family browser.
pub fn install(extension_ids: &[String]) -> Result<Vec<PathBuf>, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?.canonicalize().map_err(|e| e.to_string())?;
    let home = PathBuf::from(std::env::var("HOME").map_err(|_| "HOME not set")?);
    let origins: Vec<String> = extension_ids.iter().map(|id| format!("chrome-extension://{id}/")).collect();
    let manifest = json!({
        "name": HOST_NAME,
        "description": "thunder-computer-use browser bridge",
        "path": exe,
        "type": "stdio",
        "allowed_origins": origins,
    });
    let browsers = [
        "Google/Chrome",
        "Google/Chrome Beta",
        "Google/Chrome Canary",
        "Chromium",
        "BraveSoftware/Brave-Browser",
        "Microsoft Edge",
        "Arc/User Data",
        "Vivaldi",
    ];
    let mut written = vec![];
    for b in browsers {
        let base = home.join("Library/Application Support").join(b);
        if !base.exists() {
            continue;
        }
        let dir = base.join("NativeMessagingHosts");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let path = dir.join(format!("{HOST_NAME}.json"));
        std::fs::write(&path, serde_json::to_string_pretty(&manifest).unwrap()).map_err(|e| e.to_string())?;
        written.push(path);
    }
    Ok(written)
}
