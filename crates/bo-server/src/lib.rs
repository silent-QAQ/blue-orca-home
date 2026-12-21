#![forbid(unsafe_code)]

mod api;
mod channel;
mod lan;
mod vault;
pub use lan::LanServer;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, Extension, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    convert::Infallible,
    io,
    net::Ipv4Addr,
    path::PathBuf,
    sync::{Arc, Mutex},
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
}

impl Login {
    fn stop_all(&self) {
        self.revoked.store(true, Ordering::Release);
        self.uploads.clear();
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

fn same_site(headers: &HeaderMap, method: &Method, app: &Console) -> bool {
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
        || headers
            .get(header::CONTENT_TYPE)
            .is_some_and(|v| v == "application/json")
}

async fn protect(State(app): State<App>, req: Request, next: Next) -> Response {
    let mut res = if app.closing.load(Ordering::Acquire) {
        error(StatusCode::SERVICE_UNAVAILABLE, "服务正在关闭").into_response()
    } else if req.uri().authority().is_some() || !same_site(req.headers(), req.method(), &app) {
        error(StatusCode::FORBIDDEN, "仅允许控制台同源请求").into_response()
    } else if app.secure && req.method() == Method::POST {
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
    h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static("default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src blob:; media-src blob:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"));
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
    let (vault, _permit) =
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
    });
    change_login(app, None, Some(login))
        .await
        .map_err(invalid)?;
    Ok(response)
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
    let dir = app.dir.clone();
    work(app, move || {
        if login.revoked.load(Ordering::Acquire) {
            return Err("请重新解锁控制台");
        }
        if let api::Command::Append { turn_id, .. } = &command
            && !login.active.lock().map_err(|_| BUSY)?.contains_key(turn_id)
        {
            return Err("本轮已结束，补充内容仍保留在输入框");
        }
        command.run(&dir, &login.vault, &login.uploads)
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
    });
    let app = Router::new()
        .route("/api/channel", post(onebot))
        .route("/api/command", post(command))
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
