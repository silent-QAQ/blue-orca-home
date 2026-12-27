//! Core Wasm ABI v1 candidate. No WASI, no start section. Each call owns a
//! fresh Store, dropped on success or trap. Guest exports memory (>=1 page)
//! and run(tool_index:i32, input_len:i32)->i32. Input at 32768, output at 0,
//! both UTF-8. Result >=0 is output bytes, -1 means missing, other negatives
//! mean tool failure. `bo.{kv_get,kv_set,kv_delete,config_get}` take four i32
//! (key ptr/len, data ptr/len or destination ptr/capacity) and return bytes,
//! 0 for writes, -1 for missing. `bo.http_request(url_ptr, url_len, out_ptr,
//! capacity) -> i32` performs one anonymous HTTPS GET per run, returning the
//! raw byte count. Each host requires the exact `net:https://host` grant.
//! Policy errors trap and discard staged writes.
use crate::{
    Error, LiveGrant, Result,
    package::{Manifest, Settings},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, OnceLock, mpsc},
    time::{Duration, Instant},
};
use wasmi::{
    Caller, Config, Engine, Linker, Memory, Module, Store, StoreLimits, StoreLimitsBuilder,
    core::TrapCode,
};

pub type Kv = BTreeMap<String, Vec<u8>>;
const INPUT: usize = 32768;
const MAX_VALUE: usize = 16 * 1024;
const MAX_CALLS: u16 = 64;
const MP: &str = "插件内存超限或地址无效";
const DENIED: &str = "插件权限不足，请检查声明、用户授权和本次许可";
const TIMEOUT: &str = "插件执行超时";
const BAD_ABI: &str = "插件不符合 Core Wasm ABI v1";
const HTTP_FAILED: &str = "插件公网请求失败，请检查地址或网络";
const HTTP_SIZE: &str = "插件网络响应超过大小限制";
const HTTP_TIMEOUT: &str = "插件网络请求超时";

#[derive(Default)]
pub struct Invocation {
    pub kv: Kv,
    pub(super) arguments: Value,
    pub(super) plugin: Value,
    pub settings: Settings,
    pub grants: Vec<String>,
    pub session: Vec<String>,
    pub(super) live: Option<Arc<LiveGrant>>,
    pub(super) requested: bool,
}
struct State {
    limits: StoreLimits,
    declared: Vec<String>,
    data: Invocation,
    deadline: Instant,
    remaining: u16,
    failure: Option<Error>,
}
impl State {
    fn begin_call(&mut self) -> Result<()> {
        if Instant::now() >= self.deadline {
            return Err(Error(TIMEOUT));
        }
        self.remaining = self
            .remaining
            .checked_sub(1)
            .ok_or(Error("宿主调用次数超限"))?;
        if self
            .data
            .live
            .as_ref()
            .is_some_and(|grant| !grant.current())
        {
            return Err(Error(DENIED));
        }
        Ok(())
    }
    fn allowed(&self, permission: &str) -> bool {
        [&self.declared, &self.data.grants, &self.data.session]
            .into_iter()
            .all(|set| set.iter().any(|p| p == permission))
    }
    fn authorize(&mut self, permission: &str) -> Result<()> {
        self.begin_call()?;
        if !self.allowed(permission) {
            return Err(Error(DENIED));
        }
        Ok(())
    }
}

// The synchronous Wasm caller waits on its bounded worker. A shared runtime
// bounds DNS workers even if a system resolver outlives the guest deadline.
fn fetch(state: &mut State, url: String, cap: usize) -> Result<Vec<u8>> {
    use bo_capabilities::{PluginHttpError, plugin_https_get};
    use tokio::runtime::{Builder, Runtime};
    static NETWORK: OnceLock<Option<Runtime>> = OnceLock::new();
    state.begin_call()?;
    let live = state.data.live.clone().ok_or(Error(DENIED))?;
    let domains: Vec<String> = state
        .declared
        .iter()
        .filter(|p| state.allowed(p))
        .filter_map(|p| p.strip_prefix("net:https://").map(str::to_owned))
        .collect();
    if domains.is_empty() || state.data.requested {
        return Err(Error(DENIED));
    }
    state.data.requested = true;
    let rt = NETWORK
        .get_or_init(|| {
            Builder::new_multi_thread()
                .worker_threads(1)
                .max_blocking_threads(4)
                .enable_all()
                .build()
                .ok()
        })
        .as_ref()
        .ok_or(Error(HTTP_FAILED))?;
    let deadline = state.deadline;
    let (send, receive) = mpsc::sync_channel(1);
    let check = live.clone();
    let task = rt.spawn(async move {
        let response = plugin_https_get(&url, cap, |host| {
            domains.iter().any(|d| d == host) && check.current() && Instant::now() < deadline
        })
        .await;
        let _ = send.send(response);
    });
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            task.abort();
            return Err(Error(HTTP_TIMEOUT));
        }
        let received = receive.recv_timeout(left.min(Duration::from_millis(100)));
        if !live.current() {
            task.abort();
            return Err(Error(DENIED));
        }
        if Instant::now() >= deadline {
            task.abort();
            return Err(Error(HTTP_TIMEOUT));
        }
        match received {
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err(Error(HTTP_FAILED)),
            Ok(response) => {
                return response.map_err(|err| {
                    Error(match err {
                        PluginHttpError::Denied => DENIED,
                        PluginHttpError::TooLarge => HTTP_SIZE,
                        PluginHttpError::Timeout => HTTP_TIMEOUT,
                        PluginHttpError::Failed => HTTP_FAILED,
                    })
                });
            }
        }
    }
}

fn memory(c: &Caller<'_, State>) -> Result<Memory> {
    c.get_export("memory")
        .and_then(|e| e.into_memory())
        .ok_or(Error(BAD_ABI))
}

const IMPORTS: &[&str] = &[
    "argument_get",
    "kv_get",
    "kv_set",
    "kv_delete",
    "config_get",
    "http_request",
    "host_query",
    "kv_keys",
    "kv_size",
    "config_keys",
    "permission_check",
    "estimate_tokens",
];
const QUERIES: &[&str] = &[
    "api",
    "platform",
    "plugin",
    "clock",
    "limits",
    "permissions",
    "kv_usage",
];

pub(super) fn api() -> Value {
    json!({"api":1,"revision":3,"runtime":"core-wasm","imports":IMPORTS,"queries":QUERIES,
        "tools":{"input_formats":["text","json"],"fields":["string","integer","number","boolean"],
            "max_fields":crate::arguments::MAX_FIELDS,"input_bytes":crate::arguments::MAX_INPUT,
            "scoped_permissions":true,"agent_opt_out":true},
        "limits":{"calls":MAX_CALLS,"value_bytes":MAX_VALUE,"input_offset":INPUT,"output_bytes":INPUT,
            "kv_keys":128,"kv_bytes":65536,"memory_bytes":8388608,"fuel":2000000,"timeout_ms":2000}})
}

fn query(state: &State, key: &str) -> Result<Option<Value>> {
    let data = &state.data;
    Ok(Some(match key {
        "api" => api(),
        "platform" => {
            json!({"os":std::env::consts::OS,"arch":std::env::consts::ARCH,"version":env!("CARGO_PKG_VERSION")})
        }
        "plugin" => data.plugin.clone(),
        "clock" => {
            json!({"unix_ms":std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis()})
        }
        "limits" => {
            json!({"calls_left":state.remaining,"ms_left":state.deadline.saturating_duration_since(Instant::now()).as_millis()})
        }
        "permissions" => json!(
            state
                .declared
                .iter()
                .filter(|p| state.allowed(p))
                .collect::<Vec<_>>()
        ),
        "kv_usage" if state.allowed("kv") => {
            json!({"keys":data.kv.len(),"bytes":data.kv.values().map(Vec::len).sum::<usize>()})
        }
        "kv_usage" => return Err(Error(DENIED)),
        _ => return Ok(None),
    }))
}

fn host(c: &mut Caller<'_, State>, op: &str, k: i32, n: i32, p: i32, len: i32) -> Result<i32> {
    if op == "http_request" {
        if !(1..=8192).contains(&n) || !(1..=MAX_VALUE as i32).contains(&len) {
            return Err(Error(HTTP_SIZE));
        }
        let mem = memory(c)?;
        let bytes = mem.data(&*c);
        let source = bytes
            .get(k as usize..)
            .and_then(|b| b.get(..n as usize))
            .ok_or(Error(MP))?;
        let url = std::str::from_utf8(source)
            .map_err(|_| Error(HTTP_FAILED))?
            .to_owned();
        if bytes.len().saturating_sub(p as usize) < len as usize {
            return Err(Error(MP));
        }
        let data = fetch(c.data_mut(), url, len as usize)?;
        mem.write(c, p as usize, &data).map_err(|_| Error(MP))?;
        return Ok(data.len() as i32);
    }
    match op {
        "host_query" | "permission_check" | "estimate_tokens" | "argument_get" => {
            c.data_mut().begin_call()?
        }
        "config_get" | "config_keys" => c.data_mut().authorize("config")?,
        _ => c.data_mut().authorize("kv")?,
    }
    let max = match op {
        "estimate_tokens" => MAX_VALUE as i32,
        "permission_check" => 320,
        _ => 96,
    };
    let min = if matches!(op, "kv_keys" | "config_keys" | "estimate_tokens") {
        0
    } else {
        1
    };
    if !(min..=max).contains(&n) || !(0..=MAX_VALUE as i32).contains(&len) {
        return Err(Error("插件键值长度超限"));
    }
    let mem = memory(c)?;
    let mut raw = vec![0; n as usize];
    mem.read(&*c, k as usize, &mut raw).map_err(|_| Error(MP))?;
    let key = String::from_utf8(raw).map_err(|_| Error("插件键编码错误"))?;
    match op {
        "argument_get" => {
            let Some(value) = c.data().data.arguments.get(&key) else {
                return Ok(-1);
            };
            let encoded = match value {
                Value::String(s) => s.as_bytes().to_vec(),
                _ => serde_json::to_vec(value)?,
            };
            if encoded.len() > len as usize {
                return Ok(-2);
            }
            mem.write(c, p as usize, &encoded).map_err(|_| Error(MP))?;
            Ok(encoded.len() as i32)
        }
        "permission_check" => Ok(i32::from(c.data().allowed(&key))),
        "estimate_tokens" => {
            let ascii = key.bytes().filter(u8::is_ascii).count();
            Ok((key.chars().count() - ascii + ascii.div_ceil(4) + 4) as i32)
        }
        "kv_size" => Ok(c.data().data.kv.get(&key).map_or(-1, |v| v.len() as i32)),
        "host_query" | "kv_keys" | "config_keys" => {
            let data = &c.data().data;
            let value = match op {
                "kv_keys" => json!(
                    data.kv
                        .keys()
                        .filter(|k| k.starts_with(&key))
                        .collect::<Vec<_>>()
                ),
                "config_keys" => json!(
                    data.settings
                        .keys()
                        .filter(|k| k.starts_with(&key))
                        .collect::<Vec<_>>()
                ),
                _ => match query(c.data(), &key)? {
                    Some(v) => v,
                    None => return Ok(-1),
                },
            };
            let bytes = serde_json::to_vec(&value)?;
            if bytes.len() > len as usize {
                return Ok(-2);
            }
            mem.write(c, p as usize, &bytes).map_err(|_| Error(MP))?;
            Ok(bytes.len() as i32)
        }
        "kv_set" => {
            let mut value = vec![0; len as usize];
            mem.read(&*c, p as usize, &mut value)
                .map_err(|_| Error(MP))?;
            let kv = &mut c.data_mut().data.kv;
            kv.insert(key, value);
            if kv.len() > 128 || kv.values().map(Vec::len).sum::<usize>() > 65536 {
                return Err(Error("插件存储配额已满"));
            }
            Ok(0)
        }
        "kv_delete" => {
            c.data_mut().data.kv.remove(&key);
            Ok(0)
        }
        "kv_get" | "config_get" => {
            let data = &c.data().data;
            let value = if op == "kv_get" {
                data.kv.get(&key).cloned()
            } else {
                data.settings.get(&key).map(|s| s.as_bytes().to_vec())
            };
            let Some(value) = value else { return Ok(-1) };
            if value.len() > len as usize {
                return Err(Error(MP));
            }
            mem.write(c, p as usize, &value).map_err(|_| Error(MP))?;
            Ok(value.len() as i32)
        }
        _ => Err(Error(DENIED)),
    }
}

// `None` performs a dry link and validates export types without running guest code.
pub fn execute(
    manifest: &Manifest,
    wasm: &[u8],
    data: Invocation,
    call: Option<(i32, &str)>,
) -> Result<(String, Kv)> {
    let mut cfg = Config::default();
    cfg.consume_fuel(true);
    let engine = Engine::new(&cfg);
    let module = Module::new(&engine, wasm).map_err(|_| Error("Core Wasm 模块损坏或格式不支持"))?;
    let mut linker = Linker::<State>::new(&engine);
    for &op in IMPORTS {
        if op == "http_request" && !manifest.permissions.iter().any(|p| p.starts_with("net:")) {
            continue;
        }
        linker
            .func_wrap(
                "bo",
                op,
                move |mut caller: Caller<'_, State>,
                      k: i32,
                      n: i32,
                      p: i32,
                      len: i32|
                      -> std::result::Result<i32, wasmi::Error> {
                    host(&mut caller, op, k, n, p, len).map_err(|e| {
                        caller.data_mut().failure = Some(e);
                        wasmi::Error::new("host call failed")
                    })
                },
            )
            .map_err(|_| Error(BAD_ABI))?;
    }
    let mut data = data;
    data.plugin = json!({"id":manifest.id,"version":manifest.version,"name":manifest.name,
        "tool":call.and_then(|(idx,_)|manifest.tools.get(idx as usize)).map(|tool|&tool.name)});
    let state = State {
        limits: StoreLimitsBuilder::new()
            .memory_size(8 * 1024 * 1024)
            .table_elements(4096)
            .memories(1)
            .tables(1)
            .instances(1)
            .trap_on_grow_failure(true)
            .build(),
        deadline: Instant::now() + Duration::from_secs(2),
        remaining: MAX_CALLS,
        failure: None,
        data,
        declared: call
            .and_then(|(idx, _)| manifest.tools.get(idx as usize))
            .and_then(|tool| tool.permissions.as_ref())
            .unwrap_or(&manifest.permissions)
            .clone(),
    };
    let mut store = Store::new(&engine, state);
    store.limiter(|state| &mut state.limits);
    store.set_fuel(2_000_000).map_err(|_| Error(BAD_ABI))?;
    let instance = linker
        .instantiate(&mut store, &module)
        .map_err(|_| Error("插件导入被拒绝或初始内存超限"))?
        .ensure_no_start(&mut store)
        .map_err(|_| Error("插件不允许启动函数"))?;
    let run = instance
        .get_typed_func::<(i32, i32), i32>(&store, "run")
        .map_err(|_| Error(BAD_ABI))?;
    let mem = instance
        .get_memory(&store, "memory")
        .ok_or(Error(BAD_ABI))?;
    if mem.data(&store).len() < 65536 {
        return Err(Error(MP));
    }
    let Some((index, input)) = call else {
        return Ok((String::new(), Kv::new()));
    };
    if input.len() > crate::arguments::MAX_INPUT {
        return Err(Error("插件输入过长"));
    }
    mem.write(&mut store, INPUT, input.as_bytes())
        .map_err(|_| Error(MP))?;
    let size = run
        .call(&mut store, (index, input.len() as i32))
        .map_err(|trap| {
            store
                .data()
                .failure
                .unwrap_or_else(|| match trap.as_trap_code() {
                    Some(TrapCode::OutOfFuel) => Error("插件执行预算耗尽"),
                    Some(TrapCode::MemoryOutOfBounds | TrapCode::GrowthOperationLimited) => {
                        Error(MP)
                    }
                    _ => Error("插件执行异常"),
                })
        })?;
    if Instant::now() >= store.data().deadline {
        return Err(Error(TIMEOUT));
    }
    if size < 0 {
        return Err(Error(if size == -1 {
            "插件未找到数据"
        } else {
            "插件工具执行失败"
        }));
    }
    if size as usize > INPUT {
        return Err(Error("插件输出超限"));
    }
    let out = std::str::from_utf8(&mem.data(&store)[..size as usize])
        .map_err(|_| Error("插件输出非 UTF-8"))?
        .to_owned();
    Ok((out, store.into_data().data.kv))
}

pub fn recoverable(error: Error) -> bool {
    matches!(
        error.0,
        DENIED
            | HTTP_FAILED
            | HTTP_SIZE
            | HTTP_TIMEOUT
            | "插件未找到数据"
            | "插件工具执行失败"
            | "插件输入过长"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expiration_host_budget_and_missing_declaration() {
        let mut state = State {
            limits: StoreLimitsBuilder::new().build(),
            declared: vec![],
            data: Invocation {
                grants: vec!["kv".into()],
                session: vec!["kv".into()],
                ..Default::default()
            },
            deadline: Instant::now() + Duration::from_secs(5),
            remaining: 2,
            failure: None,
        };
        assert_eq!(state.authorize("kv").unwrap_err().0, DENIED);
        state.declared.push("kv".into());
        state.authorize("kv").unwrap();
        assert_eq!(state.authorize("kv").unwrap_err().0, "宿主调用次数超限");
        state.deadline = Instant::now();
        assert_eq!(state.authorize("kv").unwrap_err().0, TIMEOUT);
    }
}
