//! One in-memory base64 transfer per login. A token is consumed only once.
use crate::vault::{self, Failure};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const MAX_ENCODED: usize = (4usize * 1024 * 1024).div_ceil(3) * 4;
const LIFETIME: Duration = Duration::from_secs(120);
const INVALID: Failure = "上传已过期或分片顺序有误，请重新选择文件";

struct Transfer {
    token: String,
    started: Instant,
    total: usize,
    data: String,
}

#[derive(Default)]
struct State {
    closed: bool,
    pending: Option<Transfer>,
    expiry: Option<tokio::task::AbortHandle>,
}

impl State {
    fn stop_timer(&mut self) {
        if let Some(timer) = self.expiry.take() {
            timer.abort();
        }
    }
}

#[derive(Default)]
pub struct Uploads(Arc<Mutex<State>>);

impl Uploads {
    pub fn clear(&self) {
        if let Ok(mut state) = self.0.lock() {
            state.closed = true;
            state.stop_timer();
            state.pending = None;
        }
    }

    pub(super) fn part(
        &self,
        token: Option<String>,
        offset: usize,
        total: usize,
        data: &str,
    ) -> Result<Value, Failure> {
        if !(1..=MAX_ENCODED).contains(&total)
            || !(1..=96 * 1024).contains(&data.len())
            || !total.is_multiple_of(4)
            || !data.len().is_multiple_of(4)
            || !data
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"+/=".contains(&c))
            || data.len() > total.saturating_sub(offset)
        {
            return Err("上传数据格式或大小无效");
        }
        let mut state = self.0.lock().map_err(|_| INVALID)?;
        if state.closed {
            return Err(INVALID);
        }
        if token.is_none() && offset == 0 {
            let started = Instant::now();
            let id = vault::token()?;
            let weak = Arc::downgrade(&self.0);
            // The worker runs inside the server runtime. Don't retain Login during expiry.
            let runtime = tokio::runtime::Handle::try_current().map_err(|_| INVALID)?;
            if state
                .pending
                .as_ref()
                .is_some_and(|p| p.started.elapsed() < LIFETIME)
            {
                return Err("已有文件正在上传，请稍后重试");
            }
            state.pending = Some(Transfer {
                token: id.clone(),
                started,
                total,
                data: String::with_capacity(total),
            });
            state.stop_timer();
            let task = runtime.spawn(async move {
                tokio::time::sleep_until((started + LIFETIME).into()).await;
                if let Some(slot) = weak.upgrade()
                    && let Ok(mut state) = slot.lock()
                    && state.pending.as_ref().is_some_and(|p| p.token == id)
                {
                    state.pending = None;
                }
            });
            state.expiry = Some(task.abort_handle());
        }
        let p = state.pending.as_mut().ok_or(INVALID)?;
        if p.started.elapsed() >= LIFETIME
            || p.total != total
            || p.data.len() != offset
            || (offset != 0 && token.as_ref() != Some(&p.token))
        {
            return Err(INVALID);
        }
        p.data.push_str(data);
        Ok(json!({"upload":p.token,"offset":p.data.len()}))
    }

    pub(super) fn take(&self, token: &str, cancel: bool) -> Result<String, Failure> {
        let mut state = self.0.lock().map_err(|_| INVALID)?;
        let p = state.pending.as_ref().ok_or(INVALID)?;
        if p.token != token
            || p.started.elapsed() >= LIFETIME
            || (!cancel && p.data.len() != p.total)
        {
            return Err(INVALID);
        }
        state.stop_timer();
        Ok(state.pending.take().ok_or(INVALID)?.data)
    }
}
