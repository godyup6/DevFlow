use super::{Database, cli_path, request_close};
use devflow_core::{ActivityMonitor, Store};
use serde_json::Value;
use std::{
    ffi::{CStr, c_char},
    path::PathBuf,
    sync::{Mutex, OnceLock, mpsc},
    thread,
    time::Duration,
};
use tauri::{AppHandle, Manager};

unsafe extern "C" {
    fn devflow_status_install(action: extern "C" fn(*const c_char), packaged: bool);
    fn devflow_status_snapshot(bytes: *const u8, length: usize);
    fn devflow_status_appearance(mode: u8);
    fn devflow_status_language(bytes: *const u8, length: usize);
    fn devflow_status_toggle();
}

pub fn language(catalog: &str) {
    // Swift copies the catalog before scheduling the main-thread refresh.
    unsafe { devflow_status_language(catalog.as_ptr(), catalog.len()) }
}

pub fn appearance(mode: u8) {
    unsafe { devflow_status_appearance(mode) }
}

pub fn toggle() {
    unsafe { devflow_status_toggle() }
}

static APP: OnceLock<AppHandle> = OnceLock::new();
static REFRESH: OnceLock<mpsc::SyncSender<()>> = OnceLock::new();
static TARGET: Mutex<Option<Value>> = Mutex::new(None);

pub fn take_target() -> Option<Value> {
    TARGET.lock().ok()?.take()
}

pub fn show(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = app.show();
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

extern "C" fn handle_action(command: *const c_char) {
    let Some(app) = APP.get() else { return };
    // Swift's withCString keeps this pointer alive for the callback only.
    let Ok(command) = (unsafe { CStr::from_ptr(command) }).to_str() else {
        return;
    };
    match command {
        "refresh" => {
            if let Some(refresh) = REFRESH.get() {
                let _ = refresh.try_send(());
            }
        }
        "quit" => request_close(app, true),
        "open" => show(app),
        target => {
            let Ok(value) = serde_json::from_str::<Value>(target) else {
                return;
            };
            if let Ok(mut pending) = TARGET.lock() {
                *pending = Some(value)
            }
            show(app);
            if let Some(window) = app.get_webview_window("main") {
                // If a reload is in progress, startStorage consumes the pending target.
                let _ = window.eval("window.devflowOpenActivity?.()");
            }
        }
    }
}

fn publish(data: &[u8]) {
    // Swift copies the bytes before dispatching the UI update to the main queue.
    unsafe { devflow_status_snapshot(data.as_ptr(), data.len()) }
}

fn monitor(path: PathBuf, refresh: mpsc::Receiver<()>) {
    let mut reader = None;
    let mut force = true;
    let mut previous = Vec::new();
    loop {
        let result = (|| {
            let monitor = match &mut reader {
                Some(monitor) => monitor,
                None => reader.insert(ActivityMonitor::open(&path)?),
            };
            monitor.poll(force)
        })();
        match result {
            Ok(Some(snapshot)) => {
                if let Ok(bytes) = serde_json::to_vec(&snapshot)
                    && (force || bytes != previous)
                {
                    publish(&bytes);
                    previous = bytes;
                }
            }
            Ok(None) => {}
            Err(error) => {
                eprintln!("菜单栏读取失败 {error}");
                reader = None;
                previous.clear();
                publish(b"{}");
            }
        }
        force = match refresh.recv_timeout(Duration::from_secs(2)) {
            Ok(()) => true,
            Err(mpsc::RecvTimeoutError::Timeout) => false,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
    }
}

pub fn install(app: &AppHandle) {
    let _ = APP.set(app.clone());
    let (refresh, receiver) = mpsc::sync_channel(1);
    let _ = REFRESH.set(refresh);
    // Tauri calls setup on the AppKit main thread.
    unsafe { devflow_status_install(handle_action, !cfg!(debug_assertions)) }
    let handle = app.clone();
    thread::spawn(move || {
        let db = handle.state::<Database>();
        let path = loop {
            match db.with(|store| Ok(store.database_path()?.to_owned())) {
                Ok(path) => break path,
                Err(_) => {
                    publish(b"{}");
                    thread::sleep(Duration::from_secs(5));
                }
            }
        };
        let activity_path = path.clone();
        thread::spawn(move || monitor(activity_path, receiver));
        // Large worktrees must not block the status panel or lease recovery.
        let storage_path = path.clone();
        thread::spawn(move || {
            loop {
                if let Err(error) = devflow_core::clean_accepted_worktrees(&storage_path) {
                    eprintln!("工作区回收失败 {error}");
                }
                if let Err(error) = devflow_core::clean_failed_worktrees(&storage_path) {
                    eprintln!("失败工作区回收失败 {error}");
                }
                thread::sleep(Duration::from_secs(6 * 3600));
            }
        });
        // A hidden WebKit window may suspend JS timers. Recover on a separate
        // connection, independently of rendering or long-running Agent probes.
        let mut min_age = 0;
        loop {
            if let Ok(cli) = cli_path(&handle) {
                match Store::open(&path)
                    .and_then(|mut store| devflow_runner::recover(&mut store, &cli, min_age))
                {
                    Ok(rows) => {
                        min_age = 30;
                        if !rows.is_empty()
                            && let Some(window) = handle.get_webview_window("main")
                        {
                            let _ = window.eval("window.devflowRecovered?.()");
                        }
                    }
                    Err(error) => eprintln!("后台调度恢复失败 {error}"),
                }
            }
            thread::sleep(Duration::from_secs(30));
        }
    });
}
