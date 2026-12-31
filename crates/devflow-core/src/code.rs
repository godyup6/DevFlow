use std::{
    fs,
    io::{self, Error, Read},
    path::{Path, PathBuf},
    process::Output,
};

use serde_json::{Value, json};
use uuid::Uuid;

pub(crate) const MAX_SOURCE_BYTES: u64 = 8 * 1024 * 1024;

// Only used to decide whether a validated text file can open in an external app.
pub const EXTENSIONS: &[&str] = &[
    "kt", "kts", "java", "swift", "h", "m", "mm", "ets", "ts", "tsx", "js", "jsx", "cpp", "c",
    "cc", "hpp", "rs", "dart", "py", "go", "json", "json5", "xml", "gradle", "toml", "yaml", "yml",
    "plist", "strings", "proto", "css", "txt", "md", "html", "htm", "vue", "svelte", "astro",
    "scss", "sass", "less", "mjs", "cjs", "mts", "cts", "sql", "graphql", "gql", "prisma", "cs",
    "fs", "rb", "php", "scala", "groovy", "lua", "r", "ex", "exs", "erl", "hs", "zig", "clj", "sh",
    "zsh", "bash", "ps1", "mod", "sum", "ini", "cfg",
];

pub struct CodeLink {
    folder: PathBuf,
    source: PathBuf,
}

impl CodeLink {
    fn path(&self, part: &str) -> PathBuf {
        self.folder
            .join(part)
            .join(self.source.file_name().unwrap())
    }

    pub(crate) fn validate(source: &Path) -> io::Result<()> {
        if !source.is_absolute()
            || source.to_str().is_none()
            || !source
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(devflow_host::valid_filename)
            || source
                .components()
                .any(|part| part == std::path::Component::ParentDir)
        {
            return Err(Error::other("源文件路径无效"));
        }
        Ok(())
    }

    pub(crate) fn text(bytes: Vec<u8>) -> io::Result<String> {
        if bytes.len() as u64 > MAX_SOURCE_BYTES {
            return Err(Error::other("文本文件超过 8 MiB"));
        }
        if bytes
            .iter()
            .any(|b| b.is_ascii_control() && !matches!(b, b'\n' | b'\r' | b'\t' | 12))
        {
            return Err(Error::other("文件含二进制或异常控制字符"));
        }
        String::from_utf8(bytes).map_err(|_| Error::other("仅支持 UTF-8 文本文件"))
    }

    pub fn read_source(path: &Path) -> io::Result<String> {
        Self::validate(path)?;
        let file = devflow_host::open_source(path)?;
        if file.metadata()?.len() > MAX_SOURCE_BYTES {
            return Err(Error::other("文本文件超过 8 MiB"));
        }
        let mut bytes = Vec::new();
        file.take(MAX_SOURCE_BYTES + 1).read_to_end(&mut bytes)?;
        Self::text(bytes)
    }

    pub fn external_open_allowed(path: &Path, text: &str) -> bool {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if !path
                .metadata()
                .is_ok_and(|m| m.permissions().mode() & 0o111 == 0)
            {
                return false;
            }
        }
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        EXTENSIONS.contains(&ext.as_str())
            && !matches!(
                ext.as_str(),
                "sh" | "zsh"
                    | "bash"
                    | "ps1"
                    | "py"
                    | "rb"
                    | "js"
                    | "mjs"
                    | "cjs"
                    | "kts"
                    | "html"
                    | "htm"
                    | "php"
                    | "lua"
                    | "exs"
            )
            && !text.trim_start_matches('\u{feff}').starts_with("#!")
    }

    pub fn create(root: &Path, source: &Path, previous: Option<&Path>) -> io::Result<Self> {
        if !source.symlink_metadata()?.is_file() {
            return Err(Error::other("请选择普通文本文件"));
        }
        let source = devflow_host::canonicalize(source)?;
        let content = Self::read_source(&source)?;
        Self::create_from_text(root, source, previous, &content)
    }

    pub(crate) fn create_from_text(
        root: &Path,
        source: PathBuf,
        previous: Option<&Path>,
        content: &str,
    ) -> io::Result<Self> {
        fs::create_dir_all(root)?;
        let folder = root.join(Uuid::new_v4().to_string().to_uppercase());
        devflow_host::create_private_dir(&folder)?;
        let link = Self { folder, source };
        if let Err(error) = link
            .write_links(content.as_bytes())
            .and_then(|_| link.record_diff(previous))
        {
            let _ = fs::remove_dir_all(&link.folder);
            return Err(error);
        }
        Ok(link)
    }

    pub(crate) fn from_git(
        root: &Path,
        source: &Path,
        content: &[u8],
        diff: &[u8],
        label: &str,
    ) -> io::Result<Self> {
        Self::validate(source)?;
        fs::create_dir_all(root)?;
        let link = Self {
            folder: root.join(Uuid::new_v4().to_string().to_uppercase()),
            source: source.to_path_buf(),
        };
        devflow_host::create_private_dir(&link.folder)?;
        let save = || -> io::Result<()> {
            link.write_links(content)?;
            fs::write(link.folder.join("changes.diff"), diff)?;
            fs::write(link.folder.join("base.txt"), label)
        };
        if let Err(error) = save() {
            let _ = fs::remove_dir_all(&link.folder);
            return Err(error);
        }
        Ok(link)
    }

    fn write_links(&self, content: &[u8]) -> io::Result<()> {
        for part in ["Archive", "Snapshot", "Current"] {
            fs::create_dir(self.folder.join(part))?;
        }
        let archive = self.path("Archive");
        fs::write(&archive, content)?;
        devflow_host::make_readonly(&archive)?;
        if !devflow_host::link_files(
            &self.source,
            &self.path("Current"),
            &archive,
            &self.path("Snapshot"),
        )? {
            fs::write(self.folder.join("direct"), [])?;
        }
        fs::write(
            self.folder.join("source.txt"),
            self.source.as_os_str().as_encoded_bytes(),
        )?;
        Ok(())
    }

    pub fn load(root: &Path, id: &str) -> io::Result<Self> {
        let uuid = Uuid::parse_str(id).map_err(|_| Error::other("代码关联标识无效"))?;
        let folder = root.join(uuid.to_string().to_uppercase());
        let source = PathBuf::from(
            fs::read_to_string(folder.join("source.txt"))
                .map_err(|_| Error::other("本机找不到这份关联，请重新选择代码文件"))?,
        );
        Self::validate(&source)?;
        Ok(Self { folder, source })
    }

    fn direct(&self) -> bool {
        self.folder.join("direct").is_file()
            && self
                .path("Current")
                .symlink_metadata()
                .is_err_and(|err| err.kind() == io::ErrorKind::NotFound)
            && self
                .path("Snapshot")
                .symlink_metadata()
                .is_err_and(|err| err.kind() == io::ErrorKind::NotFound)
    }

    pub fn resolve(&self, snapshot: bool) -> io::Result<PathBuf> {
        let (part, expected) = if snapshot {
            ("Snapshot", self.path("Archive"))
        } else {
            ("Current", self.source.clone())
        };
        if !expected.symlink_metadata()?.is_file() {
            return Err(Error::other("关联路径需要指向普通文件"));
        }
        if self.direct() {
            return Ok(expected);
        }
        let target = fs::read_link(self.path(part))?;
        if !target.is_absolute()
            || devflow_host::canonicalize(target)? != devflow_host::canonicalize(&expected)?
        {
            return Err(Error::other("软链接已失效，请重新关联文件"));
        }
        Ok(expected)
    }

    pub(crate) fn relocate(&self, target: &Path) -> io::Result<()> {
        Self::validate(target)?;
        if target.file_name() != self.source.file_name()
            || !target.symlink_metadata()?.is_file()
            || devflow_host::canonicalize(target)? != target
            || devflow_host::canonicalize(&self.folder)? != self.folder
        {
            return Err(Error::other("源文件路径无效"));
        }
        let current = self.path("Current");
        let temp = self.folder.join(Uuid::new_v4().to_string());
        let metadata = self.folder.join(Uuid::new_v4().to_string());
        // Publish the path last. An interrupted move still pins the old tree
        // through source.txt and can be retried with the same link ID.
        let result = (|| {
            fs::write(&metadata, target.as_os_str().as_encoded_bytes())?;
            if !self.direct() {
                let existing = fs::read_link(&current)?;
                if (existing != self.source && existing != target)
                    || devflow_host::canonicalize(self.folder.join("Current"))?
                        != self.folder.join("Current")
                {
                    return Err(Error::other("软链接已失效，请重新关联文件"));
                }
                devflow_host::symlink_file(target, &temp)?;
                fs::rename(&temp, current)?;
            }
            fs::rename(&metadata, self.folder.join("source.txt"))
        })();
        if result.is_err() {
            let _ = fs::remove_file(temp);
            let _ = fs::remove_file(metadata);
        }
        result
    }

    fn git(&self, args: &[&str]) -> io::Result<Output> {
        devflow_host::git_command(self.source.parent().unwrap())?
            .args(args)
            .output()
    }

    fn record_diff(&self, previous: Option<&Path>) -> io::Result<()> {
        let baseline = self.folder.join("baseline");
        let (before, label) = if let Some(previous) = previous {
            (previous, "上次快照")
        } else {
            let name = self.source.file_name().unwrap().to_str().unwrap();
            let object = format!("HEAD:./{name}");
            let Ok(size) = self.git(&["cat-file", "-s", &object]) else {
                return Ok(());
            };
            if size.status.success()
                && String::from_utf8_lossy(&size.stdout)
                    .trim()
                    .parse::<u64>()
                    .is_ok_and(|len| len > MAX_SOURCE_BYTES)
            {
                return Ok(());
            }
            let Ok(head) = self.git(&["cat-file", "blob", &object]) else {
                return Ok(());
            };
            if head.status.success() {
                let Ok(previous) = Self::text(head.stdout) else {
                    return Ok(());
                };
                fs::write(&baseline, previous)?;
                (baseline.as_path(), "关联时的 HEAD")
            } else if self
                .git(&["ls-files", "--stage", "-z", "--", name])
                .is_ok_and(|output| output.status.success() && !output.stdout.is_empty())
            {
                fs::write(&baseline, [])?;
                (baseline.as_path(), "Git 新增文件")
            } else {
                return Ok(());
            }
        };
        let diff = devflow_host::diff_files(before, &self.path("Archive"));
        if previous.is_none() {
            fs::remove_file(baseline)?;
        }
        let diff = match diff {
            Ok(output) => output,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(err),
        };
        if diff.status.success()
            || (diff.status.code() == Some(1)
                && diff
                    .stdout
                    .split(|b| *b == b'\n')
                    .any(|line| line.starts_with(b"@@ ")))
        {
            fs::write(self.folder.join("changes.diff"), diff.stdout)?;
            fs::write(self.folder.join("base.txt"), label)?;
        }
        Ok(())
    }

    pub fn reference(&self) -> Value {
        let direct = self.direct();
        json!({"id":self.folder.file_name().unwrap().to_str(),
            "name":self.source.file_name().unwrap().to_str(),
            "linkKind":if direct { "direct" } else { "symlink" },
            "current":if direct { self.source.clone() } else { self.path("Current") },
            "snapshot":if direct { self.archive() } else { self.path("Snapshot") }})
    }

    pub fn source(&self) -> &Path {
        &self.source
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    pub fn archive(&self) -> PathBuf {
        self.path("Archive")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_detection_is_independent_of_filename_and_external_open_policy() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("links");
        for name in ["Dockerfile", ".gitignore", "任务.ruleset", "run.sh"] {
            let source = dir.path().join(name);
            let body = "\u{feff}首行\n\t第二行\n";
            fs::write(&source, body).unwrap();
            let link = CodeLink::create(&root, &source, None).unwrap();
            assert!(!CodeLink::external_open_allowed(&source, body));
            fs::remove_file(source).unwrap();
            assert_eq!(
                CodeLink::read_source(&link.resolve(true).unwrap()).unwrap(),
                body
            );
        }
        let source = dir.path().join("file.txt");
        for bytes in [b"a\0b".as_slice(), &[0xff], b"\x01"] {
            fs::write(&source, bytes).unwrap();
            assert!(CodeLink::create(&root, &source, None).is_err());
        }
        fs::File::create(&source)
            .unwrap()
            .set_len(MAX_SOURCE_BYTES + 1)
            .unwrap();
        assert!(CodeLink::create(&root, &source, None).is_err());
        assert!(!CodeLink::external_open_allowed(&source, "#!/bin/sh"));
        assert!(CodeLink::external_open_allowed(&source, "plain"));
    }

    #[test]
    fn direct_reference_requires_an_explicit_marker_and_retains_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("panel.ts");
        fs::write(&source, "source").unwrap();
        let root = dir.path().join("CodeLinks");
        let link = CodeLink::create(&root, &source, None).unwrap();
        let id = link.reference()["id"].as_str().unwrap().to_owned();
        if !link.direct() {
            fs::remove_file(link.path("Current")).unwrap();
            fs::remove_file(link.path("Snapshot")).unwrap();
            assert!(link.resolve(false).is_err());
            assert!(link.resolve(true).is_err());
            fs::write(link.folder().join("direct"), []).unwrap();
        }
        let loaded = CodeLink::load(&root, &id).unwrap();
        assert_eq!(loaded.reference()["linkKind"], "direct");
        assert_eq!(loaded.reference()["current"], json!(loaded.source()));
        assert_eq!(loaded.reference()["snapshot"], json!(loaded.archive()));
        assert_eq!(loaded.resolve(false).unwrap(), loaded.source());
        fs::remove_file(source).unwrap();
        assert!(loaded.resolve(false).is_err());
        assert_eq!(
            fs::read_to_string(loaded.resolve(true).unwrap()).unwrap(),
            "source"
        );
    }

    #[test]
    fn links_preserve_snapshot_and_locate_edited_lines() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("CodeLinks");
        let source = dir.path().join("面板.swift");
        fs::write(&source, "header\noriginal\nfooter\n").unwrap();
        let link = CodeLink::create(&root, &source, None).unwrap();
        let id = link.reference()["id"].as_str().unwrap().to_lowercase();
        let loaded = CodeLink::load(&root, &id).unwrap();
        let previous = loaded.resolve(true).unwrap();
        assert!(previous.metadata().unwrap().permissions().readonly());
        fs::write(&source, "header\nupdated\nfooter\n").unwrap();
        assert_eq!(
            fs::read_to_string(loaded.resolve(false).unwrap()).unwrap(),
            "header\nupdated\nfooter\n"
        );
        assert_eq!(
            fs::read_to_string(&previous).unwrap(),
            "header\noriginal\nfooter\n"
        );
        let updated = CodeLink::create(&root, &source, Some(&previous)).unwrap();
        let diff = fs::read_to_string(updated.folder.join("changes.diff")).unwrap();
        assert!(diff.contains("@@ -2 +2 @@"));
        if !updated.direct() {
            fs::remove_file(updated.path("Snapshot")).unwrap();
            devflow_host::symlink_file(&source, updated.path("Snapshot")).unwrap();
            assert!(updated.resolve(true).is_err());
        }
        fs::remove_file(source).unwrap();
        assert!(loaded.resolve(false).is_err());
        assert!(loaded.resolve(true).is_ok());
    }
}
