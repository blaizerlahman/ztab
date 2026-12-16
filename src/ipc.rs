use crate::protocol::{IpcRequest, IpcResponse};
#[cfg(unix)]
use interprocess::local_socket::GenericFilePath;
#[cfg(windows)]
use interprocess::local_socket::GenericNamespaced;
use interprocess::local_socket::{prelude::*, Listener, ListenerOptions, Name, Stream};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EndpointInfo {
    pub pid: u32,
    pub endpoint: String,
    #[serde(skip)]
    pub descriptor_path: PathBuf,
}

/// Returns the user-scoped directory where active `ztab` host endpoints live.
pub fn runtime_dir() -> io::Result<PathBuf> {
    let base = dirs::runtime_dir()
        .or_else(dirs::cache_dir)
        .unwrap_or_else(std::env::temp_dir);
    let dir = base.join("ztab");
    fs::create_dir_all(&dir)?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    }

    Ok(dir)
}

/// Converts an endpoint string into an `interprocess` local socket `Name`.
pub fn to_socket_name(endpoint: &str) -> io::Result<Name<'_>> {
    #[cfg(unix)]
    {
        endpoint.to_fs_name::<GenericFilePath>()
    }
    #[cfg(windows)]
    {
        endpoint.to_ns_name::<GenericNamespaced>()
    }
}

/// Active listener and metadata for a running host process.
pub struct HostEndpoint {
    pub listener: Listener,
    pub info: EndpointInfo,
}

/// Binds a new IPC listener for the current host process and registers its descriptor.
pub fn bind_host_endpoint() -> io::Result<HostEndpoint> {
    let dir = runtime_dir()?;
    let pid = std::process::id();

    #[cfg(unix)]
    let endpoint = dir.join(format!("{pid}.sock")).to_string_lossy().into_owned();
    #[cfg(windows)]
    let endpoint = format!("ztab-{pid}");

    let name = to_socket_name(&endpoint)?;
    let listener = ListenerOptions::new()
        .name(name)
        .try_overwrite(true)
        .create_sync()?;

    let descriptor_path = dir.join(format!("{pid}.json"));
    let info = EndpointInfo {
        pid,
        endpoint,
        descriptor_path: descriptor_path.clone(),
    };
    let bytes = serde_json::to_vec(&info)?;
    fs::write(&descriptor_path, bytes)?;

    Ok(HostEndpoint { listener, info })
}

/// Lists all currently registered host endpoints from the runtime directory.
pub fn discover_endpoints() -> io::Result<Vec<EndpointInfo>> {
    let dir = runtime_dir()?;
    let mut endpoints = Vec::new();

    for entry in fs::read_dir(dir)? {
        let Ok(entry) = entry else { continue };
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        let Ok(bytes) = fs::read(&path) else { continue };
        if let Ok(mut info) = serde_json::from_slice::<EndpointInfo>(&bytes) {
            info.descriptor_path = path;
            endpoints.push(info);
        }
    }

    Ok(endpoints)
}

/// Removes a stale endpoint descriptor (and Unix socket file if applicable).
pub fn cleanup_stale_endpoint(info: &EndpointInfo) {
    let _ = fs::remove_file(&info.descriptor_path);
    #[cfg(unix)]
    {
        let _ = fs::remove_file(Path::new(&info.endpoint));
    }
}

/// Sends a single `IpcRequest` to a host endpoint and reads back its `IpcResponse`.
pub fn send_request(endpoint: &str, request: &IpcRequest) -> io::Result<IpcResponse> {
    let name = to_socket_name(endpoint)?;
    let mut stream = Stream::connect(name)?;

    let mut payload = serde_json::to_string(request)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    payload.push('\n');
    stream.write_all(payload.as_bytes())?;
    stream.flush()?;

    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let n = reader.read_line(&mut line)?;
    if n == 0 {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "Host closed IPC connection before responding",
        ));
    }

    serde_json::from_str::<IpcResponse>(&line)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    #[test]
    fn local_ipc_request_response_round_trip() {
        let temp_dir = std::env::temp_dir().join(format!("ztab-test-{}", std::process::id()));
        fs::create_dir_all(&temp_dir).unwrap();

        #[cfg(unix)]
        let endpoint = temp_dir.join("test.sock").to_string_lossy().into_owned();
        #[cfg(windows)]
        let endpoint = format!("ztab-test-{}", std::process::id());

        let name = to_socket_name(&endpoint).unwrap();
        let listener = ListenerOptions::new()
            .name(name)
            .try_overwrite(true)
            .create_sync()
            .unwrap();

        let handle = thread::spawn(move || {
            let stream = listener.incoming().next().unwrap().unwrap();
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let req: IpcRequest = serde_json::from_str(&line).unwrap();
            assert!(matches!(req, IpcRequest::Ping));
            let resp = IpcResponse::Pong {
                pid: 42,
                browser: Some("Google Chrome".into()),
            };
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            reader.get_mut().write_all(out.as_bytes()).unwrap();
        });

        let resp = send_request(&endpoint, &IpcRequest::Ping).unwrap();
        match resp {
            IpcResponse::Pong { pid, browser } => {
                assert_eq!(pid, 42);
                assert_eq!(browser.as_deref(), Some("Google Chrome"));
            }
            other => panic!("unexpected response: {other:?}"),
        }

        handle.join().unwrap();
        let _ = fs::remove_dir_all(&temp_dir);
    }
}
