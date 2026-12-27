use crate::{
    HANDLER,
    protocol::{Config, Delivery, Format, Reply},
    transport,
};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    thread,
    time::Duration,
};
use tokio::sync::{mpsc, oneshot};

struct Service {
    dir: PathBuf,
    shared: Shared,
    stop: Option<oneshot::Sender<()>>,
    retry: mpsc::Sender<u64>,
    worker: Option<thread::JoinHandle<()>>,
}

static SERVICE: Mutex<Option<Service>> = Mutex::new(None);
pub(crate) type Shared = Arc<Mutex<State>>;

struct Receipt {
    id: u64,
    status: String,
    reason: String,
    retry: Option<Delivery>,
}

#[derive(Default)]
pub(crate) struct State {
    mode: &'static str,
    voice: bool,
    pub bot: Option<u64>,
    pub error: &'static str,
    pub managed: bool,
    history: VecDeque<Receipt>,
}

pub(crate) fn lock(shared: &Shared) -> MutexGuard<'_, State> {
    shared.lock().unwrap_or_else(|e| e.into_inner())
}

impl State {
    fn recover(dir: &Path, config: Option<&Config>, managed: bool) -> Result<Self, String> {
        let mut state = State {
            managed,
            ..State::default()
        };
        let rows = if config.is_some() {
            bo_storage::chat::delivery::recover(dir)?
        } else {
            bo_storage::chat::delivery::stopped(dir)?
        };
        for row in rows.into_iter().rev() {
            let retry = if managed && row.status == "delivery_failure" {
                config
                    .and_then(|cfg| cfg.restore_target(&row.source))
                    .zip(row.candidate)
                    .map(|((bot, peer), text)| Delivery {
                        reply: Reply { bot, peer, text },
                        format: row.voice.map(Format::Voice).unwrap_or(Format::Managed),
                        image_description: None,
                    })
            } else {
                None
            };
            state.history.push_back(Receipt {
                id: row.id,
                status: row.status,
                reason: row.reason,
                retry,
            });
        }
        Ok(state)
    }

    pub fn reserve(&mut self, id: u64) {
        if self.history.len() == 32 {
            // At most one active send plus eight queued retries.
            if let Some(i) = self.history.iter().position(|r| r.status != "pending") {
                self.history.remove(i);
            }
        }
        self.history.push_back(Receipt {
            id,
            status: "pending".into(),
            reason: "正在生成".into(),
            retry: None,
        });
    }

    pub fn update(
        &mut self,
        id: u64,
        status: &'static str,
        reason: &'static str,
        retry: Option<Delivery>,
    ) {
        if let Some(r) = self.history.iter_mut().find(|r| r.id == id) {
            r.status = status.into();
            r.reason = reason.into();
            r.retry = retry;
        }
    }

    pub fn start_retry(&mut self, id: u64, bot: u64) -> Option<Delivery> {
        let row = self.history.iter_mut().find(|r| r.id == id)?;
        if row.retry.as_ref()?.reply.bot != bot {
            row.status = "delivery_failure".into();
            row.reason = "机器人身份变化，已取消重试".into();
            return None;
        }
        row.reason = "正在重试".into();
        row.retry.take()
    }

    fn snapshot(&self, running: bool) -> Value {
        let receipts: Vec<_> = self.history.iter().rev().map(|r| json!({
            "deliveryId":r.id, "status":r.status, "reason":r.reason,
            "retryable":running && r.status == "delivery_failure" && r.retry.as_ref().is_some_and(|p| Some(p.reply.bot) == self.bot)
        })).collect();
        let mut snapshot = json!({"running":running,"connected":running && self.bot.is_some(), "mode":self.mode,
            "botId":self.bot.map(|n|n.to_string()).unwrap_or_default(),"error":self.error,"receipts":receipts});
        if running && self.voice {
            snapshot["voiceReplies"] = Value::Bool(true);
        }
        snapshot
    }

    fn stopped(&mut self) {
        self.bot = None;
        for row in &mut self.history {
            row.retry = None;
            if row.status == "pending" {
                row.status = "uncertain".into();
                row.reason = "渠道已停止，不自动重发".into();
            }
        }
    }
}

impl Service {
    fn start(
        dir: &Path,
        config: Config,
        managed: bool,
        handler: Option<Arc<crate::Handler>>,
        voice: bool,
        transcriber: Option<Arc<crate::Transcriber>>,
        image_importer: Option<Arc<crate::ImageImporter>>,
    ) -> Result<Self, String> {
        let handler = handler
            .or_else(|| HANDLER.get().cloned())
            .ok_or("对话处理器尚未注册")?;
        bo_storage::initialize(dir).map_err(|e| e.to_string())?;
        let shared = Arc::new(Mutex::new(State {
            mode: if config.url.is_some() {
                "forward"
            } else {
                "reverse"
            },
            voice,
            ..State::recover(dir, Some(&config), managed)?
        }));
        let state = shared.clone();
        let root = dir.to_owned();
        let (stop, stopped) = oneshot::channel();
        let (retry, rx) = mpsc::channel(8);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .max_blocking_threads(2)
            .enable_all()
            .build()
            .map_err(|_| "渠道运行环境不可用")?;
        let worker = thread::Builder::new().name("onebot".into()).spawn(move || {
            runtime.block_on(async {
                tokio::select! {
                    biased;
                    _ = stopped => (),
                    error = transport::serve(root, config, handler, transcriber, image_importer, state.clone(), rx) => lock(&state).error = error,
                }
            });
            lock(&state).stopped();
            // Already-running synchronous model work may finish, but never receives a socket.
            runtime.shutdown_timeout(Duration::from_millis(100));
        }).map_err(|_| "无法启动渠道线程")?;
        Ok(Self {
            dir: dir.into(),
            shared,
            stop: Some(stop),
            retry,
            worker: Some(worker),
        })
    }

    fn running(&self) -> bool {
        self.worker
            .as_ref()
            .is_some_and(|worker| !worker.is_finished())
    }

    fn stop(&mut self) {
        if let Some(tx) = self.stop.take() {
            let _ = tx.send(());
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        lock(&self.shared).stopped();
    }
}

pub(crate) fn command(
    dir: &Path,
    req: &Value,
    handler: Option<Arc<crate::Handler>>,
    voice: bool,
    managed: bool,
) -> Result<Value, String> {
    command_with_media(dir, req, handler, voice, managed, None, None)
}

pub(crate) fn command_with_media(
    dir: &Path,
    req: &Value,
    handler: Option<Arc<crate::Handler>>,
    voice: bool,
    managed: bool,
    transcriber: Option<Arc<crate::Transcriber>>,
    image_importer: Option<Arc<crate::ImageImporter>>,
) -> Result<Value, String> {
    let mut slot = SERVICE.lock().map_err(|_| "渠道状态不可用")?;
    let op = req["op"].as_str().unwrap_or_default();
    if op == "channel_start" {
        if slot.as_ref().is_some_and(Service::running) {
            return Err("已有渠道运行，请先停止".into());
        }
        *slot = Some(Service::start(
            dir,
            Config::parse(req)?,
            managed,
            handler,
            voice,
            transcriber,
            image_importer,
        )?);
    }
    let mut local = slot.as_mut().filter(|s| s.dir == dir);
    match op {
        "channel_stop" => {
            if let Some(s) = local.as_deref_mut() {
                s.stop();
            }
        }
        "channel_retry" => {
            let s = local
                .as_deref()
                .filter(|s| s.running())
                .ok_or("渠道未启动")?;
            let id = req["deliveryId"].as_u64().ok_or("回执编号无效")?;
            let mut state = lock(&s.shared);
            let bot = state.bot.ok_or("渠道尚未连接")?;
            let row = state
                .history
                .iter_mut()
                .find(|r| {
                    r.id == id
                        && r.status == "delivery_failure"
                        && r.retry
                            .as_ref()
                            .is_some_and(|delivery| delivery.reply.bot == bot)
                })
                .ok_or("当前回执不允许重试")?;
            s.retry.try_send(id).map_err(|_| "重试队列繁忙")?;
            row.status = "pending".into();
            row.reason = "重试已排队".into();
        }
        "channel_start" | "channel_status" => (),
        _ => return Err("不支持的渠道操作".into()),
    }
    if local.as_ref().is_none_or(|s| !s.running()) && dir.join("orca.sqlite3").exists() {
        let mut state = State::recover(dir, None, false)?;
        if let Some(service) = local {
            let old = lock(&service.shared);
            state.mode = old.mode;
            state.error = old.error;
        }
        return Ok(state.snapshot(false));
    }
    Ok(local.map_or_else(
        || State::default().snapshot(false),
        |s| lock(&s.shared).snapshot(s.running()),
    ))
}
