//! Local CLI adapter for the fixed private slots used by bo-storage.
use clap::Subcommand;
use serde_json::{Value, json};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

const MAX_BYTES: u64 = 128 * 1024 * 1024;
const EXPORT: &str = "backup-export.json";
const IMPORT: &str = "backup-import.json";
const BEFORE: &str = "backup-before.json";
const PART: &str = "backup-write.part";
const LOCK: &str = ".orca-transfer.lock";

#[derive(clap::Args)]
pub(super) struct Args {
    /// 私有数据目录。仅 restore 可恢复到全新目录
    #[arg(long, global = true, value_name = "DIR")]
    data: Option<PathBuf>,
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    /// 导出明文 JSON 到数据目录外的私有位置，不覆盖已有文件
    Export {
        #[arg(value_name = "FILE")]
        output: PathBuf,
        /// 额外导出插件文本设置，可能包含私人内容
        #[arg(long)]
        include_plugin_settings: bool,
        /// 已退出其他实例并确认保存明文数据
        #[arg(long, required = true)]
        confirm: bool,
    },
    /// 从可信 JSON 备份替换本机数据，原数据留作单次回滚。需重新配置模型凭据
    Restore {
        #[arg(value_name = "FILE")]
        input: PathBuf,
        /// 确认替换当前数据并更新回滚快照
        #[arg(long, required = true)]
        confirm: bool,
    },
    /// 与上次恢复或旧版导入前的快照交换数据。需重新配置模型凭据
    Rollback {
        /// 确认替换当前数据并更新回滚快照
        #[arg(long, required = true)]
        confirm: bool,
    },
    /// 列出待恢复插件的 ID、包摘要和设置项数，不显示设置值
    PendingSettings,
    /// 信任备份内容并将此插件的待恢复设置写入匹配的已安装包
    ApplySettings(Decision),
    /// 丢弃指定的待恢复设置，保留插件现有设置
    DiscardSettings(Decision),
}

#[derive(clap::Args)]
struct Decision {
    #[arg(long)]
    id: String,
    /// pending-settings 显示的完整插件包摘要
    #[arg(long)]
    sha256: String,
    #[arg(long, required = true)]
    confirm: bool,
}

// Use a persistent inode. Removing the lock file on exit could split waiting
// processes across different locks. OS locks are released even after a crash.
fn lease(dir: &Path, exclusive: bool) -> io::Result<File> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(dir)?;
    #[cfg(unix)]
    if exclusive {
        use std::os::unix::fs::PermissionsExt;
        if dir.metadata()?.permissions().mode() & 0o077 != 0 {
            return Err(io::Error::other(
                "请先将应用数据目录权限设为仅本人可访问（0700）",
            ));
        }
    }
    let path = dir.join(LOCK);
    regular_if_present(&path)?;
    let lock = private_options()
        .read(true)
        .create(true)
        .truncate(false)
        .open(&path)?;
    let acquired = if exclusive {
        lock.try_lock()
    } else {
        lock.try_lock_shared()
    };
    acquired.map_err(|_| io::Error::other("无法锁定数据目录，请退出其他实例并检查文件系统支持"))?;
    Ok(lock)
}

pub(super) fn shared(dir: &Path) -> io::Result<File> {
    lease(dir, false)
}

pub(super) fn exclusive(dir: &Path) -> io::Result<File> {
    lease(dir, true)
}

fn private_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
}

fn regular_if_present(path: &Path) -> io::Result<bool> {
    match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
        Ok(meta) => {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if meta.file_attributes() & 0x400 != 0 {
                    return Err(io::Error::other("请勿使用重解析点"));
                }
            }
            if !meta.is_file() || meta.is_symlink() {
                return Err(io::Error::other("仅允许普通文件，请勿使用链接或设备"));
            }
            Ok(true)
        }
    }
}

fn vacant(path: &Path) -> io::Result<()> {
    if regular_if_present(path)? {
        return Err(io::Error::other(
            "文件已存在，请另选新文件名或先核对并移走残留的备份暂存文件",
        ));
    }
    Ok(())
}

pub(super) fn prepare_snapshot(dir: &Path) -> io::Result<()> {
    vacant(&dir.join(PART))?;
    regular_if_present(&dir.join(BEFORE))?;
    Ok(())
}

// Resolve the directory independently so even a dangling final symlink fails.
fn external(dir: &Path, path: &Path) -> io::Result<PathBuf> {
    let invalid = || io::Error::other("请指定应用数据目录外的普通备份文件");
    let absolute = std::path::absolute(path)?;
    let parent = absolute.parent().ok_or_else(invalid)?.canonicalize()?;
    let name = absolute.file_name().ok_or_else(invalid)?;
    if !parent.is_dir()
        || parent.starts_with(dir)
        || name.to_string_lossy().contains(':')
        || name
            .to_string_lossy()
            .to_ascii_lowercase()
            .starts_with(".orca-export-")
    {
        return Err(invalid());
    }
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        if !matches!(parent.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::VerbatimDisk(_) | Prefix::Disk(_)))
        {
            return Err(invalid());
        }
    }
    Ok(parent.join(name))
}

fn open_backup(path: &Path) -> io::Result<File> {
    if !regular_if_present(path)? {
        return Err(io::Error::other("未找到备份文件或回滚快照"));
    }
    let file = File::open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || !(1..=MAX_BYTES).contains(&meta.len()) {
        return Err(io::Error::other("需要非空且不超过 128 MiB 的普通备份文件"));
    }
    Ok(file)
}

// Construct only after create_new has succeeded, never adopt someone else's file.
struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn copy_private(input: File, path: PathBuf) -> io::Result<Scratch> {
    let expected = input.metadata()?.len();
    let mut output = private_options().create_new(true).open(&path)?;
    let scratch = Scratch(path);
    let size = io::copy(&mut input.take(MAX_BYTES + 1), &mut output)?;
    if size != expected || !(1..=MAX_BYTES).contains(&size) {
        return Err(io::Error::other("备份大小发生变化或超过 128 MiB"));
    }
    output.sync_all()?;
    Ok(scratch)
}

struct NoSecrets;
impl bo_session::Platform for NoSecrets {
    fn seal(&self, _: Vec<u8>, _: Vec<u8>) -> Option<Vec<u8>> {
        None
    }

    fn decrypt(&self, _: Vec<u8>, _: Vec<u8>) -> Option<Vec<u8>> {
        None
    }
}

fn execute(dir: &Path, request: Value) -> io::Result<Value> {
    bo_session::execute(dir, request, &NoSecrets, &|_, _| {}).map_err(io::Error::other)
}

fn export(dir: &Path, output: &Path, include: bool) -> io::Result<Value> {
    let output = external(dir, output)?;
    vacant(&output)?;
    let slot = dir.join(EXPORT);
    vacant(&slot)?;
    vacant(&dir.join(PART))?;
    let result = execute(
        dir,
        json!({"op":"backup_export", "include_plugin_settings":include}),
    )?;
    let _slot = Scratch(slot.clone());
    let temp = output.with_file_name(format!(".orca-export-{}.part", std::process::id()));
    let staged = copy_private(open_backup(&slot)?, temp)?;
    // Publish complete bytes atomically, even when another data directory
    // races to export to the same destination. rename could replace its file.
    fs::hard_link(&staged.0, &output).map_err(|_| {
        io::Error::other("无法发布备份，请确认文件名未被占用且私有目标目录支持硬链接")
    })?;
    Ok(result)
}

fn pending(dir: &Path) -> io::Result<Vec<Value>> {
    match execute(dir, json!({"op":"backup_pending_settings"}))? {
        Value::Array(rows) => Ok(rows),
        _ => Err(io::Error::other("待恢复设置列表无效")),
    }
}

fn decide(dir: &Path, choice: Decision, apply: bool) -> io::Result<Value> {
    let Decision {
        id,
        sha256,
        confirm,
    } = choice;
    let entry = pending(dir)?
        .into_iter()
        .find(|v| v["id"] == id && v["sha256"] == sha256)
        .ok_or_else(|| io::Error::other("未匹配待恢复插件，请重新查看 pending-settings"))?;
    let op = if apply {
        "backup_apply_settings"
    } else {
        "backup_discard_settings"
    };
    execute(
        dir,
        json!({"op":op, "id":id, "sha256":sha256, "confirm":confirm, "settings":entry["settings"]}),
    )
    .map_err(|_| io::Error::other("插件操作未完成，请核对已安装包摘要、权限和待恢复列表"))?;
    Ok(json!({"ok":true}))
}

pub(super) fn run(args: Args) -> io::Result<()> {
    let dir = super::data_dir(args.data)?;
    let restoring = matches!(&args.action, Action::Restore { .. });
    if !restoring && !regular_if_present(&dir.join("orca.sqlite3"))? {
        return Err(io::Error::other("数据目录未初始化，请先核对 --data"));
    }
    let _lease = exclusive(&dir)?;
    let dir = dir.canonicalize()?;
    if !regular_if_present(&dir.join("orca.sqlite3"))? {
        for item in fs::read_dir(&dir)? {
            if item?.file_name() != LOCK {
                return Err(io::Error::other("新数据目录必须为空，请核对 --data"));
            }
        }
    }
    bo_storage::initialize(&dir).map_err(|_| io::Error::other("无法初始化主数据库"))?;
    let report = match args.action {
        Action::Export { output, include_plugin_settings, confirm: true } => {
            export(&dir, &output, include_plugin_settings)?
        }
        Action::Restore { input, confirm: true } => {
            prepare_snapshot(&dir)?;
            let source = open_backup(&external(&dir, &input)?)?;
            let _input = copy_private(source, dir.join(IMPORT))?;
            execute(&dir, json!({"op":"backup_restore", "confirm":true}))?
        }
        Action::Rollback { confirm: true } => {
            prepare_snapshot(&dir)?;
            open_backup(&dir.join(BEFORE))?;
            execute(&dir, json!({"op":"backup_rollback", "confirm":true}))?
        }
        Action::PendingSettings => Value::Array(pending(&dir)?.iter().map(|v| {
            json!({"id":v["id"], "sha256":v["sha256"], "count":v["settings"].as_object().map(|s| s.len())})
        }).collect()),
        Action::ApplySettings(choice) => decide(&dir, choice, true)?,
        Action::DiscardSettings(choice) => decide(&dir, choice, false)?,
        _ => return Err(io::Error::other("请使用 --confirm 明确确认操作")),
    };
    writeln!(io::stdout().lock(), "{report:#}")
        .map_err(|_| io::Error::other("操作已完成，但无法输出摘要，请勿重复执行"))
}
