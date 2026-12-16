use crate::frecency::{now_unix_secs, FrecencyStore};
use crate::ipc;
use crate::protocol::{ExtToHost, HostToExt, IpcRequest, IpcResponse};
use interprocess::local_socket::{traits::ListenerExt as _, Stream};
use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::Duration;

const MAX_NATIVE_MSG_BYTES: usize = 16 * 1024 * 1024;
const EXT_TIMEOUT: Duration = Duration::from_secs(3);

struct HostState {
    pending: Mutex<HashMap<String, mpsc::Sender<ExtToHost>>>,
    browser: Mutex<Option<String>>,
    frecency_lock: Mutex<()>,
    next_id: AtomicU64,
    stdout_tx: mpsc::Sender<HostToExt>,
}

/// Reads a single Chrome Native Messaging frame (4-byte native-endian length + JSON).
pub fn read_native_message<R: Read>(reader: &mut R) -> io::Result<Option<Vec<u8>>> {
    let mut len_buf = [0u8; 4];
    match reader.read_exact(&mut len_buf) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }

    let len = u32::from_ne_bytes(len_buf) as usize;
    if len == 0 || len > MAX_NATIVE_MSG_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Invalid native message length: {len}"),
        ));
    }

    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload)?;
    Ok(Some(payload))
}

/// Writes a single Chrome Native Messaging frame (4-byte native-endian length + JSON).
pub fn write_native_message<W: Write>(writer: &mut W, payload: &[u8]) -> io::Result<()> {
    let len: u32 = payload
        .len()
        .try_into()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "Message exceeds 4GB"))?;
    writer.write_all(&len.to_ne_bytes())?;
    writer.write_all(payload)?;
    writer.flush()
}

/// Runs the Chrome Native Messaging host loop until stdin closes.
pub fn run_native_host() -> io::Result<()> {
    let endpoint = ipc::bind_host_endpoint()?;
    let (stdout_tx, stdout_rx) = mpsc::channel::<HostToExt>();

    let state = Arc::new(HostState {
        pending: Mutex::new(HashMap::new()),
        browser: Mutex::new(None),
        frecency_lock: Mutex::new(()),
        next_id: AtomicU64::new(1),
        stdout_tx,
    });

    // Dedicated stdout writer thread (never log to stdout in native host mode).
    thread::spawn(move || {
        let stdout = io::stdout();
        let mut out = stdout.lock();
        while let Ok(msg) = stdout_rx.recv() {
            let Ok(bytes) = serde_json::to_vec(&msg) else {
                continue;
            };
            if write_native_message(&mut out, &bytes).is_err() {
                break;
            }
        }
    });

    // Accept local IPC clients from `ztab` CLI invocations.
    let accept_state = Arc::clone(&state);
    let listener = endpoint.listener;
    let endpoint_info = endpoint.info.clone();
    let _cleanup_guard = EndpointCleanupGuard {
        info: endpoint_info,
    };

    thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(stream) = conn else {
                continue;
            };
            let client_state = Arc::clone(&accept_state);
            thread::spawn(move || {
                if let Err(err) = handle_ipc_client(stream, &client_state) {
                    eprintln!("ztab host client error: {err}");
                }
            });
        }
    });

    // Read Native Messaging frames from Chrome on stdin until Chrome closes the port.
    let stdin = io::stdin();
    let mut reader = stdin.lock();
    while let Some(payload) = read_native_message(&mut reader)? {
        let msg: ExtToHost = match serde_json::from_slice(&payload) {
            Ok(m) => m,
            Err(err) => {
                eprintln!("ztab host failed to parse extension message: {err}");
                continue;
            }
        };

        match msg {
            ExtToHost::Response { ref request_id, .. } => {
                let sender = state.pending.lock().ok().and_then(|mut map| map.remove(request_id));
                if let Some(tx) = sender {
                    let _ = tx.send(msg);
                }
            }
            ExtToHost::Event {
                event,
                url,
                browser,
                ..
            } => {
                if let Some(b) = browser {
                    if let Ok(mut guard) = state.browser.lock() {
                        *guard = Some(b);
                    }
                }
                if event == "tab_visit" {
                    if let Some(u) = url {
                        record_frecency(&state, &u, 1.0);
                    }
                }
            }
        }
    }

    Ok(())
}

struct EndpointCleanupGuard {
    info: ipc::EndpointInfo,
}

impl Drop for EndpointCleanupGuard {
    fn drop(&mut self) {
        ipc::cleanup_stale_endpoint(&self.info);
    }
}

fn handle_ipc_client(stream: Stream, state: &HostState) -> io::Result<()> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let n = reader.read_line(&mut line)?;
    if n == 0 {
        return Ok(());
    }

    let response = match serde_json::from_str::<IpcRequest>(&line) {
        Ok(req) => dispatch_request(req, state),
        Err(err) => IpcResponse::Error {
            message: format!("Invalid IPC request: {err}"),
        },
    };

    let mut out = serde_json::to_string(&response)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    out.push('\n');
    reader.get_mut().write_all(out.as_bytes())?;
    reader.get_mut().flush()?;
    Ok(())
}

fn dispatch_request(req: IpcRequest, state: &HostState) -> IpcResponse {
    let req_id = format!("req-{}", state.next_id.fetch_add(1, Ordering::Relaxed));
    let (tx, rx) = mpsc::channel();

    if let Ok(mut pending) = state.pending.lock() {
        pending.insert(req_id.clone(), tx);
    } else {
        return IpcResponse::Error {
            message: "Host state lock poisoned".into(),
        };
    }

    let jump_url = match &req {
        IpcRequest::FocusTab { url, .. } => url.clone(),
        _ => None,
    };

    let ext_msg = match req {
        IpcRequest::ListTabs => HostToExt::ListTabs {
            request_id: req_id.clone(),
        },
        IpcRequest::FocusTab {
            tab_id, window_id, ..
        } => HostToExt::FocusTab {
            request_id: req_id.clone(),
            tab_id,
            window_id,
        },
        IpcRequest::Ping => HostToExt::Ping {
            request_id: req_id.clone(),
        },
    };

    if state.stdout_tx.send(ext_msg).is_err() {
        if let Ok(mut pending) = state.pending.lock() {
            pending.remove(&req_id);
        }
        return IpcResponse::Error {
            message: "Chrome native messaging pipe is closed".into(),
        };
    }

    let ext_resp = match rx.recv_timeout(EXT_TIMEOUT) {
        Ok(resp) => resp,
        Err(_) => {
            if let Ok(mut pending) = state.pending.lock() {
                pending.remove(&req_id);
            }
            return IpcResponse::Error {
                message: "Timed out waiting for Chrome extension response".into(),
            };
        }
    };

    match ext_resp {
        ExtToHost::Response {
            ok,
            tabs,
            browser,
            tab_id,
            window_id,
            error,
            ..
        } => {
            if !ok {
                return IpcResponse::Error {
                    message: error.unwrap_or_else(|| "Extension reported failure".into()),
                };
            }

            if let Some(ref b) = browser {
                if let Ok(mut guard) = state.browser.lock() {
                    *guard = Some(b.clone());
                }
            }

            if let Some(tabs) = tabs {
                let b = browser.or_else(|| state.browser.lock().ok().and_then(|g| g.clone()));
                return IpcResponse::Tabs { tabs, browser: b };
            }

            if let (Some(tid), Some(wid)) = (tab_id, window_id) {
                if let Some(url) = jump_url {
                    record_frecency(state, &url, 2.0);
                }
                return IpcResponse::Focused {
                    tab_id: tid,
                    window_id: wid,
                };
            }

            let b = browser.or_else(|| state.browser.lock().ok().and_then(|g| g.clone()));
            IpcResponse::Pong {
                pid: std::process::id(),
                browser: b,
            }
        }
        ExtToHost::Event { .. } => IpcResponse::Error {
            message: "Unexpected event received instead of response".into(),
        },
    }
}

fn record_frecency(state: &HostState, url: &str, delta: f64) {
    if let Ok(_guard) = state.frecency_lock.lock() {
        if let Some(path) = FrecencyStore::default_path() {
            let _ = FrecencyStore::record_visit_and_save(&path, url, delta, now_unix_secs());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn native_message_round_trip_and_eof() {
        let mut buf = Vec::new();
        let msg = HostToExt::ListTabs {
            request_id: "req-1".into(),
        };
        let encoded = serde_json::to_vec(&msg).unwrap();
        write_native_message(&mut buf, &encoded).unwrap();

        let mut cursor = Cursor::new(buf);
        let decoded_bytes = read_native_message(&mut cursor).unwrap().unwrap();
        assert_eq!(decoded_bytes, encoded);
        assert!(read_native_message(&mut cursor).unwrap().is_none());
    }
}
