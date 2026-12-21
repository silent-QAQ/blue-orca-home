//! Local CLI only. STDIN cannot select another executable, directory or grant.
use bo_session::sidecar;
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, Read, Write},
    path::PathBuf,
};

struct Session(PathBuf);
impl Drop for Session {
    fn drop(&mut self) {
        sidecar::stop_all(&self.0);
    }
}

pub fn run(
    data: Option<PathBuf>,
    id: String,
    path: PathBuf,
    sha256: String,
    trust: bool,
) -> io::Result<()> {
    if !trust || !path.is_absolute() {
        return Err(io::Error::other("需要明确授权的绝对路径"));
    }
    let dir = super::data_dir(data)?;
    let _lease = super::backup::shared(&dir)?;
    let session = Session(dir.canonicalize()?);
    let start = json!({"op":"sidecar_start","id":id,"path":path.to_str().ok_or_else(|| io::Error::other("插件路径无效"))?,
        "sha256":sha256,"trusted":true});
    let ready = sidecar::command(&session.0, &start).map_err(io::Error::other)?;
    let mut output = io::stdout().lock();
    writeln!(output, "{ready}")?;
    output.flush()?;
    let mut input = io::stdin().lock();
    let mut line = Vec::new();
    loop {
        line.clear();
        let size = input.by_ref().take(262_145).read_until(b'\n', &mut line)?;
        if size == 0 {
            break;
        }
        if size > 262_144 {
            return Err(io::Error::other("单条请求超过 256 KiB"));
        }
        let request: Value = serde_json::from_slice(&line)
            .map_err(|_| io::Error::other("每行需要一个 JSON 对象"))?;
        let cmd = match request["op"].as_str() {
            Some("stop") => break,
            Some("status") => json!({"op":"sidecar_status","id":id}),
            Some("call") => json!({"op":"sidecar_call","id":id,"method":"call_tool",
                "params":{"name":request["name"],"args":request.get("args").cloned().unwrap_or_else(||json!({}))},
                "timeout_ms":request["timeout_ms"].as_u64().unwrap_or(30000)}),
            _ => return Err(io::Error::other("仅可使用 call、status 或 stop")),
        };
        let reply =
            sidecar::command(&session.0, &cmd).unwrap_or_else(|error| json!({"error":error}));
        writeln!(output, "{reply}")?;
        output.flush()?;
    }
    Ok(())
}
