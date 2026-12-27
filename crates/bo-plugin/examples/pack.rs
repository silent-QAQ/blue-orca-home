//! Print a portable install request for a bundled example or an external directory.
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{env, fs, path::Path};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let (dir, sample) = match args.as_slice() {
        [] => (Path::new("echo"), true),
        [name] if matches!(name.to_str(), Some("echo" | "inspect" | "task")) => {
            (Path::new(name), true)
        }
        [flag, path] if flag == "--dir" => (Path::new(path), false),
        _ => return Err("用法：pack [echo | inspect | task | --dir 插件目录]".into()),
    };
    let dir = if sample {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("examples")
            .join(dir)
    } else {
        dir.to_owned()
    };
    let mut manifest = fs::read_to_string(dir.join("plugin.toml"))?;
    if sample {
        manifest = manifest.replace("\r\n", "\n");
    }
    let binary = dir.join("plugin.wasm");
    let source = dir.join("plugin.wat");
    let wasm = match (binary.is_file(), source.is_file()) {
        (true, false) => fs::read(binary)?,
        (false, true) => wat::parse_file(source)?,
        _ => return Err("插件目录中应当有且仅有一个 plugin.wasm 或 plugin.wat".into()),
    };
    let digest = Sha256::new()
        .chain_update(&manifest)
        .chain_update([0])
        .chain_update(&wasm)
        .finalize();
    let package = json!({"op":"plugin_install", "source":"local", "manifest":manifest,
        "wasm_base64":STANDARD.encode(&wasm), "size":manifest.len()+1+wasm.len(),"sha256":format!("{digest:x}")});
    bo_plugin::validate_package(&package)?;
    println!("{package}");
    Ok(())
}
