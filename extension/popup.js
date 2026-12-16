function renderStatus(info) {
  const badge = document.getElementById("status");
  const errEl = document.getElementById("error");
  const cmdEl = document.getElementById("installCmd");

  cmdEl.textContent = `ztab install ${info.extensionId}`;

  if (info.connected) {
    badge.textContent = "Connected";
    badge.className = "badge ok";
    errEl.style.display = "none";
  } else {
    badge.textContent = "Disconnected";
    badge.className = "badge err";
    errEl.style.display = "block";
    errEl.textContent = info.lastError || "Native host is not connected yet.";
  }
}

chrome.runtime.sendMessage({ type: "get_status" }, (resp) => {
  if (resp) renderStatus(resp);
});

document.getElementById("copyBtn").addEventListener("click", async () => {
  const cmd = document.getElementById("installCmd").textContent;
  await navigator.clipboard.writeText(cmd);
  const btn = document.getElementById("copyBtn");
  btn.textContent = "Copied!";
  setTimeout(() => {
    btn.textContent = "Copy Install Command";
  }, 1500);
});

document.getElementById("reconnectBtn").addEventListener("click", () => {
  chrome.runtime.sendMessage({ type: "reconnect" }, (resp) => {
    if (resp) renderStatus(resp);
  });
});
