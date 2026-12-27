use crate::vault::Failure;
use bo_session::{bilibili, publisher, qzone};
use bo_storage::chat::{self, PublishOutcome};
use serde_json::{Value, json};
use std::{
    env,
    path::{Path, PathBuf},
};

fn setting(name: &str) -> Option<String> {
    env::var(name).ok().filter(|value| !value.is_empty())
}

fn account(name: &str) -> Option<String> {
    let value = setting(name)?;
    let id = value.parse::<u64>().ok()?;
    (id > 0 && id.to_string() == value).then_some(value)
}

pub fn options(local: bool) -> Value {
    if !local {
        return json!({});
    }
    let qq = setting("ORCA_NAPCAT_URL")
        .zip(setting("ORCA_NAPCAT_TOKEN"))
        .and_then(|_| account("ORCA_NAPCAT_ACCOUNT"));
    let bili = setting("ORCA_BILI_COOKIE").and_then(|_| account("ORCA_BILI_ACCOUNT"));
    json!({"qzone_reply":qq,"bili_comment":bili,
        "qzone_diary": external("qzone_diary").map(|(_, account)| account),
        "heybox_post": external("heybox_post").map(|(_, account)| account)})
}

fn external(kind: &str) -> Option<(PathBuf, String)> {
    let (path_key, account_key) = match kind {
        "qzone_diary" => ("ORCA_QZONE_DIARY_ADAPTER", "ORCA_QZONE_DIARY_ACCOUNT"),
        "heybox_post" => ("ORCA_HEYBOX_POST_ADAPTER", "ORCA_HEYBOX_POST_ACCOUNT"),
        _ => return None,
    };
    let path = PathBuf::from(env::var_os(path_key)?);
    let account = setting(account_key)?;
    (publisher::valid_path(&path)
        && account.len() <= 128
        && !account.trim().is_empty()
        && !account.chars().any(char::is_control))
    .then_some((path, account))
}

pub fn run(
    dir: &Path,
    sid: &str,
    id: &str,
    version: i64,
    reviewed: Option<i64>,
    account: &str,
) -> Result<Value, Failure> {
    let rows = chat::command(dir, &json!({"op":"community_drafts","session_id":sid}))
        .map_err(|_| "无法读取社区草稿")?;
    let row = rows
        .as_array()
        .and_then(|items| items.iter().find(|item| item["id"] == id))
        .ok_or("当前会话没有此草稿")?;
    let kind = row["kind"].as_str().ok_or("草稿类型无效")?;
    if options(true)[kind].as_str() != Some(account) {
        return Err("发布账号未配置或已变化，请刷新草稿");
    }
    let target = row["target"].as_str();
    let dispatch = match kind {
        "qzone_reply" => {
            let url = setting("ORCA_NAPCAT_URL").ok_or("未配置本机 NapCat")?;
            let target =
                qzone::Target::parse(Some(kind), target).map_err(|_| "QQ 空间目标链接无效")?;
            Dispatcher::Qzone(
                qzone::Publisher::connect(&url, account, target)
                    .map_err(|_| "请检查 NapCat 发布配置")?,
            )
        }
        "bili_comment" => {
            let uid = account.parse::<u64>().map_err(|_| "B 站账号无效")?;
            Dispatcher::Bili(
                bilibili::Publisher::connect(uid, Some(kind), target)
                    .map_err(|_| "请检查 B 站发布配置和视频链接")?,
            )
        }
        "qzone_diary" | "heybox_post" => {
            let (path, _) = external(kind)
                .filter(|(_, expected)| expected == account)
                .ok_or("发布适配器或账号未配置")?;
            Dispatcher::External(path)
        }
        _ => return Err("该草稿类型不支持直接发布"),
    };
    let runtime = tokio::runtime::Handle::current();
    let result = chat::publish_confirmed(
        dir,
        sid,
        id,
        version,
        reviewed,
        |kind, target, body, topic| match dispatch {
            Dispatcher::Qzone(adapter) => runtime.block_on(adapter.send(kind, target, body)),
            Dispatcher::Bili(adapter) => runtime.block_on(adapter.send(kind, target, body)),
            Dispatcher::External(path) => {
                publisher::send(&path, id, version, kind, target, body, topic, Some(account))
            }
        },
    )
    .map_err(|_| "无法提交此版本，请刷新并核对草稿状态、数字与依据")?;
    Ok(match result {
        PublishOutcome::Confirmed(key) => json!({"state":"reported","platform_receipt":key}),
        PublishOutcome::Rejected => json!({"state":"draft"}),
        PublishOutcome::Unknown => json!({"state":"unknown"}),
    })
}

enum Dispatcher {
    Qzone(qzone::Publisher),
    Bili(bilibili::Publisher),
    External(PathBuf),
}
