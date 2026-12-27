use std::{io, os::windows::process::CommandExt, path::PathBuf, process::Command};

#[derive(clap::Args)]
pub struct Args {
    /// Applio 安装目录（含 core.py）
    #[arg(long)]
    applio: PathBuf,
    /// Applio 环境的 python.exe，默认使用安装目录下的 env/python.exe
    #[arg(long)]
    python: Option<PathBuf>,
    /// 已分离的干声 WAV
    #[arg(long)]
    vocals: PathBuf,
    /// 本人音色的 .pth 模型
    #[arg(long)]
    model: PathBuf,
    /// 与模型匹配的 .index 文件
    #[arg(long)]
    index: Option<PathBuf>,
    /// 与干声对齐的伴奏 WAV
    #[arg(long)]
    backing: Option<PathBuf>,
    /// 升降调半音数
    #[arg(long, default_value_t=0,allow_negative_numbers=true,value_parser=clap::value_parser!(i32).range(-24..=24))]
    pitch: i32,
    /// 新的输出 WAV 路径，不覆盖已有文件
    #[arg(long)]
    output: PathBuf,
    /// 只检查文件、音频与推理接口，不加载音色权重或生成输出
    #[arg(long)]
    check: bool,
}

pub fn run(args: Args) -> io::Result<()> {
    let python = args
        .python
        .unwrap_or_else(|| args.applio.join("env/python.exe"));
    if !python.is_file() || !args.applio.join("core.py").is_file() {
        return Err(io::Error::other(
            "请检查 --applio 安装目录和 --python 解释器路径",
        ));
    }
    let mut cmd = Command::new(python);
    cmd.creation_flags(0x08000000)
        .args(["-I", "-c", include_str!("rvc.py")])
        .arg(args.applio)
        .arg(args.vocals)
        .arg(args.model)
        .arg(&args.output)
        .arg(args.pitch.to_string())
        .arg(args.index.unwrap_or_default())
        .arg(args.backing.unwrap_or_default())
        .arg(if args.check { "check" } else { "convert" });
    if !cmd.status()?.success() {
        return Err(io::Error::other("翻唱检查或转换失败，请查看上方的具体原因"));
    }
    if !args.check
        && !args
            .output
            .metadata()
            .is_ok_and(|m| m.is_file() && m.len() > 44)
    {
        return Err(io::Error::other("引擎已退出，但没有生成有效的 WAV 文件"));
    }
    Ok(())
}
