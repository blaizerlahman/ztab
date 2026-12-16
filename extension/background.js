const HOST_NAME = "com.ztab.host";

let port = null;
let lastError = null;
let connectedAt = null;
let reconnectDelayMs = 1000;
let reconnectTimer = null;

function detectBrowser() {
  const ua = navigator.userAgent || "";
  if (ua.includes("Edg/")) return "Microsoft Edge";
  if (ua.includes("Brave")) return "Brave";
  if (ua.includes("OPR/")) return "Opera";
  if (ua.includes("Chromium")) return "Chromium";
  return "Google Chrome";
}

function scheduleReconnect() {
  if (reconnectTimer !== null) return;
  const delay = reconnectDelayMs;
  reconnectDelayMs = Math.min(reconnectDelayMs * 2, 30000);
  reconnectTimer = setTimeout(() => {
    reconnectTimer = null;
    ensureConnected();
  }, delay);
}

function ensureConnected() {
  if (port) return port;
  try {
    const nextPort = chrome.runtime.connectNative(HOST_NAME);
    port = nextPort;
    lastError = null;
    connectedAt = Date.now();
    reconnectDelayMs = 1000;

    nextPort.onMessage.addListener((msg) => {
      handleHostMessage(msg, nextPort);
    });

    nextPort.onDisconnect.addListener(() => {
      const err = chrome.runtime.lastError;
      lastError = err ? err.message : "Disconnected from native host";
      if (port === nextPort) {
        port = null;
        connectedAt = null;
      }
      scheduleReconnect();
    });

    nextPort.postMessage({
      type: "event",
      event: "hello",
      browser: detectBrowser(),
    });

    return nextPort;
  } catch (err) {
    lastError = err?.message || String(err);
    port = null;
    connectedAt = null;
    scheduleReconnect();
    return null;
  }
}

async function handleHostMessage(msg, activePort) {
  if (!msg || !msg.cmd || !msg.request_id) return;
  const requestId = msg.request_id;
  const browser = detectBrowser();

  try {
    if (msg.cmd === "ping") {
      activePort.postMessage({
        type: "response",
        request_id: requestId,
        ok: true,
        browser,
      });
      return;
    }

    if (msg.cmd === "list_tabs") {
      const tabs = await collectAllTabs();
      activePort.postMessage({
        type: "response",
        request_id: requestId,
        ok: true,
        tabs,
        browser,
      });
      return;
    }

    if (msg.cmd === "focus_tab") {
      await focusTab(msg.tab_id, msg.window_id);
      activePort.postMessage({
        type: "response",
        request_id: requestId,
        ok: true,
        tab_id: msg.tab_id,
        window_id: msg.window_id,
        browser,
      });
      return;
    }

    activePort.postMessage({
      type: "response",
      request_id: requestId,
      ok: false,
      error: `Unknown command: ${msg.cmd}`,
    });
  } catch (err) {
    activePort.postMessage({
      type: "response",
      request_id: requestId,
      ok: false,
      error: err?.message || String(err),
    });
  }
}

async function collectAllTabs() {
  const groupTitles = new Map();
  if (chrome.tabGroups && typeof chrome.tabGroups.query === "function") {
    try {
      const groups = await chrome.tabGroups.query({});
      for (const group of groups) {
        if (group.title) {
          groupTitles.set(group.id, group.title);
        }
      }
    } catch {
      // Ignore if tabGroups is unavailable in a Chromium derivative.
    }
  }

  const windows = await chrome.windows.getAll({ populate: true });
  const result = [];

  for (const win of windows) {
    const windowFocused = Boolean(win.focused);
    for (const tab of win.tabs || []) {
      result.push({
        id: tab.id,
        window_id: tab.windowId ?? win.id,
        title: tab.title || "",
        url: tab.url || tab.pendingUrl || "",
        active: Boolean(tab.active),
        pinned: Boolean(tab.pinned),
        audible: Boolean(tab.audible),
        incognito: Boolean(tab.incognito),
        window_focused: windowFocused,
        last_accessed: typeof tab.lastAccessed === "number" ? tab.lastAccessed : null,
        group_title:
          typeof tab.groupId === "number" && tab.groupId >= 0
            ? groupTitles.get(tab.groupId) || null
            : null,
      });
    }
  }

  return result;
}

async function focusTab(tabId, windowId) {
  const win = await chrome.windows.get(windowId);
  const updateInfo = { focused: true };
  if (win.state === "minimized") {
    updateInfo.state = "normal";
  }
  await chrome.windows.update(windowId, updateInfo);
  await chrome.tabs.update(tabId, { active: true });
}

function sendVisitEvent(tab) {
  if (!tab || !tab.url) return;
  const activePort = ensureConnected();
  if (!activePort) return;
  try {
    activePort.postMessage({
      type: "event",
      event: "tab_visit",
      url: tab.url,
      title: tab.title || "",
      browser: detectBrowser(),
    });
  } catch {
    // Ignore transient disconnect errors.
  }
}

chrome.tabs.onActivated.addListener(async ({ tabId }) => {
  try {
    const tab = await chrome.tabs.get(tabId);
    sendVisitEvent(tab);
  } catch {
    // Tab may have closed before retrieval.
  }
});

chrome.tabs.onUpdated.addListener((_tabId, changeInfo, tab) => {
  if (changeInfo.status === "complete" && tab.active) {
    sendVisitEvent(tab);
  }
});

chrome.runtime.onInstalled.addListener(() => {
  chrome.alarms.create("ztab-keepalive", { periodInMinutes: 1 });
  ensureConnected();
});

chrome.runtime.onStartup.addListener(() => {
  chrome.alarms.create("ztab-keepalive", { periodInMinutes: 1 });
  ensureConnected();
});

chrome.alarms.onAlarm.addListener((alarm) => {
  if (alarm.name === "ztab-keepalive") {
    ensureConnected();
  }
});

chrome.runtime.onMessage.addListener((msg, _sender, sendResponse) => {
  if (msg?.type === "get_status") {
    sendResponse({
      connected: Boolean(port),
      connectedAt,
      lastError,
      extensionId: chrome.runtime.id,
      browser: detectBrowser(),
    });
    return false;
  }
  if (msg?.type === "reconnect") {
    if (port) {
      try {
        port.disconnect();
      } catch {
        // Ignore.
      }
      port = null;
    }
    reconnectDelayMs = 1000;
    ensureConnected();
    setTimeout(() => {
      sendResponse({
        connected: Boolean(port),
        connectedAt,
        lastError,
        extensionId: chrome.runtime.id,
        browser: detectBrowser(),
      });
    }, 200);
    return true;
  }
  return false;
});

ensureConnected();
