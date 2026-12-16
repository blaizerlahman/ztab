use serde::{Deserialize, Serialize};

/// Metadata about a single open Chrome tab returned by the extension.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TabInfo {
    pub id: i64,
    pub window_id: i64,
    pub title: String,
    pub url: String,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub audible: bool,
    #[serde(default)]
    pub incognito: bool,
    #[serde(default)]
    pub window_focused: bool,
    #[serde(default)]
    pub last_accessed: Option<f64>,
    #[serde(default)]
    pub group_title: Option<String>,
    /// Populated locally by the CLI to know which host endpoint owns this tab.
    #[serde(skip)]
    pub endpoint_name: String,
    /// Populated locally by the CLI from the host response.
    #[serde(skip)]
    pub browser: Option<String>,
}

/// Request sent from the `ztab` CLI to a running `ztab` native host over local IPC.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum IpcRequest {
    ListTabs,
    FocusTab {
        tab_id: i64,
        window_id: i64,
        #[serde(default)]
        url: Option<String>,
    },
    Ping,
}

/// Response sent from the `ztab` native host back to the `ztab` CLI over local IPC.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum IpcResponse {
    Tabs {
        tabs: Vec<TabInfo>,
        #[serde(default)]
        browser: Option<String>,
    },
    Focused {
        tab_id: i64,
        window_id: i64,
    },
    Pong {
        pid: u32,
        #[serde(default)]
        browser: Option<String>,
    },
    Error {
        message: String,
    },
}

/// Message sent from `ztab` native host to the Chrome extension over stdout.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum HostToExt {
    ListTabs { request_id: String },
    FocusTab {
        request_id: String,
        tab_id: i64,
        window_id: i64,
    },
    Ping { request_id: String },
}

/// Message received by `ztab` native host from the Chrome extension over stdin.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ExtToHost {
    Response {
        request_id: String,
        ok: bool,
        #[serde(default)]
        tabs: Option<Vec<TabInfo>>,
        #[serde(default)]
        browser: Option<String>,
        #[serde(default)]
        tab_id: Option<i64>,
        #[serde(default)]
        window_id: Option<i64>,
        #[serde(default)]
        error: Option<String>,
    },
    Event {
        event: String,
        #[serde(default)]
        url: Option<String>,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        browser: Option<String>,
    },
}
