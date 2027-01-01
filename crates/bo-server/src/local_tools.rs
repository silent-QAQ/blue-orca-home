//! Explicit per-server opt-in for the Bilibili adapter. Never executes a shell.
use std::{
    io::{Read, Write},
    path::PathBuf,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

pub fn request(request: String) -> Option<String> {
    let python = PathBuf::from(std::env::var_os("ORCA_BILI_PYTHON")?);
    let adapter = PathBuf::from(std::env::var_os("ORCA_BILI_ADAPTER")?);
    if !python.is_absolute() || !adapter.is_absolute() || request.len() > 32768 {
        return None;
    }
    let mut command = Command::new(python);
    let req: serde_json::Value = serde_json::from_str(&request).ok()?;
    let listing = req["method"] == "list_tools";
    command
        .arg("-I")
        .arg("-X")
        .arg("utf8")
        .arg(adapter)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let mut child = command.spawn().ok()?;
    let outcome = (|| {
        let mut input = child.stdin.take()?;
        input.write_all(request.as_bytes()).ok()?;
        input.write_all(b"\n").ok()?;
        drop(input);
        let output = child.stdout.take()?;
        let reader = thread::spawn(move || {
            let mut bytes = Vec::new();
            output.take(32769).read_to_end(&mut bytes).ok()?;
            (bytes.len() <= 32768).then_some(bytes)
        });
        let deadline = Instant::now() + Duration::from_secs(25);
        loop {
            if let Some(status) = child.try_wait().ok()? {
                if !status.success() {
                    return None;
                }
                let raw = String::from_utf8(reader.join().ok()??).ok()?;
                if listing {
                    let reply: serde_json::Value = serde_json::from_str(&raw).ok()?;
                    return Some(reply.get("result")?.to_string());
                }
                return Some(raw);
            }
            if Instant::now() >= deadline {
                return None;
            }
            thread::sleep(Duration::from_millis(20));
        }
    })();
    let _ = child.kill();
    let _ = child.wait();
    outcome
}
