use std::process::Command;

fn output(args: &[&str]) -> String {
    let result = Command::new(env!("CARGO_BIN_EXE_orca"))
        .args(args)
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    String::from_utf8(result.stdout).unwrap()
}

#[test]
fn version_and_help_are_available_without_starting_a_server() {
    assert_eq!(
        output(&["--version"]).trim(),
        format!("orca {}", bo_core::version())
    );
    assert!(output(&["--help"]).contains("serve"));
    let help = output(&["serve", "--help"]);
    assert!(help.contains("--port"));
    assert!(help.contains("--open"));
}
