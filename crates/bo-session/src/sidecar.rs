//! Desktop CLI only. Never register this entry point with session, Web or model dispatch.
//! Digest approval is per launch. A native plugin runs with the user's OS privileges.
#![cfg(any(windows, target_os = "linux"))]

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

const MAX_LINE: usize = 256 * 1024;
const MAX_PROCESSES: usize = 8;
const START: Duration = Duration::from_secs(10);
const HEARTBEAT: Duration = Duration::from_secs(5);
const INTERNAL: &str = "internal: 插件进程已失联，未重试请求";
const INVALID: &str = "internal: 插件回执无效或请求 ID 不匹配";
const TIMEOUT: &str = "timeout: 插件响应超时，未重试请求";
const STOPPED: &str = "插件已停止";
const BUSY: &str = "插件正忙，请稍后再试";

type Reply = Result<Value, String>;
type Failure = &'static str;
static NEXT_ID: AtomicU64 = AtomicU64::new(2);
static SLOTS: Mutex<Vec<Arc<Slot>>> = Mutex::new(Vec::new());

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Starting,
    Running,
    Stopping,
    Stopped,
    Faulted,
}

impl Phase {
    fn finished(self) -> bool {
        matches!(self, Self::Stopped | Self::Faulted)
    }

    fn name(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Running => "running",
            Self::Stopping => "stopping",
            Self::Stopped => "stopped",
            Self::Faulted => "faulted",
        }
    }
}

struct Slot {
    dir: PathBuf,
    id: String,
    phase: Mutex<Phase>,
    error: Mutex<Option<String>>,
    done: Condvar,
    events: SyncSender<Event>,
}

impl Slot {
    fn phase(&self) -> Phase {
        *self.phase.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn cancel(&self) {
        let mut phase = self.phase.lock().unwrap_or_else(|e| e.into_inner());
        if !phase.finished() {
            *phase = Phase::Stopping;
            // Also checked on each iteration, even when the event queue is full.
            let _ = self.events.try_send(Event::Stop);
        }
    }

    fn wait(&self) -> Result<(), Failure> {
        let phase = self.phase.lock().unwrap_or_else(|e| e.into_inner());
        let (phase, _) = self
            .done
            .wait_timeout_while(phase, Duration::from_secs(2), |p| !p.finished())
            .unwrap_or_else(|e| e.into_inner());
        if phase.finished() {
            Ok(())
        } else {
            Err("插件仍在停止中")
        }
    }
}

struct Request {
    id: u64,
    deadline: Instant,
    line: Vec<u8>,
    reply: SyncSender<Reply>,
}

enum Event {
    Call(Request),
    Response(Value),
    Failed(Failure),
    Stop,
}

fn frame(id: u64, method: &str, params: &Value) -> Result<Vec<u8>, Failure> {
    let mut line = serde_json::to_vec(&json!({"id":id,"method":method,"params":params}))
        .map_err(|_| "插件请求无法编码")?;
    line.push(b'\n');
    if line.len() > MAX_LINE {
        return Err("插件请求超过 256 KiB");
    }
    Ok(line)
}

fn receive(rx: Receiver<Reply>, deadline: Instant) -> Reply {
    match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(reply) => reply,
        Err(RecvTimeoutError::Timeout) => Err(TIMEOUT.into()),
        Err(RecvTimeoutError::Disconnected) => Err(INTERNAL.into()),
    }
}

/// The caller supplies the explicit local user's trusted digest, never one from a plugin.
pub fn command(dir: &Path, req: &Value) -> Reply {
    let id = req["id"]
        .as_str()
        .filter(|s| {
            (1..=96).contains(&s.len())
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
        .ok_or("插件 ID 无效")?;
    let dir = dir.canonicalize().map_err(|_| "数据目录不可用")?;
    let op = req["op"].as_str().ok_or("缺少插件操作")?;
    if op == "sidecar_start" {
        return start(dir, id, req);
    }
    let slot = SLOTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|s| s.dir == dir && s.id == id)
        .cloned();
    match op {
        "sidecar_status" | "sidecar_stop" => {
            if op == "sidecar_stop"
                && let Some(s) = &slot
            {
                s.cancel();
                s.wait()?;
            }
            let state = slot.as_ref().map_or(Phase::Stopped, |s| s.phase());
            let error = slot
                .as_ref()
                .and_then(|s| s.error.lock().ok().and_then(|value| value.clone()));
            Ok(json!({"id":id,"state":state.name(),"error":error}))
        }
        "sidecar_call" => {
            let slot = slot
                .filter(|s| s.phase() == Phase::Running)
                .ok_or("插件未运行")?;
            let method = req["method"].as_str().ok_or("缺少插件方法")?;
            let params = &req["params"];
            if !matches!(method, "list_tools" | "call_tool" | "event") || !params.is_object() {
                return Err("插件方法或参数无效".into());
            }
            if method == "call_tool"
                && (!params["args"].is_object()
                    || !params["name"]
                        .as_str()
                        .is_some_and(|s| !s.trim().is_empty() && s.len() <= 128))
            {
                return Err("插件工具名或参数无效".into());
            }
            let ms = match req.get("timeout_ms") {
                None => 60_000,
                Some(v) => v
                    .as_u64()
                    .filter(|n| (1..=60_000).contains(n))
                    .ok_or("插件超时范围为 1～60000 毫秒")?,
            };
            let deadline = Instant::now() + Duration::from_millis(ms);
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let line = frame(id, method, params)?;
            let (reply, rx) = mpsc::sync_channel(1);
            slot.events
                .try_send(Event::Call(Request {
                    id,
                    deadline,
                    line,
                    reply,
                }))
                .map_err(|_| BUSY)?;
            receive(rx, deadline)
        }
        _ => Err("不支持的插件操作".into()),
    }
}

/// Called by the CLI's session guard on EOF, errors and normal shutdown.
pub fn stop_all(dir: &Path) {
    let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    let slots: Vec<_> = SLOTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter(|s| s.dir == dir)
        .cloned()
        .collect();
    for s in &slots {
        s.cancel();
    }
    for s in slots {
        let _ = s.wait();
    }
}

fn start(dir: PathBuf, id: &str, req: &Value) -> Reply {
    if req["trusted"] != true || req.get("args").is_some() {
        return Err("仅允许本机用户明确授权的独立可执行文件，不支持启动参数".into());
    }
    let path = PathBuf::from(req["path"].as_str().ok_or("请选择本机插件文件")?);
    let digest = req["sha256"]
        .as_str()
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or("请输入可信的 SHA-256 摘要")?
        .to_owned();
    let config = req.get("config").cloned().unwrap_or_else(|| json!({}));
    if !config.is_object() {
        return Err("插件配置必须是对象".into());
    }
    let deadline = Instant::now() + START;
    let line = frame(1, "init", &json!({"config":config}))?;
    let (reply, rx) = mpsc::sync_channel(1);
    let init = Request {
        id: 1,
        deadline,
        line,
        reply,
    };
    let (events, queue) = mpsc::sync_channel(4);
    let slot = Arc::new(Slot {
        dir,
        id: id.into(),
        phase: Mutex::new(Phase::Starting),
        error: Mutex::new(None),
        done: Condvar::new(),
        events,
    });
    {
        let mut slots = SLOTS.lock().unwrap_or_else(|e| e.into_inner());
        slots.retain(|s| !(s.dir == slot.dir && s.id == id && s.phase().finished()));
        if slots.iter().any(|s| s.dir == slot.dir && s.id == id) {
            return Err("插件正在启动、运行或停止中".into());
        }
        if slots.len() >= MAX_PROCESSES
            && let Some(i) = slots.iter().position(|s| s.phase().finished())
        {
            slots.swap_remove(i);
        }
        if slots.len() >= MAX_PROCESSES {
            return Err("插件进程已达上限".into());
        }
        let worker = slot.clone();
        thread::Builder::new()
            .name("sidecar".into())
            .spawn(move || {
                let mut active = Some(init);
                let outcome = supervise(&worker, &queue, &mut active, &path, &digest, deadline);
                let failure = outcome.err();
                let mut phase = worker.phase.lock().unwrap_or_else(|e| e.into_inner());
                let stopping = *phase == Phase::Stopping;
                *phase = if stopping {
                    Phase::Stopped
                } else {
                    Phase::Faulted
                };
                if !stopping {
                    *worker.error.lock().unwrap_or_else(|e| e.into_inner()) = failure
                        .map(str::to_owned)
                        .or_else(|| Some(INTERNAL.to_owned()));
                }
                worker.done.notify_all();
                if let Some(call) = active {
                    let _ = call.reply.try_send(Err(failure.unwrap_or(STOPPED).into()));
                }
            })
            .map_err(|_| "无法启动插件管理线程")?;
        slots.push(slot.clone());
    }
    let result = receive(rx, deadline);
    if result.is_err() {
        slot.cancel();
    }
    result
}

// Keep the approved file open through spawn. Linux addresses that descriptor directly,
// Windows denies sharing for write/delete while the approved image is being loaded.
fn executable(
    path: &Path,
    digest: &str,
    slot: &Slot,
    deadline: Instant,
) -> Result<(File, Command), Failure> {
    const FILE_ERROR: &str = "请选择可读取的本机原生可执行文件";
    if !path.is_absolute() {
        return Err(FILE_ERROR);
    }
    #[cfg(windows)]
    checked_windows_path(path)?;
    let path = path.canonicalize().map_err(|_| FILE_ERROR)?;
    #[cfg(windows)]
    checked_windows_path(&path)?;
    let name = path
        .file_stem()
        .and_then(|v| v.to_str())
        .ok_or(FILE_ERROR)?
        .to_ascii_lowercase();
    if matches!(
        name.as_str(),
        "sh" | "bash"
            | "dash"
            | "zsh"
            | "fish"
            | "ksh"
            | "busybox"
            | "cmd"
            | "powershell"
            | "pwsh"
            | "wscript"
            | "cscript"
            | "python"
            | "python3"
            | "node"
    ) {
        return Err("不能将命令解释器注册为插件");
    }
    if !path.is_file() {
        return Err(FILE_ERROR);
    }
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.share_mode(1); // FILE_SHARE_READ
    }
    let mut file = opts.open(&path).map_err(|_| FILE_ERROR)?;
    let meta = file.metadata().map_err(|_| FILE_ERROR)?;
    if !meta.is_file() {
        return Err(FILE_ERROR);
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.permissions().mode();
        if mode & 0o111 == 0 || mode & 0o6000 != 0 {
            return Err(FILE_ERROR);
        }
    }
    let mut prefix = [0; 4];
    file.read_exact(&mut prefix).map_err(|_| FILE_ERROR)?;
    #[cfg(target_os = "linux")]
    if &prefix != b"\x7fELF" {
        return Err(FILE_ERROR);
    }
    #[cfg(windows)]
    if &prefix[..2] != b"MZ" {
        return Err(FILE_ERROR);
    }
    let mut hasher = Sha256::new();
    hasher.update(prefix);
    let mut buffer = [0u8; 32 * 1024];
    loop {
        if slot.phase() == Phase::Stopping {
            return Err(STOPPED);
        }
        if Instant::now() >= deadline {
            return Err(TIMEOUT);
        }
        let n = file.read(&mut buffer).map_err(|_| FILE_ERROR)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    if !format!("{:x}", hasher.finalize()).eq_ignore_ascii_case(digest) {
        return Err("插件 SHA-256 与可信摘要不一致，已拒绝启动");
    }
    #[cfg(target_os = "linux")]
    let mut command = {
        use std::os::fd::AsRawFd;
        Command::new(format!("/proc/self/fd/{}", file.as_raw_fd()))
    };
    #[cfg(windows)]
    let mut command = Command::new(&path);
    command
        .env_clear()
        .current_dir(path.parent().ok_or(FILE_ERROR)?)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    if let Some(root) = std::env::var_os("SystemRoot") {
        command.env("SystemRoot", root);
    }
    Ok((file, command))
}

#[cfg(windows)]
fn checked_windows_path(path: &Path) -> Result<(), Failure> {
    use std::path::{Component, Prefix};
    let mut parts = path.components();
    if !matches!(parts.next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        || parts.any(|p| p.as_os_str().to_string_lossy().contains(':'))
        || !path
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case("exe"))
    {
        return Err("Windows 仅允许本机磁盘上的 .exe 插件");
    }
    Ok(())
}

struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

// Keep both blocking pipes off the supervisor. A child that never reads stdin cannot
// hold up cancellation. Only the supervisor owns the child and reaps it on every exit.
fn pipes(child: &mut Child, events: &SyncSender<Event>) -> Result<SyncSender<Vec<u8>>, Failure> {
    let mut input = child.stdin.take().ok_or(INTERNAL)?;
    let mut output = BufReader::new(child.stdout.take().ok_or(INTERNAL)?);
    let (writer, lines) = mpsc::sync_channel::<Vec<u8>>(1);
    let tx = events.clone();
    thread::Builder::new()
        .name("sidecar-in".into())
        .spawn(move || {
            for line in lines {
                if input.write_all(&line).and_then(|_| input.flush()).is_err() {
                    let _ = tx.send(Event::Failed(INTERNAL));
                    break;
                }
            }
        })
        .map_err(|_| INTERNAL)?;
    let tx = events.clone();
    thread::Builder::new()
        .name("sidecar-out".into())
        .spawn(move || {
            let mut line = Vec::new();
            loop {
                line.clear();
                match output
                    .by_ref()
                    .take(MAX_LINE as u64 + 1)
                    .read_until(b'\n', &mut line)
                {
                    Err(_) | Ok(0) => {
                        let _ = tx.send(Event::Failed(INTERNAL));
                        break;
                    }
                    Ok(n) if n > MAX_LINE || !line.ends_with(b"\n") => {
                        let _ = tx.send(Event::Failed(INVALID));
                        break;
                    }
                    _ => {}
                }
                let Ok(value) = serde_json::from_slice(&line) else {
                    let _ = tx.send(Event::Failed(INVALID));
                    break;
                };
                if tx.send(Event::Response(value)).is_err() {
                    break;
                }
            }
        })
        .map_err(|_| INTERNAL)?;
    Ok(writer)
}

fn supervise(
    slot: &Slot,
    queue: &Receiver<Event>,
    active: &mut Option<Request>,
    path: &Path,
    digest: &str,
    deadline: Instant,
) -> Result<(), Failure> {
    let (file, mut command) = executable(path, digest, slot, deadline)?;
    if slot.phase() == Phase::Stopping {
        return Err(STOPPED);
    }
    if Instant::now() >= deadline {
        return Err(TIMEOUT);
    }
    let mut child = Process(command.spawn().map_err(|_| "启动插件失败")?);
    drop(file);
    let writer = pipes(&mut child.0, &slot.events)?;
    let init = active.as_mut().ok_or(INTERNAL)?;
    writer
        .try_send(std::mem::take(&mut init.line))
        .map_err(|_| INTERNAL)?;
    let mut next_ping = Instant::now() + HEARTBEAT;
    let mut ping = None;
    loop {
        if slot.phase() == Phase::Stopping {
            if active.is_none() && ping.is_none() {
                let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
                let _ = writer.try_send(frame(id, "shutdown", &json!({}))?);
                let _ = queue.recv_timeout(Duration::from_millis(150));
            }
            return Ok(());
        }
        if child.0.try_wait().map_err(|_| INTERNAL)?.is_some() {
            return Err(INTERNAL);
        }
        let now = Instant::now();
        if active.as_ref().is_some_and(|r| r.deadline <= now) {
            return Err(TIMEOUT);
        }
        if ping.is_some() && now >= next_ping {
            return Err("timeout: 插件心跳已失联");
        }
        if ping.is_none() && active.is_none() && now >= next_ping {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            writer
                .try_send(frame(id, "ping", &json!({}))?)
                .map_err(|_| INTERNAL)?;
            ping = Some(id);
            next_ping = now + HEARTBEAT;
        }
        let mut wake = now + Duration::from_millis(250);
        if let Some(call) = active {
            wake = wake.min(call.deadline);
        }
        if active.is_none() || ping.is_some() {
            wake = wake.min(next_ping);
        }
        let event = match queue.recv_timeout(wake.saturating_duration_since(Instant::now())) {
            Ok(event) => event,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return Err(INTERNAL),
        };
        match event {
            Event::Stop => continue,
            Event::Failed(reason) => return Err(reason),
            Event::Call(mut call) => {
                if slot.phase() != Phase::Running || active.is_some() {
                    let _ = call.reply.try_send(Err(BUSY.into()));
                } else if Instant::now() >= call.deadline {
                    let _ = call.reply.try_send(Err(TIMEOUT.into()));
                } else {
                    writer
                        .try_send(std::mem::take(&mut call.line))
                        .map_err(|_| INTERNAL)?;
                    *active = Some(call);
                }
            }
            Event::Response(mut msg) => {
                let id = msg["id"].as_u64().ok_or(INVALID)?;
                // No reverse host calls or permission grants are exposed on this transport.
                let failed = msg.get("error").is_some();
                if msg.get("method").is_some() || failed == msg.get("result").is_some() {
                    return Err(INVALID);
                }
                if ping == Some(id) {
                    if failed || Instant::now() >= next_ping {
                        return Err("插件心跳失败");
                    }
                    ping = None;
                    next_ping = Instant::now() + HEARTBEAT;
                    continue;
                }
                let request = active.as_ref().filter(|r| r.id == id).ok_or(INVALID)?;
                if Instant::now() >= request.deadline {
                    return Err(TIMEOUT);
                }
                let mut phase = slot.phase.lock().unwrap_or_else(|e| e.into_inner());
                if *phase == Phase::Stopping {
                    return Err(STOPPED);
                }
                if *phase == Phase::Starting {
                    if failed {
                        return Err("插件初始化失败");
                    }
                    *phase = Phase::Running;
                }
                drop(phase);
                let result = if failed {
                    Err("插件调用失败".into())
                } else {
                    Ok(
                        json!({"id":slot.id,"state":"running","request_id":id,"result":msg["result"].take()}),
                    )
                };
                let call = active.take().ok_or(INTERNAL)?;
                let _ = call.reply.try_send(result);
                if ping.is_none() {
                    next_ping = Instant::now() + HEARTBEAT;
                }
            }
        }
    }
}
