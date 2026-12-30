use crate::{Error, Result, Store};
use rusqlite::{Transaction, params};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    io::Read,
    path::{Path, PathBuf},
};
use uuid::Uuid;

const FILE_LIMIT: usize = 12 * 1024 * 1024;
const TOTAL_LIMIT: usize = 32 * 1024 * 1024;

// Desktop, listener and CLI may have different TMPDIR values.
pub(super) fn directory(attempt: &str) -> Result<PathBuf> {
    let id = Uuid::parse_str(attempt).map_err(|_| Error::LostLease)?;
    Ok(devflow_host::artifact_root()?.join(format!("devflow-{id}")))
}

fn media(bytes: &[u8]) -> Result<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        && bytes.get(12..16) == Some(b"IHDR")
        && bytes.len() > 45
        && bytes.ends_with(b"IEND\xae\x42\x60\x82")
    {
        Ok("image/png")
    } else if bytes.starts_with(b"\xff\xd8\xff") && bytes.len() > 20 && bytes.ends_with(b"\xff\xd9")
    {
        Ok("image/jpeg")
    } else if bytes.starts_with(b"RIFF") && bytes.len() > 20 && bytes.get(8..15) == Some(b"WEBPVP8")
    {
        Ok("image/webp")
    } else if std::str::from_utf8(bytes).is_ok_and(|s| !s.trim().is_empty() && !s.contains('\0')) {
        Ok("text/plain")
    } else {
        Err(Error::invalid(
            "请提供 PNG、JPEG、WebP 截图或非空 UTF-8 日志及报告",
        ))
    }
}

pub(super) struct Attachment {
    info: Value,
    bytes: Vec<u8>,
}

impl Attachment {
    pub(super) fn save(&self, tx: &Transaction, run: &str, generation: u64) -> Result<()> {
        tx.execute(
            "INSERT INTO run_artifacts(id,run,generation,name,mime,content) VALUES(?,?,?,?,?,?)",
            params![
                self.info["id"].as_str(),
                run,
                generation,
                self.info["name"].as_str(),
                self.info["mime"].as_str(),
                self.bytes
            ],
        )?;
        Ok(())
    }
}

pub(super) fn collect(row: &Value, report: &mut Value) -> Result<Vec<Attachment>> {
    let mut items = Vec::new();
    let mut names = HashSet::new();
    let mut total = 0;
    let Some(checks) = report.get_mut("checks").and_then(Value::as_array_mut) else {
        return Ok(items);
    };
    for (index, check) in checks.iter_mut().enumerate() {
        let field = format!(
            "checks[{index}].files「{}」",
            check["name"].as_str().unwrap_or_default()
        );
        let Some(files) = check.get_mut("files") else {
            continue;
        };
        for value in files
            .as_array_mut()
            .ok_or_else(|| Error::invalid(format!("{field} 应为文件名数组")))?
        {
            let name = value
                .as_str()
                .ok_or_else(|| Error::invalid(format!("{field} 请填写验收附件文件名")))?;
            if name.len() > 255 || !devflow_host::valid_filename(name) {
                return Err(Error::invalid(format!(
                    "{field} 只允许 artifactDir 内的单个文件名"
                )));
            }
            if !names.insert(name.to_string()) {
                let prior = items
                    .iter()
                    .find(|f: &&Attachment| f.info["name"] == name)
                    .ok_or(Error::Stale)?;
                *value = prior.info.clone();
                continue;
            }
            if names.len() > 32 {
                return Err(Error::invalid("每次提交最多 32 个附件"));
            }
            let dir = Path::new(row["artifactDir"].as_str().ok_or(Error::Stale)?);
            if devflow_host::canonicalize(dir)? != dir {
                return Err(Error::invalid("附件目录已被重定向"));
            }
            let file = devflow_host::open_attachment(&dir.join(name))
                .map_err(|e| Error::invalid(format!("{field} 无法读取验收附件 {name}，{e}")))?;
            let mut bytes = Vec::new();
            file.take(FILE_LIMIT as u64 + 1).read_to_end(&mut bytes)?;
            total += bytes.len();
            if bytes.len() > FILE_LIMIT || total > TOTAL_LIMIT {
                return Err(Error::invalid(
                    "单份附件上限 12 MiB，每次提交合计上限 32 MiB",
                ));
            }
            let mime = media(&bytes).map_err(|e| Error::invalid(format!("{field} {name}，{e}")))?;
            let info =
                json!({"id":Uuid::new_v4().to_string(),"name":name,"mime":mime,"size":bytes.len()});
            *value = info.clone();
            items.push(Attachment { info, bytes });
        }
    }
    Ok(items)
}

impl Store {
    pub fn prepare_artifacts(&self, row: &Value) -> Result<()> {
        let Some(dir) = row["artifactDir"].as_str() else {
            return Ok(());
        };
        let path = directory(row["attempt"].as_str().ok_or(Error::LostLease)?)?;
        if path != Path::new(dir) {
            return Err(Error::Stale);
        }
        if let Err(error) = devflow_host::create_private_dir(&path)
            && (error.kind() != std::io::ErrorKind::AlreadyExists
                || !path.is_dir()
                || devflow_host::canonicalize(&path)? != path)
        {
            return Err(error.into());
        }
        Ok(())
    }

    pub fn artifact(&self, run: &str, id: &str) -> Result<(String, Vec<u8>)> {
        self.run(run)?;
        Ok(self.0.query_row(
            "SELECT mime,content FROM run_artifacts WHERE id=? AND run=?",
            params![id, run],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?)
    }
}
