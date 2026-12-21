use super::*;
use bo_storage::backup::{self, preferences};

pub fn export(dir: &Path, req: &Value) -> Reply {
    if req["include_plugin_settings"] != true {
        return backup::command(dir, req);
    }
    let catalog = bo_plugin::command(dir, &json!({"op":"plugin_list"}))?;
    let mut rows = Vec::new();
    for item in catalog["plugins"].as_array().ok_or("插件列表不可用")? {
        if item["settings"].as_object().is_none_or(|v| v.is_empty()) {
            continue;
        }
        rows.push(json!({"id":item["id"],"sha256":item["sha256"],"settings":item["settings"]}));
    }
    backup::export_with_preferences(dir, &rows)
}

pub fn decide(dir: &Path, req: &Value) -> Reply {
    if req["confirm"] != true {
        return Err("请确认插件设置变更".into());
    }
    let id = field(req, "id")?;
    let hash = field(req, "sha256")?;
    let pending = preferences::pending(dir)?;
    let entry = pending
        .as_array()
        .and_then(|v| {
            v.iter()
                .find(|row| row["id"] == id && row["sha256"] == hash)
        })
        .ok_or("待恢复设置已变更，请刷新")?;
    if req["op"] == "backup_apply_settings" {
        if req["settings"] != entry["settings"] {
            return Err("待恢复内容已变更，请重新确认".into());
        }
        bo_plugin::command(
            dir,
            &json!({"op":"plugin_configure","id":id,"expected_sha256":hash,"settings":entry["settings"]}),
        )?;
    }
    preferences::dismiss(dir, id, hash)
}
