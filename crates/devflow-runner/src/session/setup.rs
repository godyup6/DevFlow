use super::*;
use std::fs;

fn root(provider: &str) -> Result<PathBuf> {
    match provider {
        "antigravity" => Ok(home()?.join(".gemini/config")),
        #[cfg(unix)]
        "claude" => super::claude::config(),
        "codex" => Ok(env::var_os("CODEX_HOME")
            .map(PathBuf::from)
            .unwrap_or(home()?.join(".codex"))),
        _ => Err(Error::invalid("请选择已支持的原会话提供商")),
    }
}

fn source(cli: &Path) -> Result<PathBuf> {
    let parent = cli.parent().ok_or(Error::Stale)?;
    // Cargo builds can load the workspace copy without embedding the build machine's path.
    let resources = parent.join("../Resources");
    let workspace = parent
        .ancestors()
        .find(|dir| dir.ends_with("target"))
        .and_then(Path::parent)
        .filter(|dir| dir.join("crates/devflow-runner/Cargo.toml").is_file());
    for base in [parent, resources.as_path()].into_iter().chain(workspace) {
        let path = base.join("skills/devflow");
        if path.join("SKILL.md").is_file() {
            return Ok(path.canonicalize()?);
        }
    }
    Err(Error::invalid("缺少内置 DevFlow Skill"))
}

fn matches_bundle(bundle: &Path, installed: &Path) -> Result<bool> {
    for entry in fs::read_dir(bundle)? {
        let entry = entry?;
        let local = installed.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            if !matches_bundle(&entry.path(), &local)? {
                return Ok(false);
            }
        } else if !local.is_file() || fs::read(entry.path())? != fs::read(local)? {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(super) fn status(provider: &str) -> Result<Value> {
    let root = root(provider)?;
    let skill = root.join("skills/devflow");
    let sidecar = root.join("sidecars/devflow/sidecar.json");
    let installed = skill.join("SKILL.md").is_file();
    let bundled = source(&env::current_exe()?)?;
    let current = installed && matches_bundle(&bundled, &skill)?;
    let version = fs::read_to_string(skill.join("SKILL.md")).unwrap_or_default();
    let version = version.lines().find_map(|line| {
        line.strip_prefix("<!-- DevFlow ")
            .and_then(|v| v.strip_suffix(" -->"))
    });
    Ok(
        json!({"skill":installed,"skillCurrent":current,"skillVersion":version,
        "skillSource":if skill.is_symlink(){"link"}else if installed{"directory"}else{"missing"},
        "bundledVersion":env!("CARGO_PKG_VERSION"),
        "sidecar":provider=="antigravity" && sidecar.is_file()}),
    )
}

// Updating the Skill is explicit and independent of Hook/Sidecar configuration.
// Preserve both user-edited directories and links to earlier app bundles.
#[cfg(unix)]
pub fn update_skill(cli: &Path, provider: &str) -> Result<Value> {
    let root = root(provider)?;
    let bundle = source(&cli.canonicalize()?)?;
    let target = root.join("skills/devflow");
    if target.canonicalize().ok().as_ref() == Some(&bundle) {
        return status(provider);
    }
    if target.symlink_metadata().is_ok()
        && !target.is_symlink()
        && !target.join("SKILL.md").is_file()
    {
        return Err(Error::invalid("该位置已有其他内容，请先核对 Skill 目录"));
    }
    let backup = root
        .join("devflow-backups")
        .join(uuid::Uuid::new_v4().to_string());
    fs::create_dir_all(target.parent().ok_or(Error::Stale)?)?;
    fs::create_dir_all(&backup)?;
    let old = backup.join("devflow");
    let existing = target.symlink_metadata().is_ok();
    if existing {
        fs::rename(&target, &old)?;
    }
    if let Err(e) = std::os::unix::fs::symlink(&bundle, &target) {
        if existing && target.symlink_metadata().is_err() {
            fs::rename(&old, &target)?;
        }
        return Err(e.into());
    }
    let mut result = status(provider)?;
    if existing {
        result["backup"] = json!(old);
    }
    Ok(result)
}

#[cfg(not(unix))]
pub fn update_skill(_: &Path, _: &str) -> Result<Value> {
    Err(Error::invalid("该平台暂不支持软链接更新"))
}

#[cfg(unix)]
fn update_hook(root: &Path, cli: &Path, db: &Path, remove: bool) -> Result<()> {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    let path = root.join("settings.json");
    if path.is_symlink() {
        return Err(Error::invalid(
            "请手动配置 Claude 会话注册 Hook，设置文件为软链接",
        ));
    }
    let original = match fs::read(&path) {
        Ok(data) => Some(data),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && remove => return Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    let mut settings: Value = serde_json::from_slice(original.as_deref().unwrap_or(b"{}"))?;
    let quote = |p: &Path| format!("'{}'", p.to_string_lossy().replace('\'', "'\\''"));
    let command = format!("{} --db {} session hook", quote(cli), quote(db));
    let entry = json!({"hooks":[{"type":"command","command":command,"timeout":5}]});
    let invalid = || Error::invalid("Claude Hook 设置格式不兼容，请检查 settings.json");
    let hooks = settings
        .as_object_mut()
        .ok_or_else(invalid)?
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(invalid)?;
    let entries = hooks
        .entry("SessionStart")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or_else(invalid)?;
    if remove {
        if !entries.contains(&entry) {
            return Ok(());
        }
        entries.retain(|v| v != &entry);
        if entries.is_empty() {
            hooks.remove("SessionStart");
        }
        if hooks.is_empty() {
            settings.as_object_mut().unwrap().remove("hooks");
        }
    } else {
        if entries.contains(&entry) {
            return Ok(());
        }
        entries.push(entry);
    }
    let tmp = root.join(format!(".devflow-{}.tmp", uuid::Uuid::new_v4()));
    let file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    let save = || -> Result<()> {
        (&file).write_all(serde_json::to_string_pretty(&settings)?.as_bytes())?;
        file.sync_all()?;
        if fs::read(&path).ok() != original {
            return Err(Error::invalid("Claude 配置已更新，请重试"));
        }
        fs::rename(&tmp, &path)?;
        Ok(())
    };
    let result = save();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

#[cfg(unix)]
pub fn configure(store: &Store, cli: &Path, provider: &str, remove: bool) -> Result<Value> {
    use std::io::Write;
    let root = root(provider)?;
    let cli = cli.canonicalize()?;
    let source = source(&cli)?;
    let skill = root.join("skills/devflow");
    let sidecar = root.join("sidecars/devflow/sidecar.json");
    let manifest = json!({"display_name":"DevFlow","description":"向已绑定的会话发送 DevFlow 领取通知",
        "command":cli,"args":["--db",store.database_path()?.canonicalize()?,"session","sidecar"],
        "restart_policy":"always","has_web_ui":false});
    if skill.symlink_metadata().is_ok() && fs::read_link(&skill).ok().as_ref() != Some(&source) {
        return Err(Error::invalid(
            "存在其他来源的 devflow Skill，请核对安装目录",
        ));
    }
    if provider == "antigravity"
        && sidecar.symlink_metadata().is_ok()
        && (sidecar.is_symlink()
            || serde_json::from_slice::<Value>(&fs::read(&sidecar)?)? != manifest)
    {
        return Err(Error::invalid(
            "已有其他 Sidecar 配置，请核对 CLI 和数据库路径",
        ));
    }
    if remove {
        if provider == "claude" {
            update_hook(&root, &cli, &store.database_path()?.canonicalize()?, true)?;
        }
        if provider == "antigravity" && sidecar.is_file() {
            fs::remove_file(&sidecar)?;
        }
        if skill.is_symlink() {
            fs::remove_file(&skill)?;
        }
    } else {
        fs::create_dir_all(root.join("skills"))?;
        let new_link = !skill.is_symlink();
        if new_link {
            std::os::unix::fs::symlink(&source, &skill)?;
        }
        if provider == "claude"
            && let Err(error) =
                update_hook(&root, &cli, &store.database_path()?.canonicalize()?, false)
        {
            if new_link {
                let _ = fs::remove_file(&skill);
            }
            return Err(error);
        }
        if provider == "antigravity" && !sidecar.exists() {
            let write_manifest = || -> Result<()> {
                fs::create_dir_all(sidecar.parent().ok_or(Error::Stale)?)?;
                let mut file = fs::File::create_new(&sidecar)?;
                if let Err(error) =
                    file.write_all(serde_json::to_string_pretty(&manifest)?.as_bytes())
                {
                    let _ = fs::remove_file(&sidecar);
                    return Err(error.into());
                }
                Ok(())
            };
            if let Err(error) = write_manifest() {
                if new_link {
                    let _ = fs::remove_file(&skill);
                }
                return Err(error);
            }
        }
    }
    status(provider)
}

#[cfg(not(unix))]
pub fn configure(_: &Store, _: &Path, _: &str, _: bool) -> Result<Value> {
    Err(Error::invalid("该平台暂不支持自动安装"))
}
