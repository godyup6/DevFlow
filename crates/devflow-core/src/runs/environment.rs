use super::{Ownership, dispatch, event};
use crate::{Error, Result, Store, groups::Binding};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
};
use uuid::Uuid;

pub(super) const WORKTREE_RESERVE_MB: u32 = 2048;

fn probe(dir: &Path) -> std::io::Result<()> {
    let path = dir.join(format!(".devflow-check-{}", Uuid::new_v4()));
    let mut file = fs::File::create_new(&path)?;
    let written = file.write_all(b"devflow");
    drop(file);
    fs::remove_file(path)?;
    written
}

// A lockfile opts the binding into package-cache reuse. Never invoke the
// configured tools to discover versions, or share installed dependency trees.
fn cache_key(binding: &Binding, original: &Value, tools: &Value, group: &Value) -> Result<String> {
    let root = binding.repository.as_ref().unwrap_or(&binding.directory);
    let path = root.join(&binding.lock_file);
    if !path.is_file() || devflow_host::canonicalize(&path)? != path {
        return Err(Error::invalid(format!(
            "锁文件缺失或重定向 · {}",
            path.display()
        )));
    }
    let mut hash = Sha256::new();
    hash.update(serde_json::to_vec(&json!([
        group,
        original["repository"],
        original["directory"],
        std::env::consts::OS,
        std::env::consts::ARCH,
        binding.toolchain,
        tools,
        binding.lock_file
    ]))?);
    let mut file = fs::File::open(path)?;
    let mut buf = [0; 65536];
    loop {
        let len = file.read(&mut buf)?;
        if len == 0 {
            break;
        }
        hash.update(&buf[..len]);
    }
    use std::fmt::Write as _;
    let mut key = String::with_capacity(64);
    for byte in hash.finalize() {
        write!(key, "{byte:02x}").unwrap();
    }
    Ok(key)
}

fn inspect(row: &Value, original: &Value, item: &Value) -> Result<Value> {
    let mut fields = item.clone();
    fields.as_object_mut().ok_or(Error::Stale)?.remove("role");
    let binding: Binding = serde_json::from_value(fields)?;
    let dir = &binding.directory;
    if !dir.is_dir() || devflow_host::canonicalize(dir)? != *dir {
        return Err(Error::invalid(format!(
            "工程目录不可用或已重定向 · {}",
            dir.display()
        )));
    }
    let writable = row["input"]["gitManaged"] == true || row["phase"] != "verify";
    if writable {
        probe(dir)
            .map_err(|err| Error::invalid(format!("无法写入或清理 {} · {err}", dir.display())))?;
    }
    let free_mb = devflow_host::available_bytes(dir)? / (1024 * 1024);
    let default_mb = if row["input"]["gitManaged"] == true {
        WORKTREE_RESERVE_MB
    } else {
        1
    };
    let minimum = binding.min_free_mb.unwrap_or(default_mb).max(1);
    if free_mb < u64::from(minimum) {
        return Err(Error::invalid(format!(
            "磁盘空间不足 · {} 剩余 {free_mb} MiB，需要 {minimum} MiB",
            dir.display()
        )));
    }
    let mut tools = json!({});
    for name in &binding.required_tools {
        let path = devflow_host::tool_path(name)
            .ok_or_else(|| Error::invalid(format!("执行环境缺少工具 {name}，请检查 PATH")))?;
        let meta = path.metadata()?;
        let modified = meta
            .modified()?
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        tools[name] =
            json!({"path":path,"size":meta.len(),"modified":modified.as_nanos().to_string()});
    }
    let missing: Vec<_> = binding
        .dependency_paths
        .iter()
        .filter(|path| !dir.join(path).exists())
        .collect();
    let mut report = json!({"directory":dir, "writeChecked":writable, "freeMb":free_mb, "tools":tools,
        "missingDependencies":missing,"preparation":binding.preparation,"toolchain":binding.toolchain});
    if !binding.lock_file.is_empty() {
        match cache_key(&binding, original, &tools, &row["input"]["groupId"]) {
            Ok(key) => report["cacheKey"] = json!(key),
            Err(err) => report["cacheWarning"] = json!(err.to_string()),
        }
    }
    Ok(report)
}

impl Store {
    pub(super) fn lease_environment(&mut self, row: &Value, owner: &Ownership) -> Result<Value> {
        let run = row["run"].as_str().ok_or(Error::Stale)?;
        let previous = |db: &rusqlite::Connection| -> Result<Option<Value>> {
            let data: Option<String> = db.query_row(
                "SELECT detail FROM run_events WHERE run=? AND attempt=? AND kind='environment' LIMIT 1",
                params![run, owner.attempt],
                |r| r.get(0),
            ).optional()?;
            data.map(|raw| serde_json::from_str(&raw).map_err(Error::from))
                .transpose()
        };
        if let Some(value) = previous(&self.0)? {
            return Ok(value);
        }
        let report = self.check_environment(row)?;
        if report.is_empty() {
            return Ok(json!([]));
        }
        let value = json!(report);
        let tx = self
            .0
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if !dispatch::owns_run(&tx, run, owner)? {
            return Err(Error::LostLease);
        }
        if let Some(value) = previous(&tx)? {
            return Ok(value);
        }
        event(&tx, run, "environment", &value)?;
        tx.commit()?;
        Ok(value)
    }

    pub fn check_environment(&self, row: &Value) -> Result<Vec<Value>> {
        let original = &row["input"]["context"]["development"]["bindings"];
        let actual = if row["input"]["gitManaged"] == true {
            if row["workspace"]["attempt"] != row["attempt"] || !row["attempt"].is_string() {
                return Err(Error::invalid("请先准备当前租约的隔离工作区"));
            }
            &row["workspace"]["bindings"]
        } else {
            original
        };
        let mut results = Vec::new();
        for (i, item) in actual.as_array().into_iter().flatten().enumerate() {
            if matches!(item["role"].as_str(), Some("开发" | "公共")) {
                results.push(inspect(row, &original[i], item)?);
            }
        }
        Ok(results)
    }
}
