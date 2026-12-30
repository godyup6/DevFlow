use std::{
    env, io,
    path::{Path, PathBuf},
    process::Command,
};

fn search_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<_> = env::split_paths(&env::var_os("PATH").unwrap_or_default())
        .filter(|path| path.is_absolute())
        .collect();
    if let Some(home) = dirs::home_dir() {
        for bin in [
            ".local/bin",
            ".npm-global/bin",
            ".antigravity/antigravity/bin",
        ] {
            dirs.push(home.join(bin));
        }
    }
    #[cfg(target_os = "macos")]
    dirs.push("/opt/homebrew/bin".into());
    #[cfg(unix)]
    dirs.extend(["/usr/local/bin", "/usr/bin", "/bin"].map(PathBuf::from));
    #[cfg(windows)]
    {
        if let Some(roaming) = dirs::data_dir() {
            dirs.push(roaming.join("npm"));
        }
        if let Some(local) = dirs::data_local_dir() {
            dirs.push(local.join("Programs/Git/cmd"));
            dirs.push(local.join("Microsoft/WindowsApps"));
        }
        for key in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(root) = env::var_os(key).map(PathBuf::from) {
                dirs.push(root.join("Git/cmd"));
                dirs.push(root.join("nodejs"));
            }
        }
    }
    let mut seen = std::collections::HashSet::new();
    dirs.retain(|dir| dir.is_absolute() && seen.insert(dir.clone()));
    dirs
}

fn executable(path: &Path) -> bool {
    if !path.is_absolute() || !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(windows)]
    {
        path.extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| {
                ["exe", "cmd", "bat", "com"]
                    .iter()
                    .any(|kind| ext.eq_ignore_ascii_case(kind))
            })
    }
}

pub fn tool_path(name: &str) -> Option<PathBuf> {
    if !crate::valid_filename(name) {
        return None;
    }
    for dir in search_dirs() {
        let path = dir.join(name);
        if executable(&path) {
            return Some(path);
        }
        #[cfg(windows)]
        for ext in ["exe", "cmd", "bat", "com"] {
            let path = dir.join(format!("{name}.{ext}"));
            if executable(&path) {
                return Some(path);
            }
        }
    }
    None
}

pub fn agent_paths(provider: &str, configured: &str) -> Vec<PathBuf> {
    if !configured.is_empty() {
        return vec![PathBuf::from(configured)]
            .into_iter()
            .filter(|p| executable(p))
            .collect();
    }
    let bin = match provider {
        "claude" | "codex" => provider,
        "antigravity" => "agy",
        _ => return vec![],
    };
    let mut paths = vec![];
    for dir in search_dirs() {
        #[cfg(unix)]
        paths.push(dir.join(bin));
        #[cfg(windows)]
        for ext in ["exe", "cmd", "bat", "com"] {
            paths.push(dir.join(bin).with_extension(ext));
        }
    }
    #[cfg(target_os = "macos")]
    if provider == "codex" {
        paths.push("/Applications/Codex.app/Contents/Resources/codex".into());
        paths.push("/Applications/ChatGPT.app/Contents/Resources/codex-cli/bin/codex".into());
    }
    paths.retain(|path| executable(path));
    paths
}

pub fn agent_command(path: &Path) -> Command {
    let mut cmd = crate::background_command(path);
    let mut dirs = search_dirs();
    if let Some(parent) = path.parent().filter(|p| p.is_absolute())
        && !dirs.iter().any(|p| p == parent)
    {
        dirs.push(parent.to_owned());
    }
    if let Ok(paths) = env::join_paths(&dirs) {
        cmd.env("PATH", paths);
    }
    cmd.env_remove("CODEX_THREAD_ID")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env_remove("CLAUDE_CODE_MESSAGING_SOCKET")
        .env_remove("CLAUDE_CODE_MESSAGING_TOKEN")
        .env_remove("ANTIGRAVITY_CONVERSATION_ID")
        .env_remove("ANTIGRAVITY_PROJECT_ID")
        .env_remove("ANTIGRAVITY_ENVIRONMENT_ID")
        .env_remove("ANTIGRAVITY_LS_ADDRESS")
        .env_remove("ANTIGRAVITY_CSRF_TOKEN")
        .env_remove("ANTIGRAVITY_AGENTAPI_EXE");
    cmd
}

fn git_path() -> io::Result<PathBuf> {
    if let Some(path) = env::var_os("DEVFLOW_GIT").map(PathBuf::from) {
        if !executable(&path) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "DEVFLOW_GIT 需要指向可执行文件的绝对路径",
            ));
        }
        return Ok(path);
    }
    let name = format!("git{}", env::consts::EXE_SUFFIX);
    search_dirs()
        .into_iter()
        .map(|dir| dir.join(&name))
        .find(|p| executable(p))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "未找到 Git，请安装 Git 或设置 DEVFLOW_GIT",
            )
        })
}

pub fn git_command(root: &Path) -> io::Result<Command> {
    let mut cmd = Command::new(git_path()?);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    }
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_NAMESPACE",
        "GIT_CONFIG_PARAMETERS",
        "GIT_CONFIG_COUNT",
        "GIT_EXEC_PATH",
        "GIT_PREFIX",
        "GIT_EXTERNAL_DIFF",
        "GIT_DIFF_OPTS",
        "GIT_LITERAL_PATHSPECS",
        "GIT_GLOB_PATHSPECS",
        "GIT_NOGLOB_PATHSPECS",
        "GIT_ICASE_PATHSPECS",
    ] {
        cmd.env_remove(name);
    }
    cmd.current_dir(root)
        .env("LC_ALL", "C")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .args([
            "--literal-pathspecs",
            "--no-replace-objects",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "merge.autoStash=false",
        ]);
    Ok(cmd)
}

pub fn diff_files(before: &Path, after: &Path) -> io::Result<std::process::Output> {
    #[cfg(unix)]
    if Path::new("/usr/bin/diff").is_file() {
        return Command::new("/usr/bin/diff")
            .env("LC_ALL", "C")
            .args(["-U", "0", "--"])
            .arg(before)
            .arg(after)
            .output();
    }
    git_command(&env::current_dir()?)?
        .args([
            "diff",
            "--no-index",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--unified=0",
            "--",
        ])
        .arg(before)
        .arg(after)
        .output()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_agent_path_is_authoritative() {
        assert!(agent_paths("codex", "codex").is_empty());
        let exe = env::current_exe().unwrap();
        assert_eq!(agent_paths("custom", exe.to_str().unwrap()), [exe]);
        assert!(search_dirs().iter().all(|p| p.is_absolute()));
    }

    #[test]
    fn git_uses_explicit_workspace_and_clears_inherited_repository() {
        let root = tempfile::tempdir().unwrap();
        let command = git_command(root.path()).unwrap();
        assert!(Path::new(command.get_program()).is_absolute());
        assert_eq!(command.get_current_dir(), Some(root.path()));
        for key in ["GIT_DIR", "GIT_INDEX_FILE", "GIT_CONFIG_COUNT"] {
            assert!(command.get_envs().any(|(k, v)| k == key && v.is_none()));
        }
    }
}
