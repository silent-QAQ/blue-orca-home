//! Rebuild and print the portable install request: cargo run -q -p bo-plugin --example pack
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::json;
use sha2::{Digest, Sha256};

fn main() {
    let (manifest, source) = match std::env::args().nth(1).as_deref() {
        Some("inspect") => (
            include_str!("inspect/plugin.toml"),
            include_str!("inspect/plugin.wat"),
        ),
        None | Some("echo") => (
            include_str!("echo/plugin.toml"),
            include_str!("echo/plugin.wat"),
        ),
        _ => panic!("expected echo or inspect"),
    };
    let manifest = manifest.replace("\r\n", "\n");
    let wasm = wat::parse_str(source).expect("invalid sample");
    let digest = Sha256::new()
        .chain_update(&manifest)
        .chain_update([0])
        .chain_update(&wasm)
        .finalize();
    let package = json!({"op":"plugin_install", "source":"local", "manifest":manifest,
        "wasm_base64":STANDARD.encode(&wasm), "size":manifest.len()+1+wasm.len(),"sha256":format!("{digest:x}")});
    println!("{package}");
}
