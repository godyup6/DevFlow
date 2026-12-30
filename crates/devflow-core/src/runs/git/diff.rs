use super::repo::{bytes, git};
use crate::{Error, Result};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

fn range(spec: &str) -> Option<String> {
    let (first, count) = spec.get(1..)?.split_once(',').unwrap_or((&spec[1..], "1"));
    let start: usize = first.parse().ok()?;
    match count.parse::<usize>().ok()? {
        0 => None,
        1 => Some(start.to_string()),
        len => Some(format!("{start}-{}", start + len - 1)),
    }
}

pub(super) fn patch(repo: &Path, old: &str, new: &str) -> Result<Vec<u8>> {
    bytes(
        repo,
        &[
            "diff",
            "--no-color",
            "--no-textconv",
            "--no-ext-diff",
            "--binary",
            "--full-index",
            "-M",
            old,
            new,
            "--",
        ],
    )
}

pub(super) fn blob_diff(repo: &Path, before: &str, after: &str) -> Result<Vec<u8>> {
    bytes(
        repo,
        &[
            "diff",
            "--no-color",
            "--no-textconv",
            "--no-ext-diff",
            "-U0",
            before,
            after,
        ],
    )
}

pub(super) fn files(repo: &Path, old: &str, new: &str, allowed: &[PathBuf]) -> Result<Vec<Value>> {
    if old == new {
        return Ok(Vec::new());
    }
    // --raw -z keeps tabs, spaces, newlines and both names of a rename intact.
    let raw = bytes(
        repo,
        &[
            "diff",
            "--raw",
            "--no-abbrev",
            "--no-ext-diff",
            "-z",
            "-M",
            old,
            new,
            "--",
        ],
    )?;
    let raw = std::str::from_utf8(&raw).map_err(|_| Error::invalid("Git 文件名需要使用 UTF-8"))?;
    let mut fields = raw.split_terminator('\0');
    let empty = git(repo, &["hash-object", "-w", "--stdin"])?;
    let blob = |id: &str| {
        if id.bytes().all(|c| c == b'0') {
            empty.clone()
        } else {
            id.to_owned()
        }
    };
    let mut files = Vec::new();
    while let Some(meta) = fields.next() {
        let parts: Vec<_> = meta.split_whitespace().collect();
        let [old_mode, new_mode, old_id, new_id, status] = parts.as_slice() else {
            return Err(Error::Stale);
        };
        let kind = match status.as_bytes()[0] {
            b'M' => "modified",
            b'A' => "added",
            b'D' => "deleted",
            b'R' => "renamed",
            b'T' => "typeChanged",
            _ => return Err(Error::invalid("无法识别 Git 变更类型")),
        };
        let old_path = fields.next().ok_or(Error::Stale)?;
        let path = if kind == "renamed" {
            fields.next().ok_or(Error::Stale)?
        } else {
            old_path
        };
        for name in [old_path, path] {
            if !allowed
                .iter()
                .any(|scope| Path::new(name).starts_with(scope))
            {
                return Err(Error::invalid(format!(
                    "文件「{name}」超出开发或公共工程范围，请核对隔离目录"
                )));
            }
        }
        if *old_mode == ":160000" || *new_mode == "160000" {
            return Err(Error::invalid("请将子模块作为独立工程绑定后提交"));
        }
        let before = blob(old_id);
        let after = blob(new_id);
        let mut file =
            json!({"path":path,"kind":kind,"repository":repo,"before":before,"after":after});
        if *old_mode == ":120000" || *new_mode == "120000" {
            file["symlink"] = json!(true)
        }
        if old_path != path {
            file["oldPath"] = json!(old_path)
        }
        if before != after {
            let diff = blob_diff(repo, &before, &after)?;
            let mut previous = Vec::new();
            let mut current = Vec::new();
            for line in String::from_utf8_lossy(&diff).lines() {
                if line.starts_with("Binary files ") {
                    file["binary"] = json!(true)
                }
                if let Some(header) = line.strip_prefix("@@ ") {
                    let mut specs = header.split_whitespace();
                    previous.extend(specs.next().and_then(range));
                    current.extend(specs.next().and_then(range));
                }
            }
            if !previous.is_empty() {
                file["oldLines"] = json!(previous.join(","))
            }
            if !current.is_empty() {
                file["lines"] = json!(current.join(","))
            }
        }
        files.push(file);
    }
    Ok(files)
}
