use std::{
    fs,
    io::{self, Error},
    path::Path,
};

use devflow_core::code::{CodeLink, EXTENSIONS};
use serde::Deserialize;
use serde_json::{Value, json};

fn details(link: &CodeLink) -> io::Result<Value> {
    let mut result = link.reference();
    result["source"] = json!(link.source());
    result["archive"] = json!(link.archive());
    let original = link.resolve(false).ok();
    let copy = link.resolve(true).ok();
    let external = original.as_deref().is_some_and(|path| {
        CodeLink::read_source(path).is_ok_and(|text| CodeLink::external_open_allowed(path, &text))
    });
    result["internalPreview"] = json!(!external);
    #[cfg(target_os = "macos")]
    if external
        && let Some(app) = original
            .as_deref()
            .and_then(crate::macos::default_application)
    {
        result["app"] = json!(app);
    }
    if original.is_none() {
        result["missing"] = json!("current");
    }
    if let Some(path) = copy {
        if let Ok(content) = CodeLink::read_source(&path) {
            result["content"] = json!(content);
        }
        if let (Ok(label), Ok(patch)) = (
            fs::read_to_string(link.folder().join("base.txt")),
            fs::read_to_string(link.folder().join("changes.diff")),
        ) {
            result["base"] = json!(label);
            result["patch"] = json!(patch);
        }
    } else {
        result["missingSnapshot"] = json!("snapshot");
    }
    Ok(result)
}

fn open(path: &Path, reveal: bool) -> io::Result<Value> {
    if let Err(error) = devflow_host::open_file(path, reveal) {
        if !reveal {
            let _ = devflow_host::open_file(path, true);
        }
        return Err(error);
    }
    Ok(json!(true))
}

#[derive(Deserialize)]
pub struct Request {
    action: String,
    id: Option<String>,
    kind: Option<String>,
}

impl Request {
    fn perform(&self, root: &Path) -> io::Result<Value> {
        let link = CodeLink::load(root, self.id.as_deref().unwrap_or_default())?;
        match self.action.as_str() {
            "details" => details(&link),
            "refresh" => {
                let source = link.resolve(false)?;
                let previous = link.resolve(true)?;
                if CodeLink::read_source(&source)? == CodeLink::read_source(&previous)? {
                    return Ok(Value::Null);
                }
                Ok(CodeLink::create(root, &source, Some(&previous))?.reference())
            }
            "open" | "reveal" => {
                let path = link.resolve(self.kind.as_deref() == Some("snapshot"))?;
                let reveal = self.action == "reveal";
                if !reveal {
                    let content = CodeLink::read_source(&path)?;
                    if !CodeLink::external_open_allowed(&path, &content) {
                        return Ok(json!({"content":content}));
                    }
                }
                open(&path, reveal)
            }
            _ => Err(Error::other("未知代码操作")),
        }
    }
}

#[tauri::command]
pub async fn code_link(
    db: tauri::State<'_, super::Database>,
    request: Request,
) -> Result<Value, String> {
    if request.action == "extensions" {
        return Ok(json!(EXTENSIONS));
    }
    let root = db
        .with(|store| Ok(store.database_path()?.with_file_name("CodeLinks")))
        .map_err(|error| error.message)?;
    if request.action == "bind" {
        let file = rfd::AsyncFileDialog::new()
            .set_title(super::diagnostic("关联关键代码".into()))
            .pick_file()
            .await;
        let Some(file) = file else {
            return Ok(Value::Null);
        };
        return CodeLink::create(&root, file.path(), None)
            .map(|link| link.reference())
            .map_err(|e| super::diagnostic(e.to_string()));
    }
    request
        .perform(&root)
        .map_err(|e| super::diagnostic(e.to_string()))
}
