use std::{fs, path::Path};

use rusqlite::{Connection, OpenFlags, OptionalExtension, types::Value};

use crate::{Error, Result};

/// Only inspect the old DevFlow bundle's storage. Never open a WebKit store
/// for writing, even if the previous app was left running during migration.
pub fn prototype() -> Result<Option<String>> {
    let root = devflow_host::prototype_directory()?;
    if !root.try_exists()? {
        return Ok(None);
    }
    let mut project = None;
    for top in fs::read_dir(root)? {
        let entry = top?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        for origin in fs::read_dir(entry.path())? {
            let origin = origin?;
            if !origin.file_type()?.is_dir() {
                continue;
            }
            let path = origin.path().join("LocalStorage/localstorage.sqlite3");
            if !path.try_exists()? {
                continue;
            }
            if let Some(document) = read_webkit(&path)? {
                if project.is_some() {
                    return Err(Error::invalid(
                        "发现多份旧工程，请通过 CLI 指定要导入的备份",
                    ));
                }
                project = Some(document);
            }
        }
    }
    Ok(project)
}

fn read_webkit(path: &Path) -> Result<Option<String>> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let value: Option<Value> = db
        .query_row(
            "SELECT value FROM ItemTable WHERE key = ?",
            ["devflow.mac.prototype.v1"],
            |row| row.get(0),
        )
        .optional()?;
    match value {
        None => Ok(None),
        Some(Value::Text(text)) => Ok(Some(text)),
        Some(Value::Blob(bytes)) if bytes.len().is_multiple_of(2) => {
            let units = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| u16::from_le_bytes(*b))
                .collect::<Vec<_>>();
            String::from_utf16(&units)
                .map(Some)
                .map_err(|_| Error::invalid("旧版存档编码无效"))
        }
        _ => Err(Error::invalid("无法识别旧版存档")),
    }
}
