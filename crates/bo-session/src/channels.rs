//! Bind each receiver to its own revocable platform and set of running turns.
use super::*;
use base64::Engine;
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
    let _mode = onebot::MODE.try_read().map_err(|_| "运行模式正在切换")?;
    if onebot::interaction(dir)? {
        return Err("仅交互模式不使用渠道语音模型".into());
    }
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

fn transcribe(state: &Arc<Running>, dir: &Path, bytes: &[u8]) -> Result<String, String> {
    let _read = ACCESS.try_read().map_err(|_| "正在恢复数据")?;
    let _mode = onebot::MODE.try_read().map_err(|_| "运行模式正在切换")?;
    if onebot::interaction(dir)? {
        return Err("仅交互模式不使用渠道转写模型".into());
    }
    if !Arc::ptr_eq(state, &live(dir)?) {
        return Err("渠道实例已失效".into());
    }
    let snapshot = chat::command(dir, &json!({"op":"snapshot"}))?;
    if snapshot["configured"]["stt"] != true {
        return Err("未绑定语音转文字模型".into());
    }
    let (endpoint, name) = model(dir, "stt", None, state.platform.as_ref())?;
    let data = base64::engine::general_purpose::STANDARD.encode(bytes);
    let req = json!({
        "op":"media_stt",
        "encoded_audio":true,
        "purpose":"stt",
        "data":data,
        "language":"zh-Hans"
    });
    let value = run(bo_capabilities::command(dir, &req, Some(&endpoint), &name))?;
    field(&value, "text").map(str::to_owned)
}

fn import_image(dir: &Path, bytes: &[u8]) -> Result<String, String> {
    let data = base64::engine::general_purpose::STANDARD.encode(bytes);
    let value = run(bo_capabilities::command(
        dir,
        &json!({"op":"media_import","data":data,"mime":"application/octet-stream","session":"onebot"}),
        None,
        "",
    ))?;
    field(&value, "id").map(str::to_owned)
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
    images: &[String],
) -> Result<bo_channels::MediaAnswer, String> {
    let _read = ACCESS.try_read().map_err(|_| "正在恢复数据")?;
    let _mode = onebot::MODE.try_read().map_err(|_| "运行模式正在切换")?;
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
    let req = json!({"op":"send","session_id":origin,"turn_id":id,"text":text,"images":images,"sender_qq":sender.to_string()});
    let answer = if onebot::interaction(dir)? {
        run(onebot::send_channel(dir, &req))
    } else {
        run(conversation::send(
            dir,
            &req,
            state.platform.as_ref(),
            &|_, _| {},
            true,
        ))
    };
    diagnostics::record(dir, Event::Chat, answer.is_ok());
    if !Arc::ptr_eq(state, &live(dir)?) {
        return Err("渠道已停止".into());
    }
    let answer = answer?;
    Ok(bo_channels::MediaAnswer {
        text: field(&answer, "content")?.to_owned(),
        image_description: answer["image_description"].as_str().map(str::to_owned),
    })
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
    let transcriber = state.clone();
    let result = bo_channels::start_managed_session_with_media(
        dir,
        req,
        move |path, source, text, sender, turn, images| {
            incoming(&state, path, source, text, sender, turn, images)
        },
        move |path, text| speech(&audio, path, text),
        move |path, bytes| transcribe(&transcriber, path, bytes),
        import_image,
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
