use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs,
    io::Read,
    path::{Path, PathBuf},
};

use crate::{Error, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Binding {
    pub platform: String,
    pub directory: PathBuf,
    pub repository: Option<PathBuf>,
    pub subdirectory: PathBuf,
    pub branch: String,
    pub base_branch: String,
    pub target_branch: String,
    pub agent: String,
    pub build_command: String,
    pub test_command: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub preparation: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub required_tools: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub dependency_paths: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub lock_file: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub toolchain: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_free_mb: Option<u32>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ScanRule {
    id: String,
    #[serde(default)]
    name: String,
    detect: Markers,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
struct Markers {
    files: Vec<String>,
    directories: Vec<String>,
}

pub(super) fn validate_rules(rules: &[ScanRule]) -> Result<()> {
    if rules.len() > 64 {
        return Err(Error::invalid("最多配置 64 条扫描规则"));
    }
    for rule in rules {
        if rule.id != "shared" {
            rule.id.parse::<crate::Platform>()?;
        }
        let markers = &rule.detect;
        if !(1..=32).contains(&(markers.files.len() + markers.directories.len()))
            || rule.name.len() > 256
            || rule.name.chars().any(char::is_control)
        {
            return Err(Error::invalid(
                "请填写有效的规则名称和 1 至 32 个文件或目录标志",
            ));
        }
        for path in markers.files.iter().chain(&markers.directories) {
            if path.len() > 1024
                || path.chars().any(char::is_control)
                || path.contains(['\\', ':', '*', '?', '<', '>', '|', '"'])
                || path
                    .split('/')
                    .any(|part| !devflow_host::valid_filename(part) || part.ends_with(['.', ' ']))
            {
                return Err(Error::invalid(
                    "扫描标志须为以 / 分隔的相对路径，禁止使用 . 或 .. 路径段",
                ));
            }
        }
    }
    Ok(())
}

impl Binding {
    pub(super) fn validate_environment(&self) -> Result<()> {
        if self.preparation.len() > 16000
            || self.toolchain.len() > 256
            || self.required_tools.len() > 32
            || self.dependency_paths.len() > 64
            || self.required_tools.iter().any(|name| {
                name.is_empty()
                    || name.len() > 128
                    || !name
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b".-_+".contains(&c))
                    || !devflow_host::valid_filename(name)
            })
        {
            return Err(Error::invalid(
                "请核对准备说明、工具链及工具名称，工具仅填写可执行文件名",
            ));
        }
        for path in self
            .dependency_paths
            .iter()
            .chain((!self.lock_file.is_empty()).then_some(&self.lock_file))
        {
            if path.is_empty()
                || path.len() > 1024
                || path.contains(['\\', ':'])
                || path.chars().any(char::is_control)
                || path.split('/').any(|p| {
                    p.is_empty() || p == "." || p == ".." || !devflow_host::valid_filename(p)
                })
            {
                return Err(Error::invalid("依赖和锁文件需填写安全的相对路径"));
            }
        }
        Ok(())
    }
}

fn marker_matches(root: &Path, relative: &str, directory: bool) -> bool {
    let mut path = root.to_owned();
    let mut parts = relative.split('/').peekable();
    while let Some(part) = parts.next() {
        path.push(part);
        let Ok(meta) = path.symlink_metadata() else {
            return false;
        };
        if parts.peek().is_none() && !directory {
            return meta.is_file();
        }
        if !meta.is_dir() {
            return false;
        }
    }
    true
}

impl ScanRule {
    fn matches(&self, root: &Path, files: &BTreeSet<String>, dirs: &BTreeSet<String>) -> bool {
        let present = |path: &str, directory: bool| {
            if let Some((first, _)) = path.split_once('/') {
                dirs.contains(first) && marker_matches(root, path, directory)
            } else if directory {
                dirs.contains(path)
            } else {
                files.contains(path)
            }
        };
        self.detect.files.iter().all(|p| present(p, false))
            && self.detect.directories.iter().all(|p| present(p, true))
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Repository {
    root: PathBuf,
    branch: String,
}

#[derive(Debug, Serialize)]
pub struct Candidate {
    pub binding: Binding,
    evidence: String,
}

#[derive(Debug, Default, Serialize)]
pub struct Scan {
    pub candidates: Vec<Candidate>,
    repositories: Vec<Repository>,
    pub warnings: Vec<String>,
    pub incomplete: bool,
}

fn git(path: &Path, args: &[&str]) -> Option<String> {
    let output = devflow_host::git_command(path)
        .ok()?
        .args(args)
        .output()
        .ok()?;
    output.status.success().then(|| {
        String::from_utf8_lossy(&output.stdout)
            .trim_end()
            .to_owned()
    })
}

fn repository(path: &Path) -> Option<Repository> {
    let root = devflow_host::canonicalize(git(path, &["rev-parse", "--show-toplevel"])?).ok()?;
    let branch = git(&root, &["symbolic-ref", "--quiet", "--short", "HEAD"]).unwrap_or_default();
    Some(Repository { root, branch })
}

fn directory(path: &Path) -> Result<PathBuf> {
    if !path.is_dir() {
        return Err(Error::invalid(format!(
            "目录不存在或无法访问「{}」",
            path.display()
        )));
    }
    Ok(devflow_host::canonicalize(path)?)
}

impl Binding {
    fn locate(&mut self, repo: Option<&Repository>) {
        self.repository = repo.map(|r| r.root.clone());
        self.subdirectory = repo
            .and_then(|r| self.directory.strip_prefix(&r.root).ok())
            .unwrap_or(Path::new(""))
            .to_path_buf();
        self.branch = repo.map(|r| r.branch.clone()).unwrap_or_default();
    }

    pub(crate) fn resolve(&mut self) -> Result<()> {
        if self.platform != "shared" {
            self.platform.parse::<crate::Platform>()?;
        }
        self.directory = directory(&self.directory)?;
        let repo = repository(&self.directory);
        self.locate(repo.as_ref());
        if self.base_branch.is_empty() {
            self.base_branch.clone_from(&self.branch);
        }
        if self.target_branch.is_empty() {
            self.target_branch.clone_from(&self.branch);
        }
        Ok(())
    }
}

fn ignored(name: &str) -> bool {
    name.starts_with('.')
        || name.ends_with(".app")
        || name.ends_with(".framework")
        || matches!(
            name,
            "build"
                | "target"
                | "dist"
                | "out"
                | "Pods"
                | "DerivedData"
                | "Carthage"
                | "node_modules"
                | "oh_modules"
                | "vendor"
                | "Generated"
                | "__pycache__"
                | "venv"
        )
}

// Read marker text only. Never execute a project's Gradle, Hvigor or package scripts.
fn marker(path: &Path) -> String {
    if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return String::new();
    }
    let mut bytes = Vec::new();
    if let Ok(file) = fs::File::open(path) {
        let _ = file.take(256 * 1024).read_to_end(&mut bytes);
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn android_plugin(path: &Path) -> bool {
    let body = marker(path);
    body.contains("com.android.") || body.contains("plugins.android.") || body.contains("android {")
}

fn detect(
    path: &Path,
    files: &BTreeSet<String>,
    children: &[PathBuf],
) -> Vec<(&'static str, String)> {
    let mut platforms = vec![];
    let settings = ["settings.gradle", "settings.gradle.kts"]
        .into_iter()
        .find(|s| files.contains(*s));
    let gradle = ["build.gradle", "build.gradle.kts"]
        .into_iter()
        .find(|s| files.contains(*s));
    let manifest = |dir: &Path| dir.join("src/main/AndroidManifest.xml").is_file();
    if settings.is_some() || gradle.is_some() {
        let plugin = gradle.is_some_and(|f| android_plugin(&path.join(f)));
        if plugin
            || manifest(path)
            || (settings.is_some()
                && children.iter().any(|dir| {
                    !dir.join(".git").exists()
                        && !dir.join("settings.gradle").exists()
                        && !dir.join("settings.gradle.kts").exists()
                        && (manifest(dir)
                            || android_plugin(&dir.join("build.gradle"))
                            || android_plugin(&dir.join("build.gradle.kts")))
                }))
        {
            platforms.push(("android", settings.or(gradle).unwrap().into()));
        }
    }
    let mac_only = path
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case("macos"));
    let xcode = children
        .iter()
        .find(|p| p.extension().is_some_and(|e| e == "xcworkspace"))
        .or_else(|| {
            children
                .iter()
                .find(|p| p.extension().is_some_and(|e| e == "xcodeproj"))
        });
    if let Some(project) = xcode
        && !mac_only
    {
        let settings = children
            .iter()
            .filter(|p| p.extension().is_some_and(|e| e == "xcodeproj"))
            .map(|p| marker(&p.join("project.pbxproj")))
            .collect::<Vec<_>>()
            .join("\n");
        if !settings.contains("SDKROOT = macosx")
            || settings.contains("iphoneos")
            || settings.contains("IPHONEOS_DEPLOYMENT_TARGET")
        {
            platforms.push((
                "ios",
                project.file_name().unwrap().to_string_lossy().to_string(),
            ));
        }
    }
    let hvigor = files.contains("hvigorfile.ts") || files.contains("hvigorw");
    if files.contains("build-profile.json5")
        && (hvigor || files.contains("oh-package.json5") || path.join("AppScope").is_dir())
    {
        platforms.push(("ohos", "build-profile.json5".into()));
    } else if hvigor && path.join("AppScope/app.json5").is_file() {
        platforms.push(("ohos", "AppScope/app.json5".into()));
    }
    if files.contains("pubspec.yaml")
        && marker(&path.join("pubspec.yaml")).lines().any(|l| {
            l.trim().starts_with("flutter:") || l.split_whitespace().take(2).eq(["sdk:", "flutter"])
        })
    {
        platforms.push(("shared", "pubspec.yaml · Flutter".into()));
    }
    for (id, file) in [
        ("rust", "Cargo.toml"),
        ("python", "pyproject.toml"),
        ("go", "go.mod"),
    ] {
        if files.contains(file) {
            platforms.push((id, file.into()));
        }
    }
    if files.contains("requirements.txt") && !files.contains("pyproject.toml") {
        platforms.push(("python", "requirements.txt".into()));
    }
    if files.contains("package.json")
        && let Ok(package) =
            serde_json::from_str::<serde_json::Value>(&marker(&path.join("package.json")))
    {
        let web = ["react", "vue", "next", "svelte", "@angular/core", "vite"]
            .iter()
            .any(|name| {
                package["dependencies"][name].is_string()
                    || package["devDependencies"][name].is_string()
            });
        platforms.push((if web { "web" } else { "node" }, "package.json".into()));
    }
    platforms
}

pub fn scan_projects(roots: &[PathBuf]) -> Result<Scan> {
    scan_projects_with_rules(roots, &[])
}

pub fn scan_projects_with_rules(roots: &[PathBuf], rules: &[ScanRule]) -> Result<Scan> {
    validate_rules(rules)?;
    if roots.is_empty() {
        return Err(Error::invalid("请指定扫描目录"));
    }
    let mut pending = VecDeque::new();
    for root in roots {
        let path = directory(root)?;
        if path
            .extension()
            .is_some_and(|e| e == "xcodeproj" || e == "xcworkspace")
        {
            pending.push_back((path.parent().unwrap().to_owned(), 0usize));
        } else {
            pending.push_back((path, 0usize));
        }
    }
    let mut visited = BTreeSet::new();
    let mut repos = BTreeMap::new();
    let mut scan = Scan::default();
    while let Some((path, depth)) = pending.pop_front() {
        if !visited.insert(path.clone()) {
            continue;
        }
        if visited.len() > 30000 {
            scan.incomplete = true;
            scan.warnings
                .push("目录数量达到上限，请缩小扫描范围".into());
            break;
        }
        let Ok(entries) = fs::read_dir(&path) else {
            scan.incomplete = true;
            scan.warnings
                .push(format!("无法读取「{}」", path.display()));
            continue;
        };
        let mut children = Vec::new();
        let mut dirs = BTreeSet::new();
        let mut files = BTreeSet::new();
        for entry in entries {
            let Ok((kind, entry)) = entry.and_then(|entry| Ok((entry.file_type()?, entry))) else {
                scan.incomplete = true;
                scan.warnings
                    .push(format!("无法读取「{}」中的目录项", path.display()));
                continue;
            };
            let name = entry.file_name().to_string_lossy().to_string();
            if kind.is_dir() {
                if !ignored(&name) {
                    children.push(entry.path());
                }
                if !rules.is_empty() {
                    dirs.insert(name);
                }
            } else if kind.is_file() {
                files.insert(name);
            }
        }
        children.sort();
        let mut markers = detect(&path, &files, &children);
        for rule in rules {
            if !markers.iter().any(|(platform, _)| *platform == rule.id)
                && rule.matches(&path, &files, &dirs)
            {
                let name = if rule.name.trim().is_empty() {
                    &rule.id
                } else {
                    &rule.name
                };
                markers.push((rule.id.as_str(), format!("自定义规则 · {name}")));
            }
        }
        let repo = if depth == 0 || path.join(".git").exists() || !markers.is_empty() {
            repository(&path)
        } else {
            None
        };
        if let Some(info) = &repo {
            repos.insert(info.root.clone(), info.clone());
        } else if path.join(".git").exists() {
            scan.warnings
                .push(format!("无法读取 Git 仓库「{}」", path.display()));
        }
        for (platform, evidence) in markers {
            let mut binding = Binding {
                platform: platform.into(),
                directory: path.clone(),
                ..Binding::default()
            };
            binding.locate(repo.as_ref());
            binding.base_branch = binding.branch.clone();
            binding.target_branch = binding.branch.clone();
            scan.candidates.push(Candidate { binding, evidence });
        }
        for child in children {
            if child
                .extension()
                .is_some_and(|e| e == "xcworkspace" || e == "xcodeproj")
            {
                continue;
            }
            if depth >= 12 {
                scan.incomplete = true;
                if !scan.warnings.iter().any(|w| w.starts_with("扫描深度")) {
                    scan.warnings
                        .push("扫描深度达到上限，可指定更深的目录".into());
                }
                continue;
            }
            if rules.is_empty()
                && matches!(
                    child.file_name().and_then(|n| n.to_str()),
                    Some("src" | "lib" | "res")
                )
                && (files.contains("pubspec.yaml")
                    || files.contains("build.gradle")
                    || files.contains("build.gradle.kts")
                    || files.contains("oh-package.json5"))
                && !child.join(".git").exists()
            {
                continue;
            }
            pending.push_back((child, depth + 1));
        }
    }
    // Collapse Android submodules, Harmony modules and nested Flutter packages
    // into their outer application, but retain independent nested repositories.
    scan.candidates
        .sort_by(|a, b| a.binding.directory.cmp(&b.binding.directory));
    let mut roots: Vec<Binding> = Vec::new();
    scan.candidates.retain(|item| {
        let binding = &item.binding;
        if roots.iter().any(|root| {
            root.platform == binding.platform
                && root.repository == binding.repository
                && binding.directory.starts_with(&root.directory)
                && match binding.platform.as_str() {
                    "android" => {
                        !binding.directory.join("settings.gradle").exists()
                            && !binding.directory.join("settings.gradle.kts").exists()
                    }
                    "ohos" => !binding.directory.join("AppScope").is_dir(),
                    "shared" => !binding.directory.join("lib/main.dart").is_file(),
                    _ => false,
                }
        }) {
            return false;
        }
        roots.push(binding.clone());
        true
    });
    scan.repositories = repos.into_values().collect();
    Ok(scan)
}
