//! Desktop publisher protocol for explicitly configured local executables.
use bo_storage::chat::PublishOutcome;
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    path::Path,
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

pub fn valid_path(path: &Path) -> bool {
    path.is_absolute()
        && path.is_file()
        && (!cfg!(windows)
            || path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("exe") || e.eq_ignore_ascii_case("py")))
}
#[allow(clippy::too_many_arguments)]
pub fn send(
    path: &Path,
    id: &str,
    version: i64,
    kind: &str,
    target: &str,
    body: &str,
    topic: &str,
    account: Option<&str>,
) -> PublishOutcome {
    let mut request =
        json!({"request_id":format!("{id}:{version}"),"kind":kind,"target":target,"body":body});
    if matches!(kind, "qzone_diary" | "heybox_post") {
        request["title"] = json!(topic);
    }
    if let Some(account) = account {
        request["expected_account"] = json!(account);
    }
    #[allow(unused_mut)]
    let mut cmd = if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("py"))
    {
        let mut command = Command::new("py");
        command.args(["-3", path.to_string_lossy().as_ref()]);
        command
    } else {
        Command::new(path)
    };
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    dispatch(cmd, request, Duration::from_secs(30))
}

fn dispatch(mut cmd: Command, request: Value, limit: Duration) -> PublishOutcome {
    use PublishOutcome::*;
    let Ok(mut child) = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return Rejected;
    };
    let mut input = child.stdin.take().unwrap();
    let output = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    let deadline = Instant::now() + limit;
    let payload = request.to_string();
    thread::spawn(move || {
        let written = writeln!(input, "{payload}").is_ok();
        drop(input);
        let mut bytes = Vec::new();
        if written && output.take(8193).read_to_end(&mut bytes).is_ok() && bytes.len() <= 8192 {
            let _ = tx.send(bytes);
        }
    });
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) => return Unknown,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(25)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Unknown;
            }
        }
    }
    let Ok(bytes) = rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) else {
        return Unknown;
    };
    let Ok(reply) = serde_json::from_slice::<Value>(&bytes) else {
        return Unknown;
    };
    if reply["request_id"] != request["request_id"]
        || reply["kind"] != request["kind"]
        || reply["target"] != request["target"]
        || (reply["status"] == "confirmed"
            && request.get("expected_account").is_some()
            && reply.get("account") != request.get("expected_account"))
    {
        return Unknown;
    }
    match (reply["status"].as_str(), reply.get("receipt")) {
        (Some("confirmed"), Some(Value::String(key)))
            if !key.trim().is_empty() && key.len() <= 256 && !key.chars().any(char::is_control) =>
        {
            Confirmed(key.clone())
        }
        (Some("rejected"), None) => Rejected,
        _ => Unknown,
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    #[test]
    fn adapter_roundtrip() {
        let invoke = |script: &str, ms| {
            let mut cmd = Command::new("powershell.exe");
            cmd.args(["-NoProfile", "-NonInteractive", "-Command", script]);
            dispatch(
                cmd,
                json!({"request_id":"abc:2","kind":"heybox_post","target":"","body":"test"}),
                Duration::from_millis(ms),
            )
        };
        let ok = "$r=[Console]::ReadLine()|ConvertFrom-Json; @{request_id=$r.request_id;kind=$r.kind;target=$r.target;status='confirmed';receipt='demo-123'}|ConvertTo-Json -Compress";
        assert_eq!(
            invoke(ok, 6000),
            PublishOutcome::Confirmed("demo-123".into())
        );
        assert_eq!(
            invoke(&ok.replace("$r.request_id", "'wrong'"), 6000),
            PublishOutcome::Unknown
        );
        let rejected = ok.replace("'confirmed';receipt='demo-123'", "'rejected'");
        assert_eq!(invoke(&rejected, 6000), PublishOutcome::Rejected);
        for invalid in [
            ok.replace("$r.target", "'wrong'"),
            ok.replace("$r.kind", "'qzone_diary'"),
            ok.replace("'demo-123'", "''"),
            ok.replace("'confirmed'", "'rejected'"),
            format!("{ok}; exit 1"),
            "exit 0".to_string(),
        ] {
            assert_eq!(invoke(&invalid, 6000), PublishOutcome::Unknown, "{invalid}");
        }
        assert_eq!(
            invoke("Start-Sleep -Seconds 3", 100),
            PublishOutcome::Unknown
        );
    }

    #[test]
    fn configured_account_must_match_confirmed_receipt() {
        let request = json!({"request_id":"abc:2","kind":"heybox_post","target":"",
            "title":"测试标题","body":"测试正文","expected_account":"123"});
        for (account, expected) in [
            ("'123'", PublishOutcome::Confirmed("fixture".into())),
            ("'456'", PublishOutcome::Unknown),
            ("$null", PublishOutcome::Unknown),
        ] {
            let script = format!(
                r#"$r=[Console]::ReadLine()|ConvertFrom-Json;
                if ($r.expected_account -ne '123') {{ exit 1 }}
                @{{request_id=$r.request_id;kind=$r.kind;target=$r.target;status='confirmed';
                receipt='fixture';account={account}}}|ConvertTo-Json -Compress"#
            );
            let mut cmd = Command::new("powershell.exe");
            cmd.args(["-NoProfile", "-NonInteractive", "-Command", &script]);
            assert_eq!(
                dispatch(cmd, request.clone(), Duration::from_secs(6)),
                expected
            );
        }
    }
}
