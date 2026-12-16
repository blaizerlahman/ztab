mod frecency;
mod host;
mod install;
mod ipc;
mod protocol;
mod search;
mod tui;

use clap::{Parser, Subcommand};
use frecency::FrecencyStore;
use protocol::{IpcRequest, IpcResponse, TabInfo};
use std::process::ExitCode;

#[derive(Parser, Debug)]
#[command(
    name = "ztab",
    version,
    about = "Zoxide-style fuzzy tab switcher for Google Chrome"
)]
struct Cli {
    /// Open interactive fuzzy picker
    #[arg(short, long)]
    interactive: bool,

    /// Skip OS-level application activation after focusing the tab
    #[arg(long)]
    no_activate: bool,

    #[command(subcommand)]
    command: Option<Command>,

    /// Search query terms (e.g. `ztab supa` or `ztab github pr`)
    #[arg(trailing_var_arg = true)]
    query: Vec<String>,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// List open tabs (optionally filtered by fuzzy query)
    List {
        /// Optional fuzzy query
        query: Vec<String>,
    },
    /// Install Chrome Native Messaging host manifest for your extension ID
    Install {
        /// 32-character Chrome extension ID from chrome://extensions
        extension_id: String,
    },
    /// Check connected Chrome extension hosts
    Status,
    /// Run in Chrome Native Messaging host mode (invoked automatically by Chrome)
    Host,
}

fn main() -> ExitCode {
    // Chrome passes `chrome-extension://<id>/` as argv[1] when spawning a Native Messaging host.
    if std::env::args()
        .skip(1)
        .any(|arg| arg.starts_with("chrome-extension://"))
    {
        if let Err(err) = host::run_native_host() {
            eprintln!("ztab native host error: {err}");
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }

    let cli = Cli::parse();

    match cli.command {
        Some(Command::Host) => {
            if let Err(err) = host::run_native_host() {
                eprintln!("ztab native host error: {err}");
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        Some(Command::Install { extension_id }) => match install::install_manifest(&extension_id, None) {
            Ok(paths) => {
                println!("Installed Native Messaging manifest:");
                for p in paths {
                    println!("  {}", p.display());
                }
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("Install failed: {err}");
                ExitCode::FAILURE
            }
        },
        Some(Command::Status) => run_status(),
        Some(Command::List { query }) => run_list(&query.join(" ")),
        None => {
            let query_str = cli.query.join(" ");
            let interactive = cli.interactive || query_str.trim().is_empty();
            run_jump(&query_str, interactive, !cli.no_activate)
        }
    }
}

fn fetch_all_tabs() -> Result<Vec<TabInfo>, String> {
    let endpoints = ipc::discover_endpoints()
        .map_err(|e| format!("Failed to read ztab runtime directory: {e}"))?;

    if endpoints.is_empty() {
        return Err(
            "No active Chrome extension host found. Make sure Chrome is running, the ztab extension is enabled, and you ran `ztab install <extension-id>`."
                .to_string(),
        );
    }

    let mut all_tabs = Vec::new();
    let mut last_err = None;
    let mut connected_any = false;

    for info in endpoints {
        match ipc::send_request(&info.endpoint, &IpcRequest::ListTabs) {
            Ok(IpcResponse::Tabs { tabs, browser }) => {
                connected_any = true;
                for mut tab in tabs {
                    tab.endpoint_name = info.endpoint.clone();
                    tab.browser = browser.clone();
                    all_tabs.push(tab);
                }
            }
            Ok(IpcResponse::Error { message }) => {
                connected_any = true;
                last_err = Some(message);
            }
            Ok(_) => {}
            Err(err) => {
                ipc::cleanup_stale_endpoint(&info);
                last_err = Some(err.to_string());
            }
        }
    }

    if !connected_any {
        return Err(format!(
            "Could not connect to any Chrome host ({}). Is Chrome open with the ztab extension?",
            last_err.unwrap_or_else(|| "no active sockets".to_string())
        ));
    }

    Ok(all_tabs)
}

fn run_status() -> ExitCode {
    let Ok(endpoints) = ipc::discover_endpoints() else {
        eprintln!("Failed to read runtime directory.");
        return ExitCode::FAILURE;
    };

    if endpoints.is_empty() {
        println!("No connected Chrome hosts found.");
        return ExitCode::FAILURE;
    }

    let mut ok_count = 0;
    for info in endpoints {
        match ipc::send_request(&info.endpoint, &IpcRequest::Ping) {
            Ok(IpcResponse::Pong { pid, browser }) => {
                ok_count += 1;
                println!(
                    "Connected: pid={} browser={} endpoint={}",
                    pid,
                    browser.as_deref().unwrap_or("Chrome"),
                    info.endpoint
                );
            }
            Ok(IpcResponse::Error { message }) => {
                eprintln!("Host pid={} error: {}", info.pid, message);
            }
            Ok(_) => {}
            Err(err) => {
                ipc::cleanup_stale_endpoint(&info);
                eprintln!("Removed stale endpoint pid={} ({})", info.pid, err);
            }
        }
    }

    if ok_count > 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn run_list(query: &str) -> ExitCode {
    let tabs = match fetch_all_tabs() {
        Ok(t) => t,
        Err(msg) => {
            eprintln!("{msg}");
            return ExitCode::FAILURE;
        }
    };

    let frecency = FrecencyStore::default_path()
        .map(|p| FrecencyStore::load(&p))
        .unwrap_or_default();
    let ranked = search::rank_tabs(&tabs, query, &frecency);

    for item in ranked {
        println!(
            "{}\t{}\t{}",
            item.tab.id, item.tab.title, item.display_url
        );
    }

    ExitCode::SUCCESS
}

fn run_jump(query: &str, interactive: bool, activate_os_app: bool) -> ExitCode {
    let tabs = match fetch_all_tabs() {
        Ok(t) => t,
        Err(msg) => {
            eprintln!("{msg}");
            return ExitCode::FAILURE;
        }
    };

    if tabs.is_empty() {
        eprintln!("No open Chrome tabs found.");
        return ExitCode::FAILURE;
    }

    let frecency = FrecencyStore::default_path()
        .map(|p| FrecencyStore::load(&p))
        .unwrap_or_default();

    let chosen = if interactive {
        match tui::pick_tab_interactive(&tabs, query, &frecency) {
            Ok(Some(tab)) => tab,
            Ok(None) => return ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("TUI error: {err}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        let ranked = search::rank_tabs(&tabs, query, &frecency);
        let Some(best) = ranked.into_iter().next() else {
            eprintln!("No open tab matched '{query}'.");
            return ExitCode::FAILURE;
        };
        best.tab
    };

    let req = IpcRequest::FocusTab {
        tab_id: chosen.id,
        window_id: chosen.window_id,
        url: Some(chosen.url.clone()),
    };

    match ipc::send_request(&chosen.endpoint_name, &req) {
        Ok(IpcResponse::Focused { .. }) => {
            if activate_os_app {
                activate_browser_app(chosen.browser.as_deref());
            }
            println!("{} ({})", chosen.title, search::format_display_url(&chosen.url));
            ExitCode::SUCCESS
        }
        Ok(IpcResponse::Error { message }) => {
            eprintln!("Failed to focus tab: {message}");
            ExitCode::FAILURE
        }
        Ok(_) => ExitCode::FAILURE,
        Err(err) => {
            eprintln!("Failed to communicate with host: {err}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(target_os = "macos")]
fn activate_browser_app(browser: Option<&str>) {
    let app_name = match browser {
        Some(b) if b.contains("Brave") => "Brave Browser",
        Some(b) if b.contains("Edge") => "Microsoft Edge",
        Some(b) if b.contains("Arc") => "Arc",
        Some(b) if b.contains("Chromium") => "Chromium",
        Some(b) if b.contains("Canary") => "Google Chrome Canary",
        _ => "Google Chrome",
    };
    let _ = std::process::Command::new("open")
        .args(["-a", app_name])
        .status();
}

#[cfg(not(target_os = "macos"))]
fn activate_browser_app(_browser: Option<&str>) {}
