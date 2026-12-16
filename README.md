# ztab

A `zoxide`-style fuzzy tab switcher for Google Chrome (and Chromium browsers), written in Rust with a Manifest V3 Chrome extension connected over Native Messaging + local IPC.

## Features

- **Instant jump (`ztab supa`)**: Fuzzy-matches open tab titles, domains, URLs, and tab groups with `nucleo-matcher` and jumps straight to the top match, bringing its Chrome window to the front.
- **Zoxide-style frecency**: Learns from both your normal browsing in Chrome and your `ztab` jumps so frequently/recently used tabs win ties naturally.
- **Built-in interactive TUI (`ztab -i` or `ztab`)**: Live fuzzy picker with character match highlighting and keyboard navigation (`↑`/`↓` or `Ctrl+J`/`Ctrl+K`, `Enter`, `Esc`).
- **Cross-platform, zero separate daemon**: Chrome automatically launches and closes the `ztab` Native Messaging host alongside the browser, communicating with CLI calls over Unix domain sockets (macOS/Linux) or Named Pipes (Windows).

## Setup

### 1. Build & install the `ztab` CLI

```bash
cargo install --path .
```

Make sure `~/.cargo/bin` is on your `PATH`.

### 2. Load the Chrome Extension

1. Open `chrome://extensions` in Chrome.
2. Enable **Developer mode** (top right).
3. Click **Load unpacked** and select the [`extension/`](./extension) directory.
4. Copy the generated 32-character **Extension ID** (or click the `ztab` extension icon in Chrome's toolbar to copy the install command).

### 3. Register the Native Messaging Host

```bash
ztab install <EXTENSION_ID>
```

Then click **Reconnect** in the `ztab` extension popup (or reload the extension), and verify with:

```bash
ztab status
```

## Usage

```bash
# Jump directly to the best matching tab
ztab supa
ztab github pull

# Open the interactive TUI fuzzy picker
ztab
ztab -i
ztab -i docs

# List matching tabs (script-friendly)
ztab list
ztab list supa
```
