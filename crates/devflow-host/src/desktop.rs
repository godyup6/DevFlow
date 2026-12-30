use std::{ffi::OsStr, io, path::Path};

#[cfg(unix)]
use std::process::Command;

#[cfg(target_os = "macos")]
fn desktop_bundle(provider: &str) -> Option<std::path::PathBuf> {
    let names: &[&str] = match provider {
        "codex" => &["ChatGPT.app", "Codex.app"],
        "claude" => &["Claude.app"],
        "antigravity" => &["Antigravity.app"],
        _ => return None,
    };
    let mut roots = vec![std::path::PathBuf::from("/Applications")];
    if let Some(home) = dirs::home_dir() {
        roots.push(home.join("Applications"));
    }
    roots
        .iter()
        .flat_map(|root| names.iter().map(move |name| root.join(name)))
        .find(|path| path.is_dir())
}

#[cfg(target_os = "macos")]
pub fn desktop_installed(provider: &str) -> bool {
    desktop_bundle(provider).is_some()
}

#[cfg(target_os = "macos")]
pub fn desktop_version(provider: &str) -> Option<String> {
    let path = desktop_bundle(provider)?.join("Contents/Info.plist");
    let output = Command::new("/usr/bin/plutil")
        .args(["-extract", "CFBundleShortVersionString", "raw", "-o", "-"])
        .arg(path)
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
}

#[cfg(target_os = "linux")]
pub fn desktop_installed(provider: &str) -> bool {
    if provider == "claude" {
        return claude_launcher().is_some();
    }
    Command::new("xdg-mime")
        .args(["query", "default", &format!("x-scheme-handler/{provider}")])
        .output()
        .is_ok_and(|output| output.status.success() && !output.stdout.is_empty())
}

#[cfg(windows)]
pub fn desktop_installed(provider: &str) -> bool {
    use std::ptr::null;
    use windows_sys::Win32::UI::Shell::{
        ASSOCF_IS_PROTOCOL, ASSOCSTR_EXECUTABLE, AssocQueryStringW,
    };
    if provider == "claude" {
        return claude_launcher().is_some();
    }
    let scheme: Vec<u16> = provider.encode_utf16().chain([0]).collect();
    let mut capacity = 0;
    unsafe {
        AssocQueryStringW(
            ASSOCF_IS_PROTOCOL,
            ASSOCSTR_EXECUTABLE,
            scheme.as_ptr(),
            null(),
            std::ptr::null_mut(),
            &mut capacity,
        );
    }
    capacity > 1
}

#[cfg(target_os = "linux")]
fn claude_launcher() -> Option<std::path::PathBuf> {
    let roots =
        std::env::var_os("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    dirs::data_dir()
        .into_iter()
        .chain(std::env::split_paths(&roots))
        .filter(|path| path.is_absolute())
        .flat_map(|root| {
            ["claude-desktop.desktop", "claude.desktop"]
                .map(|name| root.join("applications").join(name))
        })
        .find(|path| path.is_file())
}

#[cfg(windows)]
fn claude_launcher() -> Option<std::path::PathBuf> {
    let local = dirs::data_local_dir()?;
    [
        local.join("AnthropicClaude/claude.exe"),
        local.join("Programs/Claude/Claude.exe"),
    ]
    .into_iter()
    .find(|path| path.is_file())
}

pub fn open_claude() -> io::Result<(&'static str, Vec<String>)> {
    #[cfg(target_os = "macos")]
    let (program, name, args) = (
        "/usr/bin/open",
        "open",
        vec!["-a".to_string(), "Claude".into()],
    );
    #[cfg(not(target_os = "macos"))]
    let launcher = claude_launcher().ok_or_else(|| io::Error::other("找不到 Claude Desktop"))?;
    #[cfg(target_os = "linux")]
    let (program, name, args) = (
        "gio",
        "gio",
        vec![
            "launch".to_string(),
            launcher.to_string_lossy().into_owned(),
        ],
    );
    #[cfg(unix)]
    {
        if !Command::new(program).args(&args).status()?.success() {
            return Err(io::Error::other("无法打开 Claude Desktop，请复制上下文"));
        }
        Ok((name, args))
    }
    #[cfg(windows)]
    {
        launch(launcher.as_os_str())?;
        Ok(("Claude.exe", vec![]))
    }
}

#[cfg(unix)]
fn launch(target: &OsStr) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    let mut command = Command::new("/usr/bin/open");
    #[cfg(target_os = "linux")]
    let mut command = Command::new("xdg-open");
    if command.arg(target).status()?.success() {
        Ok(())
    } else {
        Err(io::Error::other("系统未能打开指定内容"))
    }
}

#[cfg(windows)]
fn launch(target: &OsStr) -> io::Result<()> {
    use std::{
        os::windows::ffi::OsStrExt,
        ptr::{null, null_mut},
    };
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    let value: Vec<_> = target.encode_wide().chain([0]).collect();
    let status = unsafe {
        ShellExecuteW(
            null_mut(),
            null(),
            value.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    };
    if status as usize <= 32 {
        return Err(io::Error::other(format!(
            "系统打开失败，错误码 {}",
            status as usize
        )));
    }
    Ok(())
}

pub fn open_file(path: &Path, reveal: bool) -> io::Result<()> {
    if !path.is_absolute() {
        return Err(io::Error::other("需要绝对路径"));
    }
    if !reveal {
        return launch(path.as_os_str());
    }
    #[cfg(target_os = "macos")]
    {
        if Command::new("/usr/bin/open")
            .arg("-R")
            .arg(path)
            .status()?
            .success()
        {
            return Ok(());
        }
        Err(io::Error::other("无法在 Finder 中定位文件"))
    }
    #[cfg(not(target_os = "macos"))]
    launch(
        path.parent()
            .ok_or_else(|| io::Error::other("找不到文件所在目录"))?
            .as_os_str(),
    )
}

pub fn open_uri(url: &str) -> io::Result<()> {
    launch(OsStr::new(url))
}

#[cfg(target_os = "macos")]
pub fn resume_terminal(cwd: &Path, executable: &Path, option: &str, id: &str) -> io::Result<()> {
    // The script is fixed. Each argument is shell-quoted by AppleScript.
    let script = r#"on run argv
        set lineText to "cd -- " & quoted form of (item 1 of argv) & " && " & quoted form of (item 2 of argv) & " " & quoted form of (item 3 of argv) & " " & quoted form of (item 4 of argv)
        tell application "Terminal"
            do script lineText
            activate
        end tell
    end run"#;
    let status = Command::new("/usr/bin/osascript")
        .args(["-e", script, "--"])
        .arg(cwd)
        .arg(executable)
        .args([option, id])
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other("终端无法打开会话"))
    }
}

#[cfg(not(target_os = "macos"))]
pub fn resume_terminal(_: &Path, _: &Path, _: &str, _: &str) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "请复制命令在终端续接",
    ))
}
