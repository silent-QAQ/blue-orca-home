//! Bind each receiver to its own revocable platform and set of running turns.
use super::*;
use bo_storage::diagnostics::{self, Event};
use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{Mutex, Weak},
};

struct Running {
    dir: PathBuf,
    platform: Arc<dyn Platform>,
    ids: Mutex<HashSet<String>>,
    speech_model: Option<String>,
    stopped: tokio::sync::watch::Sender<bool>,
}
static CURRENT: Mutex<Option<Weak<Running>>> = Mutex::new(None);
// Serialize starts/stops without holding CURRENT across a blocking worker join.
static LIFECYCLE: Mutex<()> = Mutex::new(());

fn bound_speech(dir: &Path) -> Result<String, String> {
    let snap = chat::command(dir, &json!({"op":"snapshot"}))?;
    let id = snap["bindings"]["tts"]
        .as_str()
        .filter(|id| {
            snap["models"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|row| row["id"].as_str() == Some(*id)))
        })
        .ok_or("请先绑定可用的语音合成模型")?;
    Ok(id.to_owned())
}

fn speech(state: &Arc<Running>, dir: &Path, text: &str) -> Result<String, String> {
    let _read = ACCESS.try_read().map_err(|_| "正在恢复数据")?;
    let mut stop = state.stopped.subscribe();
    let model_id = state.speech_model.as_deref().ok_or("未启用语音回复")?;
    if *stop.borrow() || !Arc::ptr_eq(state, &live(dir)?) || bound_speech(dir)? != model_id {
        return Err("渠道或语音模型已变更".into());
    }
    let (endpoint, name) = model(dir, "tts", Some(model_id), state.platform.as_ref())?;
    let req = json!({"op":"media_tts","purpose":"tts","text":text});
    let value = run(async {
        if *stop.borrow_and_update() {
            return Err("渠道已停止".into());
        }
        tokio::select! {
            biased;
            _ = stop.changed() => Err("渠道已停止".into()),
            output = bo_capabilities::command(dir, &req, Some(&endpoint), &name) => output,
        }
    })?;
    if !Arc::ptr_eq(state, &live(dir)?) || bound_speech(dir)? != model_id {
        return Err("渠道或语音模型已变更".into());
    }
    Ok(field(&value, "id")?.to_owned())
}

struct Inbound(Arc<Running>, String);
impl Drop for Inbound {
    fn drop(&mut self) {
        self.0
            .ids
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.1);
    }
}

fn live(dir: &Path) -> Result<Arc<Running>, String> {
    CURRENT
        .lock()
        .map_err(|_| "渠道状态不可用")?
        .as_ref()
        .and_then(Weak::upgrade)
        .filter(|state| state.dir == dir)
        .ok_or_else(|| "渠道已停止".into())
}

// Run immediately after queue registration to close the stop-before-register gap.
pub fn registered(dir: &Path, id: &str) -> Result<(), String> {
    let state = live(dir)?;
    if !state.ids.lock().map_err(|_| "渠道状态不可用")?.contains(id) {
        return Err("渠道实例已切换".into());
    }
    Ok(())
}

fn incoming(
    state: &Arc<Running>,
    dir: &Path,
    origin: &str,
    text: &str,
    sender: u64,
    turn: &str,
) -> Result<String, String> {
    let _read = ACCESS.try_read().map_err(|_| "正在恢复数据")?;
    if !Arc::ptr_eq(state, &live(dir)?) {
        return Err("渠道实例已失效".into());
    }
    let id = turn.to_owned();
    state
        .ids
        .lock()
        .map_err(|_| "渠道状态不可用")?
        .insert(id.clone());
    let _turn = Inbound(state.clone(), id.clone());
    let req = json!({"op":"send","session_id":origin,"turn_id":id,"text":text,"sender_qq":sender.to_string()});
    let answer = run(conversation::send(
        dir,
        &req,
        state.platform.as_ref(),
        &|_, _| {},
        true,
    ));
    diagnostics::record(dir, Event::Chat, answer.is_ok());
    if !Arc::ptr_eq(state, &live(dir)?) {
        return Err("渠道已停止".into());
    }
    Ok(field(&answer?, "content")?.to_owned())
}

pub fn channel(dir: &Path, req: &Value, platform: Arc<dyn Platform>) -> Reply {
    let _read = ACCESS.try_read().map_err(|_| "正在恢复数据")?;
    let speech_model = if req["voiceReplies"] == true {
        Some(bound_speech(dir)?)
    } else {
        None
    };
    let _operation = LIFECYCLE.lock().map_err(|_| "渠道状态不可用")?;
    let mut current = CURRENT.lock().map_err(|_| "渠道状态不可用")?;
    let state = Arc::new(Running {
        dir: dir.into(),
        platform,
        ids: Mutex::new(HashSet::new()),
        speech_model,
        stopped: tokio::sync::watch::channel(false).0,
    });
    let lease = Arc::downgrade(&state);
    let audio = state.clone();
    let result = bo_channels::start_managed_session(
        dir,
        req,
        move |path, source, text, sender, turn| incoming(&state, path, source, text, sender, turn),
        move |path, text| speech(&audio, path, text),
    );
    if result.is_ok() {
        *current = Some(lease);
    }
    drop(current);
    diagnostics::record(dir, Event::Channel, result.is_ok());
    result
}

pub fn control(dir: &Path, req: &Value) -> Reply {
    if req["op"] != "channel_stop" {
        return bo_channels::command(dir, req);
    }
    let _operation = LIFECYCLE.lock().map_err(|_| "渠道状态不可用")?;
    let mut current = CURRENT.lock().map_err(|_| "渠道状态不可用")?;
    if let Some(state) = current
        .as_ref()
        .and_then(Weak::upgrade)
        .filter(|s| s.dir == dir)
    {
        *current = None;
        state.stopped.send_replace(true);
        let ids = state.ids.lock().unwrap_or_else(|err| err.into_inner());
        for id in ids.iter() {
            queue::stop(id);
        }
    }
    drop(current);
    bo_channels::command(dir, req)
}
