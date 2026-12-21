use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::Path;
use tempfile::tempdir;

// Simulate the UI taking a fresh approval snapshot for each explicit run.
fn command(dir: &Path, request: &Value) -> Result<Value, String> {
    if request["op"] != "plugin_run" {
        return bo_plugin::command(dir, request);
    }
    let mut req = request.clone();
    let plugins = list(dir);
    let plugin = plugins
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == req["id"])
        .unwrap();
    req["expected_sha256"] = plugin["sha256"].clone();
    req["expected_revision"] = plugin["revision"].clone();
    bo_plugin::command(dir, &req)
}

fn sample() -> Value {
    serde_json::from_str(include_str!("../examples/echo/package.json")).unwrap()
}

#[test]
fn inspect_example_discovers_abi_but_requires_a_current_kv_grant() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    let manifest = include_str!("../examples/inspect/plugin.toml");
    let wasm = wat::parse_str(include_str!("../examples/inspect/plugin.wat")).unwrap();
    command(dir, &pack(manifest, &wasm)).unwrap();
    let mut inspect = run("demo.inspect", "inspect", "api");
    inspect["session_permissions"] = json!([]);
    assert!(bo_plugin::command(dir, &inspect).is_err());
    let response = command(dir, &inspect).unwrap();
    let api: Value = serde_json::from_str(response["result"].as_str().unwrap()).unwrap();
    assert_eq!(api, command(dir, &json!({"op":"plugin_api"})).unwrap());
    inspect["input"] = json!("kv_usage");
    assert!(command(dir, &inspect).is_err());
    grant(dir, "demo.inspect", "kv");
    assert!(command(dir, &inspect).is_err());
    inspect["session_permissions"] = json!(["kv"]);
    let value = command(dir, &inspect).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(value["result"].as_str().unwrap()).unwrap(),
        json!({"keys":0,"bytes":0})
    );
}
fn manifest() -> String {
    include_str!("../examples/echo/plugin.toml").replace("\r\n", "\n")
}
fn echo() -> Vec<u8> {
    wat::parse_str(include_str!("../examples/echo/plugin.wat")).unwrap()
}
fn pack(text: &str, wasm: &[u8]) -> Value {
    let digest = Sha256::new()
        .chain_update(text)
        .chain_update([0])
        .chain_update(wasm)
        .finalize();
    json!({"op":"plugin_install","source":"local","manifest":text,"wasm_base64":STANDARD.encode(wasm),"size":text.len()+1+wasm.len(),"sha256":format!("{digest:x}")})
}
fn run(id: &str, tool: &str, text: &str) -> Value {
    json!({"op":"plugin_run","id":id,"tool":tool,"input":text,"session_permissions":["kv","config"]})
}
fn grant(dir: &Path, id: &str, p: &str) {
    command(dir, &json!({"op":"plugin_grant","id":id,"permission":p})).unwrap();
}
fn list(dir: &Path) -> Value {
    command(dir, &json!({"op":"plugin_list"})).unwrap()["plugins"].take()
}

#[test]
fn portable_sample_rebuild_and_lifecycle() {
    assert_eq!(pack(&manifest(), &echo()), sample());
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    let id = "demo.echo";
    let install = json!({"op":"plugin_install_example"});
    command(d, &install).unwrap();
    assert!(command(d, &sample()).is_err());
    assert_eq!(list(d)[0]["settings"]["prefix"], "回声：");
    let call = run(id, "echo", "蓝鲸");
    assert!(command(d, &call).unwrap_err().contains("权限"));
    grant(d, id, "kv");
    assert!(command(d, &call).unwrap_err().contains("权限"));
    let recall = run(id, "recall", "");
    assert!(command(d, &recall).unwrap_err().contains("未找到数据"));
    grant(d, id, "config");
    assert_eq!(command(d, &call).unwrap()["result"], "回声：蓝鲸");
    command(
        d,
        &json!({"op":"plugin_configure","id":id,"settings":{"prefix":"收到 "}}),
    )
    .unwrap();
    assert_eq!(command(d, &call).unwrap()["result"], "收到 蓝鲸");
    command(d, &json!({"op":"plugin_disable","id":id})).unwrap();
    assert!(command(d, &call).is_err());
    command(d, &json!({"op":"plugin_enable","id":id})).unwrap();
    assert_eq!(command(d, &recall).unwrap()["result"], "蓝鲸");
    command(d, &json!({"op":"plugin_remove","id":id})).unwrap();
    assert_eq!(list(d), json!([]));
    command(d, &sample()).unwrap();
    assert!(command(d, &recall).is_err());
    grant(d, id, "kv");
    assert_eq!(command(d, &recall).unwrap()["result"], "蓝鲸");
}

#[test]
fn isolation_revocation_and_atomic_upgrade() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    let id = "demo.echo";
    let other = "second.echo";
    command(d, &sample()).unwrap();
    command(d, &pack(&manifest().replace(id, other), &echo())).unwrap();
    grant(d, id, "kv");
    grant(d, id, "config");
    grant(d, other, "kv");
    let call = run(id, "echo", "private");
    command(d, &call).unwrap();
    assert!(
        command(d, &run(other, "recall", ""))
            .unwrap_err()
            .contains("未找到数据")
    );
    let mut limited = call.clone();
    limited["session_permissions"] = json!(["config"]);
    assert!(command(d, &limited).is_err());
    command(d, &json!({"op":"plugin_revoke","id":id,"permission":"kv"})).unwrap();
    assert!(command(d, &call).is_err());
    grant(d, id, "kv");
    let next = manifest().replace("1.0.0", "1.0.1");
    let mut invalid = pack(&next, b"invalid");
    invalid["op"] = json!("plugin_update");
    assert!(command(d, &invalid).is_err());
    assert!(command(d, &call).is_ok());
    let mut update = pack(&next, &echo());
    update["op"] = json!("plugin_update");
    let db = rusqlite::Connection::open(d.join("plugins.sqlite3")).unwrap();
    db.execute_batch("CREATE TRIGGER stop_upgrade AFTER UPDATE OF wasm ON plugins BEGIN SELECT RAISE(ABORT,'interrupted'); END;").unwrap();
    assert!(command(d, &update).is_err());
    assert_eq!(list(d)[0]["version"], "1.0.0");
    assert!(command(d, &call).is_ok());
    db.execute_batch("DROP TRIGGER stop_upgrade").unwrap();
    command(d, &update).unwrap();
    assert!(command(d, &update).is_err());
    assert_eq!(list(d)[0]["granted"], json!([]));
    assert!(command(d, &call).is_err());
    assert!(command(d,&json!({"op":"plugin_grant","id":id,"permission":"kv","expected_sha256":sample()["sha256"]})).is_err());
}

#[test]
fn reject_unsupported_packages_and_untrusted_imports() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    for (a, b) in [
        ("api = 1", "api = 2"),
        ("demo.echo", "../bad"),
        ("plugin.wasm", "../plugin.wasm"),
        ("0.1.0", "99.0.0"),
        ("1.0.0", "nightly"),
        ("\"wasm\"", "\"builtin\""),
        ("\"wasm\"", "\"sidecar\""),
        ("\"kv\"", "\"net:https\""),
        ("\"android\", \"windows\", \"linux\"", "\"ios\""),
    ] {
        assert!(
            command(d, &pack(&manifest().replace(a, b), &echo())).is_err(),
            "accepted {b}"
        );
    }
    for (k, v) in [
        ("source", json!("remote")),
        ("size", json!(0)),
        ("sha256", json!("0".repeat(64))),
    ] {
        let mut bad = sample();
        bad[k] = v;
        assert!(command(d, &bad).is_err());
    }
    for extra in [
        "(import \"wasi_snapshot_preview1\" \"fd_write\" (func))",
        "(import \"bo\" \"http_request\" (func))",
        "(func $init)(start $init)",
    ] {
        let wasm=wat::parse_str(format!("(module {extra} (memory (export \"memory\") 1)(func (export \"run\") (param i32 i32)(result i32) i32.const 0))")).unwrap();
        assert!(command(d, &pack(&manifest(), &wasm)).is_err());
    }
    assert_eq!(list(d), json!([]));
}

#[test]
fn bounded_faults_and_manual_recovery() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    let id = "demo.echo";
    for (code, why) in [
        ("(loop br 0) i32.const 0", "预算"),
        ("unreachable", "异常"),
        ("i32.const 129 memory.grow", "内存"),
        ("i32.const 32769", "输出超限"),
    ] {
        let wasm=wat::parse_str(format!("(module (memory (export \"memory\") 1) (func (export \"run\") (param i32 i32)(result i32) local.get 0 if i32.const 0 return end {code}))")).unwrap();
        command(d, &pack(&manifest(), &wasm)).unwrap();
        let error = command(d, &run(id, "echo", "")).unwrap_err();
        assert!(error.contains(why), "{code} returned {error}");
        assert_eq!(list(d)[0]["status"], "faulted");
        command(d, &json!({"op":"plugin_reload","id":id})).unwrap();
        assert_eq!(command(d, &run(id, "recall", "")).unwrap()["result"], "");
        command(d, &json!({"op":"plugin_remove","id":id})).unwrap();
    }
}
