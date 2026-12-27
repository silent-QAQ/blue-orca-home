#![forbid(unsafe_code)]

#[cfg(any(windows, target_os = "linux"))]
mod backup;
mod publish;
#[cfg(windows)]
mod rvc;
#[cfg(any(windows, target_os = "linux"))]
mod sidecar_host;

use clap::{Parser, Subcommand};
use std::{env, io, path::PathBuf, process::ExitCode};

#[derive(Parser)]
#[command(name = "orca", version = bo_core::version(), about = "大肥鱼之家 · 本机助手")]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// 预览社区草稿，或通过指定本机适配器投递已确认版本
    Publish(publish::Args),
    /// 从本机 NapCat 读取 QQ 空间说说和评论
    QzoneComments(publish::CommentsArgs),
    /// 用本机 Applio 和自己的 RVC 音色模型转换干声，可选混入伴奏
    #[cfg(windows)]
    Rvc(rvc::Args),
    /// 本机离线备份与恢复。请先退出服务和插件，备份含明文私密数据
    #[cfg(any(windows, target_os = "linux"))]
    Backup(backup::Args),
    /// 启动用户明确信任的本机原生插件，标准输入每行一个 JSON 请求
    #[cfg(any(windows, target_os = "linux"))]
    Sidecar {
        #[arg(long)]
        id: String,
        #[arg(long, value_name = "ABSOLUTE_PATH")]
        path: PathBuf,
        #[arg(long)]
        sha256: String,
        /// 该程序拥有当前系统用户权限。请先独立核对发行者和文件摘要
        #[arg(long, required = true)]
        trust: bool,
        #[arg(long)]
        data: Option<PathBuf>,
    },
    /// 从独立旧版数据目录只读追加记录，不运行旧插件
    #[cfg(any(windows, target_os = "linux"))]
    Import {
        #[arg(value_name = "LEGACY_DIR")]
        source: PathBuf,
        #[arg(long, value_name = "DIR")]
        data: Option<PathBuf>,
        /// 确认已关闭其他实例并允许追加记录
        #[arg(long, required = true)]
        confirm: bool,
    },
    /// 只读导出诊断 JSON 到标准输出，包含汇总数据和分类日志
    Diagnostics {
        /// 已初始化的数据目录
        #[arg(long, value_name = "DIR")]
        data: Option<PathBuf>,
        /// 仅保留未成功的日志
        #[arg(long)]
        failures_only: bool,
    },
    /// 启动控制台，默认仅监听 127.0.0.1
    Serve {
        /// 本机监听端口
        #[arg(long, default_value_t = bo_server::DEFAULT_PORT, value_parser = clap::value_parser!(u16).range(1..))]
        port: u16,
        /// 独立数据目录，首次启动自动创建
        #[arg(long, value_name = "DIR")]
        data: Option<PathBuf>,
        /// 启动后用系统浏览器打开本机控制台
        #[arg(long)]
        open: bool,
        /// 仅在指定私网 IPv4 地址提供 HTTPS，须先在本机设置口令
        #[arg(long, value_name = "IP", requires_all = ["tls_cert", "tls_key"])]
        lan: Option<std::net::Ipv4Addr>,
        /// PEM 证书链，叶证书须包含指定 IP 的 SAN 并受访问设备信任
        #[arg(long, value_name = "FILE", requires = "lan")]
        tls_cert: Option<PathBuf>,
        /// 与证书匹配的未加密 PEM 私钥文件
        #[arg(long, value_name = "FILE", requires = "lan")]
        tls_key: Option<PathBuf>,
    },
}

fn data_dir(data: Option<PathBuf>) -> io::Result<PathBuf> {
    if let Some(path) = data {
        return Ok(path);
    }
    #[cfg(windows)]
    let (base, name) = ("APPDATA", "Blue_Orca_home");
    #[cfg(not(windows))]
    let (base, name) = ("HOME", ".local/share/blue-orca-home");
    env::var_os(base)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .map(|path| path.join(name))
        .ok_or_else(|| io::Error::other(format!("无法确定 {base}，请用 --data 指定数据目录")))
}

#[cfg(windows)]
fn shutdown_signal() -> io::Result<impl Future<Output = ()>> {
    use tokio::signal::windows;
    let mut interrupt = windows::ctrl_c()?;
    let mut stop = windows::ctrl_break()?;
    Ok(async move {
        tokio::select! {
            _ = interrupt.recv() => (),
            _ = stop.recv() => (),
        }
    })
}

#[cfg(unix)]
fn shutdown_signal() -> io::Result<impl Future<Output = ()>> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut stop = signal(SignalKind::terminate())?;
    Ok(async move {
        tokio::select! {
            _ = interrupt.recv() => (),
            _ = stop.recv() => (),
        }
    })
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let (label, result) = match Cli::parse().command.unwrap_or(Command::Serve {
        port: bo_server::DEFAULT_PORT,
        data: None,
        open: true,
        lan: None,
        tls_cert: None,
        tls_key: None,
    }) {
        #[cfg(windows)]
        Command::Rvc(args) => ("翻唱", rvc::run(args)),
        Command::Publish(args) => {
            let result = tokio::task::spawn_blocking(move || publish::run(args))
                .await
                .unwrap_or_else(|_| Err(io::Error::other("发布任务中断，请核对平台记录")));
            ("社区投递", result)
        }
        Command::QzoneComments(args) => {
            let result = tokio::task::spawn_blocking(move || publish::comments(args))
                .await
                .unwrap_or_else(|_| Err(io::Error::other("QQ 空间读取任务中断")));
            ("QQ 空间评论", result)
        }
        Command::Serve {
            port,
            data,
            open,
            lan,
            tls_cert,
            tls_key,
        } => ("服务", run(port, data, open, lan, tls_cert, tls_key).await),
        #[cfg(any(windows, target_os = "linux"))]
        Command::Backup(args) => {
            let result = tokio::task::spawn_blocking(move || backup::run(args))
                .await
                .unwrap_or_else(|_| Err(io::Error::other("备份任务中断，请核对数据后再操作")));
            ("本机备份", result)
        }
        #[cfg(any(windows, target_os = "linux"))]
        Command::Sidecar {
            id,
            path,
            sha256,
            trust,
            data,
        } => {
            let outcome = tokio::task::spawn_blocking(move || {
                sidecar_host::run(data, id, path, sha256, trust)
            })
            .await
            .unwrap_or_else(|_| Err(io::Error::other("本机插件会话中断")));
            ("本机插件", outcome)
        }
        #[cfg(any(windows, target_os = "linux"))]
        Command::Import {
            source,
            data,
            confirm,
        } => {
            let outcome = tokio::task::spawn_blocking(move || -> io::Result<()> {
                if !confirm {
                    return Err(io::Error::other("请使用 --confirm 明确确认追加导入"));
                }
                let root = source.canonicalize()?;
                let target = std::path::absolute(data_dir(data)?)?;
                let mut ancestor = target.as_path();
                while !ancestor.try_exists()? {
                    ancestor = ancestor
                        .parent()
                        .ok_or_else(|| io::Error::other("数据目录无效"))?;
                }
                if !root.is_dir() || ancestor.canonicalize()?.starts_with(&root) {
                    return Err(io::Error::other("应用数据目录不能位于旧目录内"));
                }
                let _lease = backup::exclusive(&target)?;
                backup::prepare_snapshot(&target)?;
                bo_storage::initialize(&target)
                    .map_err(|_| io::Error::other("无法初始化数据目录"))?;
                let report = bo_storage::backup::import_directory(&target, &root)
                    .map_err(io::Error::other)?;
                println!("{report:#}");
                Ok(())
            })
            .await
            .unwrap_or_else(|_| Err(io::Error::other("导入任务异常结束")));
            ("只读导入", outcome)
        }
        Command::Diagnostics {
            data,
            failures_only,
        } => {
            let result =
                tokio::task::spawn_blocking(move || export_diagnostics(data, failures_only))
                    .await
                    .unwrap_or_else(|_| Err(io::Error::other("无法生成报告")));
            ("诊断导出", result)
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{label}失败：{error}");
            ExitCode::FAILURE
        }
    }
}

fn export_diagnostics(data: Option<PathBuf>, failures_only: bool) -> io::Result<()> {
    use std::io::Write;
    let dir = data_dir(data)?;
    let mut report = bo_storage::diagnostics::report(&dir).map_err(io::Error::other)?;
    if failures_only && let Some(logs) = report["logs"].as_array_mut() {
        logs.retain(|entry| entry["ok"] == false);
    }
    writeln!(io::stdout().lock(), "{report:#}").map_err(|_| io::Error::other("无法写入标准输出"))
}

// No shell, interpolation or user-controlled URL: the address comes from the bound socket.
fn open_browser(address: String) {
    use std::process::{Command, Stdio};
    #[cfg(windows)]
    let mut opener = {
        let root = env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        let mut cmd = Command::new(PathBuf::from(root).join("System32/rundll32.exe"));
        cmd.arg("url.dll,FileProtocolHandler");
        cmd
    };
    #[cfg(target_os = "macos")]
    let mut opener = Command::new("open");
    #[cfg(not(any(windows, target_os = "macos")))]
    let mut opener = Command::new("xdg-open");
    if !opener
        .arg(&address)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
    {
        eprintln!("无法打开系统浏览器，请手动访问 {address}");
    }
}

async fn run(
    port: u16,
    data: Option<PathBuf>,
    open: bool,
    lan: Option<std::net::Ipv4Addr>,
    tls_cert: Option<PathBuf>,
    tls_key: Option<PathBuf>,
) -> io::Result<()> {
    enum Listener {
        Local(tokio::net::TcpListener),
        Lan(bo_server::LanServer),
    }
    let dir = data_dir(data)?;
    let listener = match (lan, tls_cert, tls_key) {
        (None, None, None) => bo_server::bind(port).await.map(Listener::Local),
        (Some(ip), Some(cert), Some(key)) => {
            bo_server::LanServer::bind(dir.clone(), ip, port, cert, key)
                .await
                .map(Listener::Lan)
        }
        _ => return Err(io::Error::other("局域网模式需要同时指定地址、证书和私钥")),
    }
    .map_err(|err| {
        if err.kind() == io::ErrorKind::AddrInUse {
            io::Error::new(
                err.kind(),
                format!("端口 {port} 已占用，请关闭已有实例或用 --port 指定其他端口"),
            )
        } else {
            err
        }
    })?;
    let init_dir = dir.clone();
    let _lease = tokio::task::spawn_blocking(move || -> io::Result<_> {
        use bo_storage::diagnostics::{Event, record};
        #[cfg(any(windows, target_os = "linux"))]
        let lease = backup::shared(&init_dir)?;
        #[cfg(not(any(windows, target_os = "linux")))]
        let lease = ();
        let result = bo_storage::initialize(&init_dir);
        record(&init_dir, Event::Service, result.is_ok());
        result.map_err(io::Error::other)?;
        Ok(lease)
    })
    .await
    .map_err(io::Error::other)??;
    bo_session::start_memory_worker(&dir);
    let shutdown = shutdown_signal()?;
    let (label, address) = match &listener {
        Listener::Local(local) => ("本机服务", format!("http://{}/", local.local_addr()?)),
        Listener::Lan(server) => ("局域网服务", format!("https://{}/", server.local_addr()?)),
    };
    println!("{label}：{address}，按 Ctrl+C 退出");
    if open
        && std::thread::Builder::new()
            .spawn(move || open_browser(address))
            .is_err()
    {
        eprintln!("请手动打开上述地址");
    }
    match listener {
        Listener::Local(local) => bo_server::serve(local, dir, shutdown).await,
        Listener::Lan(server) => server.serve(shutdown).await,
    }
}
