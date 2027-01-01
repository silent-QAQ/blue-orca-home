#![forbid(unsafe_code)]

mod api;
mod channel;
mod lan;
mod local_tools;
mod publish;
mod town;
mod vault;
pub use lan::LanServer;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, Extension, Request, State},
    http::{HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use reqwest::{Client as HttpClient, Url};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    convert::Infallible,
    io,
    net::Ipv4Addr,
    path::PathBuf,
    sync::{Arc, Mutex, Weak},
};
use tokio::{
    net::TcpListener,
    sync::{Semaphore, mpsc},
    task::spawn_blocking,
};
use tokio_stream::{StreamExt, wrappers::ReceiverStream};
use vault::{Failure, Vault};
use zeroize::Zeroizing;

pub const DEFAULT_PORT: u16 = 9270;
const BUSY: Failure = "本机服务繁忙，请稍后再试";
const INVALID: Failure = "请求格式无效";
type App = Arc<Console>;
type ApiResult = Result<Response, (StatusCode, Json<Value>)>;

struct Console {
    secure: bool,
    local_publish: bool,
    closing: AtomicBool,
    attempts: Mutex<std::collections::VecDeque<Instant>>,
    host: String,
    origin: String,
    cookie_name: String,
    dir: PathBuf,
    session: Mutex<Option<Arc<Login>>>,
    channel: Mutex<()>,
    unlock: Arc<Semaphore>,
    tasks: Arc<Semaphore>,
    streams: Arc<Semaphore>,
    town_http: HttpClient,
}

impl Console {
    fn cookie_attributes(&self) -> &'static str {
        if self.secure {
            "Path=/; Secure; HttpOnly; SameSite=Strict"
        } else {
            "Path=/api/; HttpOnly; SameSite=Strict"
        }
    }
}

struct Login {
    vault: Vault,
    uploads: api::Uploads,
    revoked: AtomicBool,
    cookie: String,
    csrf: String,
    active: Mutex<HashMap<String, Arc<tokio::sync::Notify>>>,
    town: Mutex<Option<TownSession>>,
    town_requests: Semaphore,
    town_streams: Arc<Semaphore>,
}

struct PlanKey(Weak<Login>);

impl bo_session::Platform for PlanKey {
    fn seal(&self, context: Vec<u8>, plaintext: Vec<u8>) -> Option<Vec<u8>> {
        let login = self.0.upgrade()?;
        if login.revoked.load(Ordering::Acquire) {
            return None;
        }
        bo_session::Platform::seal(&login.vault, context, plaintext)
    }

    fn decrypt(&self, context: Vec<u8>, envelope: Vec<u8>) -> Option<Vec<u8>> {
        let login = self.0.upgrade()?;
        if login.revoked.load(Ordering::Acquire) {
            return None;
        }
        bo_session::Platform::decrypt(&login.vault, context, envelope)
    }
}

fn start_plan_worker(app: App, login: &Arc<Login>) {
    let weak = Arc::downgrade(login);
    let dir = app.dir.clone();
    tokio::spawn(async move {
        let key = Arc::new(PlanKey(weak.clone()));
        loop {
            let Some(owner) = weak.upgrade() else { break };
            if owner.revoked.load(Ordering::Acquire) {
                break;
            }
            let worker_key = key.clone();
            let root = dir.clone();
            let _ = spawn_blocking(move || bo_session::run_due_plan(&root, &*worker_key)).await;
            tokio::time::sleep(Duration::from_secs(10)).await;
        }
    });
}

#[derive(Clone)]
struct TownSession {
    base: String,
    access_token: String,
    refresh_token: String,
}

impl Login {
    fn stop_all(&self) {
        self.revoked.store(true, Ordering::Release);
        self.uploads.clear();
        if let Ok(mut town) = self.town.lock() {
            town.take();
        }
        if let Ok(turns) = self.active.lock() {
            for cancel in turns.values() {
                cancel.notify_one();
            }
        }
    }
}

fn error(status: StatusCode, message: Failure) -> (StatusCode, Json<Value>) {
    (status, Json(json!({"error":message})))
}

fn invalid(message: Failure) -> (StatusCode, Json<Value>) {
    error(StatusCode::BAD_REQUEST, message)
}

fn decode<T: DeserializeOwned>(body: &Bytes) -> Result<T, (StatusCode, Json<Value>)> {
    serde_json::from_slice(body).map_err(|_| invalid(INVALID))
}

fn same_site(req: &Request, app: &Console) -> bool {
    let headers = req.headers();
    let method = req.method();
    let hosts = headers.get_all(header::HOST);
    let mut hosts = hosts.iter();
    let origins = headers.get_all(header::ORIGIN);
    let mut origins = origins.iter();
    if hosts.next().is_none_or(|h| h != app.host.as_str()) || hosts.next().is_some() {
        return false;
    }
    if let Some(origin) = origins.next() {
        if origin != app.origin.as_str() || origins.next().is_some() {
            return false;
        }
    } else if method == Method::POST {
        return false;
    }
    method != Method::POST
        || headers.get(header::CONTENT_TYPE).is_some_and(|v| {
            if town::is_upload(req) {
                v == "application/octet-stream"
            } else {
                v == "application/json"
            }
        })
}

#[path = "../../town-service/src/game/assets.rs"]
mod town_assets;

async fn protect(State(app): State<App>, req: Request, next: Next) -> Response {
    let town_frame = req.uri().path() == "/town";
    let mut res = if app.closing.load(Ordering::Acquire) {
        error(StatusCode::SERVICE_UNAVAILABLE, "服务正在关闭").into_response()
    } else if req.uri().authority().is_some() || !same_site(&req, &app) {
        error(StatusCode::FORBIDDEN, "仅允许控制台同源请求").into_response()
    } else if app.secure && req.method() == Method::POST && !town::is_upload(&req) {
        // Limit slow uploads independently of long-running model requests.
        let (parts, body) = req.into_parts();
        match tokio::time::timeout(
            Duration::from_secs(10),
            axum::body::to_bytes(body, 128 * 1024),
        )
        .await
        {
            Ok(Ok(data)) => next.run(Request::from_parts(parts, Body::from(data))).await,
            Ok(Err(_)) => error(StatusCode::PAYLOAD_TOO_LARGE, INVALID).into_response(),
            Err(_) => error(StatusCode::REQUEST_TIMEOUT, "读取请求超时").into_response(),
        }
    } else {
        next.run(req).await
    };
    let h = res.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    let policy = if town_frame {
        "default-src 'none'; script-src 'self'; style-src 'unsafe-inline'; img-src blob:; base-uri 'none'; form-action 'none'; frame-ancestors 'self'"
    } else {
        "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src blob:; media-src blob:; base-uri 'none'; form-action 'none'; frame-src 'self'; frame-ancestors 'none'"
    };
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(policy),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("same-origin"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        "cross-origin-resource-policy",
        HeaderValue::from_static("same-origin"),
    );
    res
}

async fn authorize(State(app): State<App>, mut req: Request, next: Next) -> Response {
    let current = app.session.lock().ok().and_then(|s| s.clone());
    let Some(session) = current.filter(|login| {
        let headers = req.headers();
        let tokens = headers.get_all("x-orca-session");
        let mut tokens = tokens.iter();
        let cookies = headers.get_all(header::COOKIE);
        let mut cookies = cookies
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(';'))
            .map(str::trim)
            .filter(|c| {
                c.split_once('=')
                    .is_some_and(|(name, _)| name == app.cookie_name)
            });
        !login.revoked.load(Ordering::Acquire)
            && tokens
                .next()
                .is_some_and(|value| value == login.csrf.as_str())
            && tokens.next().is_none()
            && cookies.next() == Some(login.cookie.as_str())
            && cookies.next().is_none()
    }) else {
        return error(StatusCode::UNAUTHORIZED, "请重新解锁控制台").into_response();
    };
    let is_logout = req.uri().path() == "/api/logout";
    req.extensions_mut().insert(session.clone());
    let response = next.run(req).await;
    if !is_logout && session.revoked.load(Ordering::Acquire) {
        return error(StatusCode::UNAUTHORIZED, "请重新解锁控制台").into_response();
    }
    response
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Unlock {
    password: String,
    create: bool,
}

async fn unlock(State(app): State<App>, body: Bytes) -> ApiResult {
    let permit = app
        .unlock
        .clone()
        .try_acquire_owned()
        .map_err(|_| error(StatusCode::TOO_MANY_REQUESTS, BUSY))?;
    let Unlock { password, create } = decode(&body)?;
    let password = Zeroizing::new(password);
    if app.secure {
        if create {
            return Err(error(StatusCode::FORBIDDEN, "仅限本机设置口令"));
        }
        // The vault is shared. Limit attempts across peers and count abandoned requests.
        let mut attempts = app.attempts.lock().map_err(|_| invalid(BUSY))?;
        attempts.retain(|when| when.elapsed() < Duration::from_secs(60));
        if attempts.len() >= 5 {
            return Err(error(
                StatusCode::TOO_MANY_REQUESTS,
                "尝试次数过多，请稍后再试",
            ));
        }
        attempts.push_back(Instant::now());
    }
    let dir = app.dir.clone();
    let (mut vault, _permit) =
        spawn_blocking(move || Vault::unlock(&dir, password, create).map(|vault| (vault, permit)))
            .await
            .map_err(|_| invalid(BUSY))?
            .map_err(|reason| {
                invalid(if app.secure {
                    "解锁失败，请检查口令"
                } else {
                    reason
                })
            })?;
    vault.1 = app.local_publish;
    let cookie = format!("{}={}", app.cookie_name, vault::token().map_err(invalid)?);
    let csrf = vault::token().map_err(invalid)?;
    let response = (
        [(
            header::SET_COOKIE,
            format!("{cookie}; {}", app.cookie_attributes()),
        )],
        Json(json!({"session":csrf})),
    )
        .into_response();
    let login = Arc::new(Login {
        vault,
        uploads: Default::default(),
        revoked: AtomicBool::new(false),
        cookie,
        csrf,
        active: Mutex::default(),
        town: Mutex::default(),
        town_requests: Semaphore::new(1),
        town_streams: Arc::new(Semaphore::new(2)),
    });
    start_plan_worker(app.clone(), &login);
    change_login(app, None, Some(login))
        .await
        .map_err(invalid)?;
    Ok(response)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TownProxyInput {
    op: String,
    base: Option<String>,
    email: Option<String>,
    password: Option<String>,
    path: Option<String>,
    payload: Option<Value>,
}

fn town_base(raw: &str) -> Result<Url, Failure> {
    let url = Url::parse(raw.trim()).map_err(|_| "小镇服务地址无效")?;
    if !(url.scheme() == "https" || url.scheme() == "http" && url.host_str() == Some("127.0.0.1"))
        || url.path() != "/"
        || url.username() != ""
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("小镇服务地址必须使用 HTTPS 或本机地址");
    }
    Ok(url)
}

fn town_chunk(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("/api/v1/worlds/") else {
        return false;
    };
    let mut parts = rest.split('/');
    let Some(world) = parts.next() else {
        return false;
    };
    let coord = |s: &str| s.parse::<u8>().is_ok_and(|v| v < 84 && s == v.to_string());
    !world.is_empty()
        && world
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        && parts.next() == Some("chunks")
        && parts.next().is_some_and(coord)
        && parts.next().is_some_and(coord)
        && parts.next().is_none()
}

fn town_path(path: &str) -> Result<(), Failure> {
    let allowed = path == "/api/v1/me"
        || path == "/api/v1/game/state"
        || path == "/api/v1/coop"
        || path == "/api/v1/market"
        || path
            .strip_prefix("/api/v1/market?before=")
            .is_some_and(|s| s.parse::<u64>().is_ok())
        || town_chunk(path)
        || path == "/api/v1/social"
        || path.starts_with("/api/v1/social?")
        || path.strip_prefix("/api/v1/community/").is_some_and(|s| {
            matches!(
                s,
                "guild" | "calendar" | "forum" | "school" | "daily" | "council" | "admin"
            )
        })
        || path
            .strip_prefix("/api/v1/game/home/")
            .is_some_and(|s| matches!(s, "-1" | "0" | "1" | "2" | "3"))
        || path == "/api/v1/game/join"
        || path == "/api/v1/game/action"
        || path == "/api/v1/auth/logout";
    if path.len() > 2048 || !allowed {
        return Err("小镇代理路径不允许");
    }
    Ok(())
}

async fn town_response(response: reqwest::Response) -> ApiResult {
    let status =
        StatusCode::from_u16(response.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let body = response
        .json::<Value>()
        .await
        .unwrap_or_else(|_| json!({"message":"小镇服务返回了无效响应"}));
    if !status.is_success() {
        return Err((status, Json(body)));
    }
    Ok(Json(body).into_response())
}

async fn town_proxy(
    State(app): State<App>,
    Extension(login): Extension<Arc<Login>>,
    body: Bytes,
) -> ApiResult {
    let input: TownProxyInput = decode(&body)?;
    if input.op == "live" {
        return town::live(login).await;
    }
    town_proxy_inner(app, login, input, None).await
}

async fn town_proxy_inner(
    app: App,
    login: Arc<Login>,
    input: TownProxyInput,
    file: Option<Bytes>,
) -> ApiResult {
    // The login owns one rotating refresh token. Never issue competing rotations.
    let _permit = login
        .town_requests
        .acquire()
        .await
        .map_err(|_| invalid(BUSY))?;
    if login.revoked.load(Ordering::Acquire) {
        return Err(error(StatusCode::UNAUTHORIZED, "请重新解锁控制台"));
    }
    match input.op.as_str() {
        "login" => {
            let base = town_base(
                input
                    .base
                    .as_deref()
                    .ok_or_else(|| invalid("请填写小镇服务地址"))?,
            )
            .map_err(invalid)?;
            let email = input.email.ok_or_else(|| invalid("请填写邮箱"))?;
            let password = input.password.ok_or_else(|| invalid("请填写密码"))?;
            let response = app
                .town_http
                .post(
                    base.join("api/v1/auth/login")
                        .map_err(|_| invalid("小镇服务地址无效"))?,
                )
                .json(&json!({"email":email,"password":password}))
                .send()
                .await
                .map_err(|_| error(StatusCode::BAD_GATEWAY, "无法连接小镇服务"))?;
            let status = response.status();
            let value = response
                .json::<Value>()
                .await
                .map_err(|_| error(StatusCode::BAD_GATEWAY, "小镇服务返回了无效响应"))?;
            if !status.is_success() {
                return Err((
                    StatusCode::from_u16(status.as_u16()).unwrap_or(StatusCode::BAD_GATEWAY),
                    Json(value),
                ));
            }
            let access = value["access_token"]
                .as_str()
                .ok_or_else(|| invalid("小镇登录响应缺少访问令牌"))?;
            let refresh = value["refresh_token"]
                .as_str()
                .ok_or_else(|| invalid("小镇登录响应缺少刷新令牌"))?;
            *login.town.lock().map_err(|_| invalid(BUSY))? = Some(TownSession {
                base: base.to_string(),
                access_token: access.to_owned(),
                refresh_token: refresh.to_owned(),
            });
            Ok(Json(json!({"ok":true,"resident_id":value["resident_id"]})).into_response())
        }
        "logout" => {
            *login.town.lock().map_err(|_| invalid(BUSY))? = None;
            Ok(Json(json!({"ok":true})).into_response())
        }
        "request" => {
            let path = input.path.ok_or_else(|| invalid("请选择小镇接口"))?;
            if file.is_none() {
                town_path(&path).map_err(invalid)?;
            }
            let payload = input.payload.unwrap_or(Value::Null);
            let mut town = login
                .town
                .lock()
                .map_err(|_| invalid(BUSY))?
                .clone()
                .ok_or_else(|| invalid("请先登录小镇"))?;
            let url = town_base(&town.base)
                .map_err(invalid)?
                .join(&path)
                .map_err(|_| invalid("小镇接口路径无效"))?;
            let request = |access: &str| {
                let http = &app.town_http;
                let req = match &file {
                    Some(bytes) if !bytes.is_empty() => http
                        .post(url.clone())
                        .header(header::CONTENT_TYPE, "application/octet-stream")
                        .body(bytes.clone()),
                    _ if payload.is_null() => http.get(url.clone()),
                    _ => http.post(url.clone()).json(&payload),
                };
                req.bearer_auth(access)
            };
            let mut result = request(&town.access_token)
                .send()
                .await
                .map_err(|_| error(StatusCode::BAD_GATEWAY, "无法连接小镇服务"))?;
            if result.status() == StatusCode::UNAUTHORIZED && !town.refresh_token.is_empty() {
                let refresh = app
                    .town_http
                    .post(
                        town_base(&town.base)
                            .map_err(invalid)?
                            .join("api/v1/auth/refresh")
                            .map_err(|_| invalid("小镇服务地址无效"))?,
                    )
                    .json(&json!({"refresh_token":town.refresh_token}))
                    .send()
                    .await
                    .map_err(|_| error(StatusCode::BAD_GATEWAY, "无法刷新小镇令牌"))?;
                if refresh.status().is_success() {
                    let value = refresh
                        .json::<Value>()
                        .await
                        .map_err(|_| error(StatusCode::BAD_GATEWAY, "小镇刷新响应无效"))?;
                    town.access_token = value["access_token"]
                        .as_str()
                        .ok_or_else(|| invalid("小镇刷新响应缺少访问令牌"))?
                        .to_owned();
                    town.refresh_token = value["refresh_token"]
                        .as_str()
                        .ok_or_else(|| invalid("小镇刷新响应缺少刷新令牌"))?
                        .to_owned();
                    *login.town.lock().map_err(|_| invalid(BUSY))? = Some(town.clone());
                    result = request(&town.access_token)
                        .send()
                        .await
                        .map_err(|_| error(StatusCode::BAD_GATEWAY, "无法连接小镇服务"))?;
                } else if refresh.status() == StatusCode::UNAUTHORIZED {
                    *login.town.lock().map_err(|_| invalid(BUSY))? = None;
                } else {
                    return Err(error(StatusCode::BAD_GATEWAY, "小镇续期暂时不可用"));
                }
            }
            if result.status().is_success() && file.is_some_and(|data| data.is_empty()) {
                return town::download(result).await;
            }
            town_response(result).await
        }
        _ => Err(invalid("小镇代理操作无效")),
    }
}

async fn change_login(
    app: App,
    expected: Option<Arc<Login>>,
    next: Option<Arc<Login>>,
) -> Result<(), Failure> {
    spawn_blocking(move || {
        // Serialize login changes with start/stop. Never hold the session mutex during a channel join.
        let _guard = app.channel.lock().map_err(|_| BUSY)?;
        if next.is_some() && app.closing.load(Ordering::Acquire) {
            return Err("服务正在关闭");
        }
        let old = {
            let mut current = app.session.lock().map_err(|_| BUSY)?;
            if let Some(expected) = expected
                && current.as_ref().is_none_or(|v| !Arc::ptr_eq(v, &expected))
            {
                return Err("登录已失效");
            }
            current.take()
        };
        if let Some(login) = old {
            login.stop_all();
            if app.local_publish {
                bo_session::stop_interaction_gateway(&app.dir);
            }
            channel::stop(&app.dir, &login.vault)?;
        }
        *app.session.lock().map_err(|_| BUSY)? = next;
        Ok(())
    })
    .await
    .map_err(|_| BUSY)?
}

async fn logout(State(app): State<App>, Extension(login): Extension<Arc<Login>>) -> ApiResult {
    change_login(app.clone(), Some(login), None)
        .await
        .map_err(invalid)?;
    Ok((
        [(
            header::SET_COOKIE,
            format!(
                "{}=; Max-Age=0; {}",
                app.cookie_name,
                app.cookie_attributes()
            ),
        )],
        Json(json!({"ok":true})),
    )
        .into_response())
}

async fn work(
    app: App,
    job: impl FnOnce() -> Result<Value, Failure> + Send + 'static,
) -> ApiResult {
    let permit = app
        .tasks
        .clone()
        .try_acquire_owned()
        .map_err(|_| error(StatusCode::TOO_MANY_REQUESTS, BUSY))?;
    let data = spawn_blocking(move || {
        let _permit = permit;
        job()
    })
    .await
    .map_err(|_| invalid(BUSY))?
    .map_err(invalid)?;
    Ok(Json(data).into_response())
}

async fn onebot(
    State(app): State<App>,
    Extension(login): Extension<Arc<Login>>,
    body: Bytes,
) -> ApiResult {
    let action: channel::Action = decode(&body)?;
    work(app.clone(), move || channel::run(&app, &login, action)).await
}

async fn connections(
    State(app): State<App>,
    Extension(login): Extension<Arc<Login>>,
    body: Bytes,
) -> ApiResult {
    let command: api::Connections = decode(&body)?;
    let dir = app.dir.clone();
    work(app, move || {
        if login.revoked.load(Ordering::Acquire) {
            return Err("请重新解锁控制台");
        }
        command.run(&dir, &login.vault)
    })
    .await
}

async fn command(
    State(app): State<App>,
    Extension(login): Extension<Arc<Login>>,
    body: Bytes,
) -> ApiResult {
    let command: api::Command = decode(&body)?;
    if !command.allowed_on(app.local_publish) {
        return Err(invalid("请在本机控制台执行此操作"));
    }
    let dir = app.dir.clone();
    let local_publish = app.local_publish;
    work(app, move || {
        if login.revoked.load(Ordering::Acquire) {
            return Err("请重新解锁控制台");
        }
        if let api::Command::Append { turn_id, .. } = &command
            && !login.active.lock().map_err(|_| BUSY)?.contains_key(turn_id)
        {
            return Err("本轮已结束，补充内容仍保留在输入框");
        }
        command.run(&dir, &login.vault, &login.uploads, local_publish)
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SendInput {
    turn_id: String,
    session_id: String,
    text: String,
    #[serde(default)]
    images: Vec<String>,
    #[serde(default)]
    offset_seconds: i32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StopInput {
    turn_id: String,
}

async fn stop(Extension(login): Extension<Arc<Login>>, body: Bytes) -> ApiResult {
    let StopInput { turn_id } = decode(&body)?;
    if let Some(cancel) = login
        .active
        .lock()
        .map_err(|_| invalid(BUSY))?
        .get(&turn_id)
    {
        cancel.notify_one();
    }
    Ok(Json(json!({"ok":true})).into_response())
}

struct Turn {
    login: Arc<Login>,
    id: String,
}
impl Drop for Turn {
    fn drop(&mut self) {
        if let Ok(mut turns) = self.login.active.lock() {
            turns.remove(&self.id);
        }
    }
}

async fn chat(
    State(app): State<App>,
    Extension(login): Extension<Arc<Login>>,
    body: Bytes,
) -> ApiResult {
    let SendInput {
        turn_id,
        session_id,
        text,
        images,
        offset_seconds,
    } = decode(&body)?;
    if !(-86399..=86399).contains(&offset_seconds)
        || images.len() > 16
        || images.iter().any(|id| !api::valid_media_id(id))
        || !(1..=64).contains(&turn_id.len())
        || !turn_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        || text.trim().is_empty()
    {
        return Err(invalid(INVALID));
    }
    let permit = app
        .streams
        .clone()
        .try_acquire_owned()
        .map_err(|_| error(StatusCode::TOO_MANY_REQUESTS, BUSY))?;
    let request = json!({
        "op":"send", "session_id":session_id, "turn_id":turn_id, "text":text, "images":images,
        "offset_seconds":offset_seconds
    });
    let cancel = Arc::new(tokio::sync::Notify::new());
    {
        let current = app.session.lock().map_err(|_| invalid(BUSY))?;
        if current.as_ref().is_none_or(|v| !Arc::ptr_eq(v, &login)) {
            return Err(error(StatusCode::UNAUTHORIZED, "请重新解锁控制台"));
        }
        let mut active = login.active.lock().map_err(|_| invalid(BUSY))?;
        if active.contains_key(&turn_id) {
            return Err(invalid("此消息正在生成"));
        }
        active.insert(turn_id.clone(), cancel.clone());
    }
    let stream_login = login.clone();
    let turn = Turn {
        login,
        id: turn_id.clone(),
    };
    let (tx, rx) = mpsc::channel::<Value>(32);
    tokio::spawn(async move {
        let output = tx.clone();
        let mut task = spawn_blocking(move || {
            let _permit = permit;
            // A slow browser may skip intermediate paints. The final frame always replaces the preview.
            bo_session::execute(&app.dir, request, &turn.login.vault, &|text, reasoning| {
                let _ = output.try_send(json!({"text":text, "reasoning":reasoning}));
            })
        });
        let result = tokio::select! {
            result = &mut task => result,
            _ = async { tokio::select! { _ = tx.closed() => (), _ = cancel.notified() => () } } => {
                // Cancellation can arrive before the blocking worker registers this turn.
                loop {
                    bo_session::stop(&turn_id);
                    tokio::select! {
                        result = &mut task => break result,
                        _ = tokio::time::sleep(std::time::Duration::from_millis(30)) => (),
                    }
                }
            }
        };
        let event = match result {
            Ok(Ok(data)) => json!({"done": data}),
            Ok(Err(e)) => json!({"error":api::safe_error(&e)}),
            Err(_) => json!({"error":BUSY}),
        };
        let _ = tx.send(event).await;
    });
    let stream = ReceiverStream::new(rx)
        .take_while(move |_| !stream_login.revoked.load(Ordering::Acquire))
        .map(|event| Ok::<_, Infallible>(format!("{event}\n")));
    Ok((
        [(header::CONTENT_TYPE, "application/x-ndjson")],
        Body::from_stream(stream),
    )
        .into_response())
}

async fn status() -> Json<Value> {
    Json(json!({"version":bo_core::version(),"ready":true}))
}

pub async fn bind(port: u16) -> io::Result<TcpListener> {
    TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await
}

pub async fn serve(
    listener: TcpListener,
    dir: PathBuf,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> io::Result<()> {
    let address = listener.local_addr()?;
    if address.ip() != Ipv4Addr::LOCALHOST {
        return Err(io::Error::other("仅支持本机服务"));
    }
    let (app, state) = console(address, dir, false);
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            shutdown.await;
            state.closing.store(true, Ordering::Release);
            let _ = change_login(state, None, None).await;
        })
        .await
}

fn console(address: std::net::SocketAddr, dir: PathBuf, secure: bool) -> (Router, App) {
    let (scheme, default_port, prefix) = if secure {
        ("https", 443, "__Host-")
    } else {
        ("http", 80, "")
    };
    let host = if address.port() == default_port {
        address.ip().to_string()
    } else {
        address.to_string()
    };
    let state = Arc::new(Console {
        secure,
        local_publish: address.ip().is_loopback() && !secure,
        closing: AtomicBool::new(false),
        attempts: Mutex::default(),
        origin: format!("{scheme}://{host}"),
        host,
        cookie_name: format!("{prefix}orca_{}", address.port()),
        dir,
        session: Mutex::default(),
        channel: Mutex::new(()),
        unlock: Arc::new(Semaphore::new(1)),
        tasks: Arc::new(Semaphore::new(8)),
        streams: Arc::new(Semaphore::new(4)),
        town_http: HttpClient::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(15))
            .build()
            .expect("town HTTP client"),
    });
    let app = Router::new()
        .route("/api/channel", post(onebot))
        .route("/api/command", post(command))
        .route("/api/town", post(town_proxy))
        .route("/api/town/files/{id}", get(town::file).post(town::file))
        .route("/api/connections", post(connections))
        .route("/api/chat", post(chat))
        .route("/api/stop", post(stop))
        .route("/api/logout", post(logout))
        .route_layer(middleware::from_fn_with_state(state.clone(), authorize))
        .route("/api/status", get(status))
        .route(
            "/api/setup",
            get(|State(s): State<App>| async move {
                let create = !s.secure
                    && !spawn_blocking(move || {
                        s.dir.join("desktop.vault").try_exists().unwrap_or(true)
                    })
                    .await
                    .unwrap_or(true);
                Json(json!({"create":create}))
            }),
        )
        .route("/api/unlock", post(unlock))
        .route("/", get(|| async { Html(include_str!("index.html")) }))
        .merge(town_assets::routes("/town"))
        .route(
            "/console.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("console.css"),
                )
            }),
        )
        .route(
            "/console.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("console.js"),
                )
            }),
        )
        .layer(DefaultBodyLimit::max(128 * 1024))
        .layer(middleware::from_fn_with_state(state.clone(), protect))
        .with_state(state.clone());
    (app, state)
}
