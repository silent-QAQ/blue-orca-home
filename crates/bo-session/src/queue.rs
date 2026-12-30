use super::*;
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering},
    },
};
use tokio::sync::{Notify, oneshot};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
static QUEUE: Mutex<VecDeque<Arc<Turn>>> = Mutex::new(VecDeque::new());
static SERIAL: AtomicU64 = AtomicU64::new(1);
const MAX_ACTIVE: usize = 3;
const MAX_TOTAL: usize = 32;
const MAX_SESSION: usize = 8;
const CANCEL: &str = "本轮已停止";
type Decision = Option<Vec<String>>;
struct Approval {
    id: String,
    info: Value,
    choices: Vec<String>,
    reply: oneshot::Sender<Decision>,
}
#[derive(Default)]
struct State {
    closed: bool,
    cancelled: bool,
    active: bool,
    no_append: bool,
    parts: Vec<String>,
    count: usize,
    chars: usize,
    approval: Option<Approval>,
}
pub struct Turn {
    pub dir: PathBuf,
    pub id: String,
    pub sid: String,
    state: Mutex<State>,
    ready: Notify,
    stop: Notify,
    more: Notify,
}
pub struct Ticket(pub Arc<Turn>);
impl Drop for Ticket {
    fn drop(&mut self) {
        let mut q = lock(&QUEUE);
        q.retain(|t| !Arc::ptr_eq(t, &self.0));
        schedule(&q);
    }
}
fn schedule(q: &VecDeque<Arc<Turn>>) {
    let mut available =
        MAX_ACTIVE.saturating_sub(q.iter().filter(|t| lock(&t.state).active).count());
    for (index, t) in q.iter().enumerate() {
        if available == 0 {
            break;
        }
        if q.iter()
            .take(index)
            .any(|prior| prior.dir == t.dir && prior.sid == t.sid)
        {
            continue;
        }
        let mut st = lock(&t.state);
        if !st.active && !st.cancelled {
            st.active = true;
            available -= 1;
            t.ready.notify_one();
        }
    }
}
pub fn register(dir: &Path, id: &str, sid: &str, text: &str) -> Result<Ticket, String> {
    let n = text.chars().count();
    if n > 16000 || id.len() > 128 || sid.len() > 128 || id.is_empty() || sid.is_empty() {
        return Err("消息上限 16000 字符，请检查会话和轮次标识".into());
    }
    let mut q = lock(&QUEUE);
    if q.iter().any(|t| t.id == id) {
        return Err("此轮正在处理，请勿重复发送".into());
    }
    if q.len() >= MAX_TOTAL
        || q.iter().filter(|t| t.dir == dir && t.sid == sid).count() >= MAX_SESSION
    {
        return Err("会话队列已满，请稍后重试".into());
    }
    let turn = Arc::new(Turn {
        dir: dir.into(),
        id: id.into(),
        sid: sid.into(),
        state: Mutex::new(State {
            count: 1,
            chars: n,
            ..Default::default()
        }),
        ready: Notify::new(),
        stop: Notify::new(),
        more: Notify::new(),
    });
    q.push_back(turn.clone());
    schedule(&q);
    Ok(Ticket(turn))
}
pub fn stop(id: &str) {
    if let Some(t) = lock(&QUEUE).iter().find(|t| t.id == id) {
        let mut s = lock(&t.state);
        if !s.closed {
            s.cancelled = true;
            s.approval = None;
            t.stop.notify_one();
        }
    }
}
pub fn append(dir: &Path, id: &str, text: &str) -> Reply {
    let q = lock(&QUEUE);
    let t = q
        .iter()
        .find(|t| t.dir == dir && t.id == id)
        .ok_or("本轮已结束，请重新发送")?;
    if t.sid.starts_with("design:") {
        return Err("设计任务不接受追加消息".into());
    }
    if t.sid.starts_with("onebot:") {
        return Err("渠道来信不能从应用内追加".into());
    }
    let mut s = lock(&t.state);
    if s.no_append {
        return Err("外部 OneBot Agent 回复期间不支持追加消息".into());
    }
    if s.closed || s.cancelled {
        return Err("本轮已结束，请重新发送".into());
    }
    let n = text.chars().count();
    if n > 16000 || text.trim().is_empty() || s.count >= 128 || s.chars + n > 128000 {
        return Err("补充内容为空或超过单轮上限".into());
    }
    s.count += 1;
    s.chars += n;
    s.parts.push(text.into());
    t.more.notify_one();
    Ok(json!({"accepted":true}))
}
pub fn approvals(dir: &Path) -> Value {
    Value::Array(
        lock(&QUEUE)
            .iter()
            .filter(|t| t.dir == dir)
            .filter_map(|t| lock(&t.state).approval.as_ref().map(|a| a.info.clone()))
            .collect(),
    )
}
pub fn decide(dir: &Path, req: &Value) -> Reply {
    let id = field(req, "id")?;
    let allow = req["allow"].as_bool().ok_or("审批参数无效")?;
    let selected: Vec<String> = match req.get("approved") {
        Some(v) if allow => serde_json::from_value(v.clone()).map_err(|_| "审批权限格式无效")?,
        _ => Vec::new(),
    };
    for turn in lock(&QUEUE).iter().filter(|t| t.dir == dir) {
        let mut s = lock(&turn.state);
        let Some(a) = s.approval.as_ref().filter(|a| a.id == id) else {
            continue;
        };
        if s.cancelled || s.closed || !s.parts.is_empty() {
            return Err("审批已失效".into());
        }
        if selected.len() > a.choices.len()
            || selected
                .iter()
                .enumerate()
                .any(|(i, p)| !a.choices.contains(p) || selected[..i].contains(p))
        {
            return Err("只能选择本次申请的权限".into());
        }
        let a = s.approval.take().ok_or("审批已失效")?;
        a.reply
            .send(allow.then_some(selected))
            .map_err(|_| "审批已失效")?;
        return Ok(json!({}));
    }
    Err("审批已过期".into())
}
impl Turn {
    pub fn disallow_append(&self) {
        lock(&self.state).no_append = true;
    }

    pub fn check(&self) -> Result<(), String> {
        if lock(&self.state).cancelled {
            Err(CANCEL.into())
        } else {
            Ok(())
        }
    }
    pub async fn interruptible<T>(
        &self,
        work: impl Future<Output = Result<T, String>>,
    ) -> Result<T, String> {
        self.check()?;
        tokio::select! { biased; _=self.stop.notified()=>Err(CANCEL.into()),result=work=>result }
    }
    pub async fn wait(&self) -> Result<(), String> {
        self.interruptible(async {
            self.ready.notified().await;
            Ok(())
        })
        .await
    }
    pub fn pending(&self) -> bool {
        !lock(&self.state).parts.is_empty()
    }
    pub async fn changed(&self) {
        loop {
            if self.pending() {
                return;
            }
            self.more.notified().await;
        }
    }
    pub fn take(&self) -> Vec<String> {
        std::mem::take(&mut lock(&self.state).parts)
    }
    pub fn seal(&self) -> Result<bool, String> {
        let mut st = lock(&self.state);
        if st.cancelled {
            return Err(CANCEL.into());
        }
        if !st.parts.is_empty() {
            return Ok(false);
        }
        st.closed = true;
        Ok(true)
    }
    pub async fn ask(&self, name: &str, detail: &str) -> Result<bool, String> {
        Ok(self
            .request(name, detail, Value::Null, vec![])
            .await?
            .is_some())
    }
    pub async fn request(
        &self,
        name: &str,
        detail: &str,
        plugin: Value,
        choices: Vec<String>,
    ) -> Result<Decision, String> {
        let id = format!("{}-{}", self.id, SERIAL.fetch_add(1, Ordering::Relaxed));
        let (reply, rx) = oneshot::channel();
        let info = json!({"id":id,"name":name,"session_id":self.sid,"turn_id":self.id,
            "detail":detail,"plugin":plugin,"permissions":choices});
        {
            let mut state = lock(&self.state);
            if state.cancelled || state.closed || !state.parts.is_empty() {
                return Ok(None);
            }
            state.approval = Some(Approval {
                id,
                info,
                choices,
                reply,
            });
        }
        let result = self
            .interruptible(async {
                tokio::select! {
                    biased;
                    _ = self.changed() => Ok(None),
                    r = tokio::time::timeout(std::time::Duration::from_secs(90), rx) =>
                        Ok(r.ok().and_then(Result::ok).flatten()),
                }
            })
            .await;
        lock(&self.state).approval = None;
        result
    }
}
