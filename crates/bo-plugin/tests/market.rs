use bo_plugin::command;
use serde_json::{Value, json};

#[test]
fn market_verifies_pinned_content_before_install_and_never_grants_access() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let list = || command(dir, &json!({"op":"plugin_list"})).unwrap()["plugins"].take();
    let mut package: Value =
        serde_json::from_str(include_str!("../examples/echo/package.json")).unwrap();
    package["source"] = json!("market");
    package["op"] = json!("plugin_preview");
    assert_eq!(command(dir, &package).unwrap()["id"], "demo.echo");
    assert_eq!(list(), json!([]));

    package["op"] = json!("plugin_install");
    let mut other = package.clone();
    other["sha256"] = json!("0".repeat(64));
    assert!(command(dir, &other).unwrap_err().contains("市场版本"));
    other["sha256"] = package["sha256"].clone();
    other["manifest"] = json!(
        package["manifest"]
            .as_str()
            .unwrap()
            .replace("demo.echo", "fake.echo")
    );
    assert!(command(dir, &other).unwrap_err().contains("摘要"));
    assert_eq!(list(), json!([]));

    command(dir, &package).unwrap();
    let installed = list();
    assert_eq!(installed[0]["source"], "market");
    assert_eq!(installed[0]["granted"], json!([]));
}
