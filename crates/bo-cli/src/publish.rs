use bo_session::qzone as napcat;
use bo_session::{bilibili, publisher};
use bo_storage::chat::{self, PublishOutcome};
use serde_json::json;
use std::{io, path::PathBuf};

#[derive(clap::Args)]
pub struct CommentsArgs {
    /// QQ 空间说说详情链接
    #[arg(long)]
    target: String,
    /// 本机 NapCat HTTP 地址
    #[arg(long)]
    napcat: String,
    /// 预期登录的 QQ 账号
    #[arg(long)]
    qq_account: String,
    /// NapCat 的评论偏移量
    #[arg(long, default_value_t = 0)]
    offset: u32,
}

pub fn comments(args: CommentsArgs) -> io::Result<()> {
    let target = napcat::Target::parse(Some("qzone_reply"), Some(&args.target))?;
    let client = napcat::Publisher::connect(&args.napcat, &args.qq_account, target)?;
    println!(
        "{:#}",
        tokio::runtime::Handle::current().block_on(client.comments(args.offset))?
    );
    Ok(())
}

#[derive(clap::Args)]
pub struct Args {
    #[arg(long)]
    data: Option<PathBuf>,
    #[arg(long)]
    session: String,
    /// 不指定时列出当前 Agent 的草稿和版本
    #[arg(long)]
    id: Option<String>,
    /// 指定已核对的版本才执行投递
    #[arg(long, requires = "id")]
    confirm_version: Option<i64>,
    /// 用户已核对数字、单位和比较口径的版本
    #[arg(long, requires = "confirm_version")]
    numbers_reviewed_version: Option<i64>,
    /// 本机可信发布适配器的绝对路径
    #[arg(long, conflicts_with_all = ["napcat", "bili_account"])]
    adapter: Option<PathBuf>,
    /// 允许以当前系统用户权限运行指定程序
    #[arg(long, requires = "adapter")]
    trust: bool,
    /// 本机 NapCat HTTP 地址，例如 http://127.0.0.1:3000
    #[arg(long, requires_all = ["qq_account", "confirm_version"], conflicts_with = "bili_account")]
    napcat: Option<String>,
    /// 预期使用的 QQ 发布账号；与当前登录账号不符时停止
    #[arg(long, requires = "napcat")]
    qq_account: Option<String>,
    /// 使用 B 站适配器并核对登录账号的 UID
    #[arg(long, requires = "confirm_version")]
    bili_account: Option<u64>,
}

pub fn run(args: Args) -> io::Result<()> {
    let dir = super::data_dir(args.data)?;
    let rows = chat::command(
        &dir,
        &json!({"op":"community_drafts","session_id":args.session}),
    )
    .map_err(io::Error::other)?;
    let Some(id) = args.id else {
        println!("{rows:#}");
        return Ok(());
    };
    let row = rows
        .as_array()
        .and_then(|items| items.iter().find(|item| item["id"] == id))
        .ok_or_else(|| io::Error::other("当前会话没有此草稿"))?;
    println!("{row:#}");
    let Some(version) = args.confirm_version else {
        return Ok(());
    };
    let native = args
        .napcat
        .as_deref()
        .map(|url| {
            let target = napcat::Target::parse(row["kind"].as_str(), row["target"].as_str())?;
            napcat::Publisher::connect(url, args.qq_account.as_deref().unwrap_or_default(), target)
        })
        .transpose()?;
    let bili = args
        .bili_account
        .map(|account| {
            bilibili::Publisher::connect(account, row["kind"].as_str(), row["target"].as_str())
        })
        .transpose()?;
    let path = if native.is_some() || bili.is_some() {
        None
    } else {
        let path = args
            .adapter
            .filter(|p| args.trust && publisher::valid_path(p))
            .ok_or_else(|| {
                io::Error::other("请指定发布方式：可信适配器、本机 NapCat 或 B 站账号")
            })?;
        Some(path)
    };
    let result = chat::publish_confirmed(
        &dir,
        &args.session,
        &id,
        version,
        args.numbers_reviewed_version,
        |kind, target, body, topic| {
            if let Some(publisher) = native {
                tokio::runtime::Handle::current().block_on(publisher.send(kind, target, body))
            } else if let Some(publisher) = bili {
                tokio::runtime::Handle::current().block_on(publisher.send(kind, target, body))
            } else if let Some(path) = path {
                publisher::send(&path, &id, version, kind, target, body, topic, None)
            } else {
                PublishOutcome::Rejected
            }
        },
    )
    .map_err(io::Error::other)?;
    match result {
        PublishOutcome::Confirmed(key) => {
            println!("适配器返回平台回执：{key}");
            Ok(())
        }
        PublishOutcome::Rejected => Err(io::Error::other("适配器未启动或明确拒绝，已恢复草稿")),
        PublishOutcome::Unknown => Err(io::Error::other(
            "投递结果待核实，请先检查平台记录，切勿直接重发",
        )),
    }
}
