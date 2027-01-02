#![forbid(unsafe_code)]

use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier, password_hash::SaltString};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use getrandom::fill as random_fill;
use lettre::{
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor, message::header::ContentType,
    transport::smtp::authentication::Credentials,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::sync::{Mutex, RwLock};
use tokio_postgres::{Client, NoTls};
use uuid::Uuid;

mod game;
pub use game::game_router;
mod preview;
pub use preview::preview_router;

pub const WORLD_SIZE: i32 = 10_000;
pub const CHUNK_SIZE: i32 = 120;
pub const MAX_SPEED_CELLS_PER_SECOND: f64 = 1.5;
pub const HOME_LAYERS: [i8; 4] = [-1, 0, 1, 2];
pub const CROP_CATALOG: [&str; 15] = [
    "水稻",
    "小麦",
    "玉米",
    "土豆",
    "胡萝卜",
    "卷心菜",
    "西红柿",
    "黄瓜",
    "辣椒",
    "大豆",
    "棉花",
    "南瓜",
    "西瓜",
    "草莓",
    "甘蔗",
];

#[derive(Clone)]
pub struct AppState {
    store: Arc<RwLock<Store>>,
    rate_limits: Arc<Mutex<HashMap<String, Vec<u64>>>>,
    database: Option<Arc<Client>>,
    mailer: Option<Arc<Mailer>>,
    password_only: bool,
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

impl AppState {
    pub async fn check_smtp() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let mailer = Mailer::from_env()?.ok_or("SMTP is not configured")?;
        if !mailer.transport.test_connection().await? {
            return Err("SMTP connection test failed".into());
        }
        Ok(())
    }

    pub fn new() -> Self {
        Self {
            store: Arc::new(RwLock::new(Store::default())),
            rate_limits: Arc::new(Mutex::new(HashMap::new())),
            database: None,
            mailer: None,
            password_only: false,
        }
    }

    pub async fn from_env() -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let password_only = match std::env::var("TOWN_PASSWORD_ONLY").as_deref() {
            Ok("true") => true,
            Ok("false") | Err(std::env::VarError::NotPresent) => false,
            _ => return Err("TOWN_PASSWORD_ONLY must be true or false".into()),
        };
        let mailer = if password_only {
            None
        } else {
            Mailer::from_env()?
        };
        let database = if let Ok(url) = std::env::var("TOWN_DATABASE_URL") {
            if mailer.is_none() && !password_only {
                return Err("TOWN_SMTP_HOST is required when PostgreSQL is enabled".into());
            }
            let (client, connection) = tokio_postgres::connect(&url, NoTls).await?;
            tokio::spawn(async move {
                if let Err(error) = connection.await {
                    eprintln!("town postgres connection closed: {error}");
                }
            });
            if client.query_one("SELECT to_regclass('game_schema') IS NOT NULL OR to_regclass('players') IS NOT NULL",&[]).await?.get::<_,bool>(0){return Err("refusing to install account tables into game database".into())}
            client
                .batch_execute(
                    "BEGIN; SELECT pg_advisory_xact_lock(63690122);
                 CREATE TABLE IF NOT EXISTS town_account_schema(version INTEGER PRIMARY KEY);",
                )
                .await?;
            let migrations = [
                include_str!("../migrations/0001_init.sql"),
                include_str!("../migrations/0002_auth.sql"),
                include_str!("../migrations/0003_sessions.sql"),
                include_str!("../migrations/0004_agent_scopes.sql"),
            ];
            let versions = client
                .query(
                    "SELECT version FROM town_account_schema ORDER BY version",
                    &[],
                )
                .await?;
            if versions.len() > migrations.len()
                || versions
                    .iter()
                    .enumerate()
                    .any(|(i, r)| r.get::<_, i32>(0) != i as i32 + 1)
            {
                return Err("unknown or incomplete account schema".into());
            }
            for (i, migration) in migrations.iter().enumerate().skip(versions.len()) {
                client.batch_execute(migration).await?;
                client
                    .execute(
                        "INSERT INTO town_account_schema VALUES($1)",
                        &[&(i as i32 + 1)],
                    )
                    .await?;
            }
            client.batch_execute("COMMIT").await?;
            Some(Arc::new(client))
        } else {
            None
        };
        Ok(Self {
            store: Arc::new(RwLock::new(Store::default())),
            rate_limits: Arc::new(Mutex::new(HashMap::new())),
            database,
            mailer: mailer.map(Arc::new),
            password_only,
        })
    }
}

struct Mailer {
    transport: AsyncSmtpTransport<Tokio1Executor>,
    from: String,
}

impl Mailer {
    fn from_env() -> Result<Option<Self>, Box<dyn std::error::Error + Send + Sync>> {
        let host = std::env::var("TOWN_SMTP_HOST")
            .ok()
            .filter(|v| !v.is_empty());
        let Some(host) = host else {
            return Ok(None);
        };
        let username = std::env::var("TOWN_SMTP_USERNAME")?;
        let password = std::env::var("TOWN_SMTP_PASSWORD")?;
        let from = std::env::var("TOWN_SMTP_FROM").unwrap_or_else(|_| username.clone());
        let port = std::env::var("TOWN_SMTP_PORT")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(465);
        let credentials = Credentials::new(username, password);
        let builder = match port {
            465 => AsyncSmtpTransport::<Tokio1Executor>::relay(&host)?,
            587 => AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&host)?,
            _ => return Err("TOWN_SMTP_PORT must be 465 or 587".into()),
        }
        .port(port)
        .timeout(Some(std::time::Duration::from_secs(12)))
        .credentials(credentials);
        Ok(Some(Self {
            transport: builder.build(),
            from,
        }))
    }

    async fn send_code(&self, email: &str, code: &str) -> Result<(), String> {
        let message = Message::builder()
            .from(self.from.parse().map_err(|_| "发件人地址无效".to_owned())?)
            .to(email.parse().map_err(|_| "收件地址无效".to_owned())?)
            .subject("AI 小镇邮箱验证码")
            .header(ContentType::TEXT_PLAIN)
            .body(format!(
                "你的 AI 小镇验证码是：{code}\n验证码 15 分钟内有效。"
            ))
            .map_err(|_| "邮件内容无效".to_owned())?;
        self.transport
            .send(message)
            .await
            .map_err(|_| "验证码邮件发送失败".to_owned())?;
        Ok(())
    }

    async fn send_reset_code(&self, email: &str, code: &str) -> Result<(), String> {
        let message = Message::builder()
            .from(self.from.parse().map_err(|_| "发件人地址无效".to_owned())?)
            .to(email.parse().map_err(|_| "收件地址无效".to_owned())?)
            .subject("AI 小镇密码重置验证码")
            .header(ContentType::TEXT_PLAIN)
            .body(format!(
                "你的 AI 小镇密码重置验证码是：{code}\n验证码 15 分钟内有效。"
            ))
            .map_err(|_| "邮件内容无效".to_owned())?;
        self.transport
            .send(message)
            .await
            .map_err(|_| "重置密码邮件发送失败".to_owned())?;
        Ok(())
    }
}

#[derive(Default)]
struct Store {
    accounts: HashMap<String, Account>,
    verification: HashMap<String, Verification>,
    reset_verification: HashMap<String, Verification>,
    sessions: HashMap<String, Session>,
    refresh_sessions: HashMap<String, RefreshSession>,
    agent_keys: HashMap<String, AgentKey>,
    worlds: HashMap<String, World>,
    active_world: Option<String>,
    hall: Vec<HallMessage>,
    mail_log: Vec<String>,
}

#[derive(Clone)]
struct Account {
    id: String,
    email: String,
    display_name: String,
    password_hash: String,
    resident_id: Option<String>,
    verified: bool,
    active_agent_session: bool,
}

#[derive(Clone)]
struct Verification {
    email: String,
    code_hash: String,
    expires_at: u64,
}

#[derive(Clone)]
struct RefreshSession {
    account_id: String,
    expires_at: u64,
    session_id: String,
    client_kind: String,
}

#[derive(Clone)]
struct Session {
    account_id: String,
    session_id: String,
    client_kind: String,
    expires_at: u64,
}

#[derive(Clone)]
struct AgentKey {
    scopes: Vec<String>,
    id: String,
    account_id: String,
    name: String,
    key_hash: String,
    created_at: u64,
    revoked: bool,
}

#[derive(Clone)]
struct World {
    id: String,
    seed: u64,
    next_plot: u32,
}

#[derive(Clone, Serialize)]
struct HallMessage {
    id: String,
    resident_id: String,
    text: String,
    created_at: u64,
}

#[derive(Debug, Serialize)]
struct ErrorBody {
    code: &'static str,
    message: String,
}

#[derive(Deserialize)]
struct RegisterRequest {
    email: String,
    password: String,
    display_name: String,
    #[serde(default)]
    agent: bool,
}

#[derive(Serialize)]
struct RegisterResponse {
    verification_required: bool,
}

#[derive(Deserialize)]
struct VerifyRequest {
    email: String,
    code: String,
}

#[derive(Deserialize)]
struct LoginRequest {
    email: String,
    password: String,
    #[serde(default)]
    agent_client: bool,
}

#[derive(Serialize)]
struct LoginResponse {
    access_token: String,
    refresh_token: String,
    resident_id: String,
    server_time: u64,
}

#[derive(Deserialize)]
struct EmailRequest {
    email: String,
}

#[derive(Deserialize)]
struct ResetPasswordRequest {
    email: String,
    code: String,
    new_password: String,
}

#[derive(Deserialize)]
struct RefreshRequest {
    refresh_token: String,
}

#[derive(Deserialize)]
struct AgentKeyRequest {
    name: String,
    #[serde(default = "all_scopes")]
    scopes: Vec<String>,
}

fn all_scopes() -> Vec<String> {
    [
        "observe",
        "work",
        "market",
        "housing",
        "organization",
        "social",
        "creative",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}

#[derive(Serialize)]
struct AgentKeyResponse {
    scopes: Vec<String>,
    id: String,
    name: String,
    created_at: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    key: Option<String>,
}

#[derive(Serialize)]
struct AgentKeyListResponse {
    items: Vec<AgentKeyResponse>,
}

#[derive(Serialize)]
struct MeResponse {
    scopes: Vec<String>,
    account_id: String,
    resident_id: Option<String>,
    email: String,
    display_name: String,
    verified: bool,
    actor_kind: Option<String>,
    client_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    active_agent_client_id: Option<String>,
    expires_at: Option<u64>,
    server_time: u64,
}

#[derive(Serialize)]
struct WorldResponse {
    id: String,
    width: i32,
    height: i32,
    chunk_size: i32,
    seed: u64,
    server_time: u64,
}

#[derive(Serialize)]
struct ChunkResponse {
    world_id: String,
    chunk_x: i32,
    chunk_y: i32,
    width: i32,
    height: i32,
    tiles: Vec<u8>,
    decorations: Vec<Decoration>,
    server_time: u64,
}

#[derive(Clone, Serialize)]
struct Decoration {
    kind: u8,
    x: i32,
    y: i32,
}

#[derive(Deserialize)]
struct MoveRequest {
    from_x: i32,
    from_y: i32,
    to_x: i32,
    to_y: i32,
    duration_ms: u64,
}

#[derive(Serialize)]
struct MoveResponse {
    accepted: bool,
    x: i32,
    y: i32,
    server_time: u64,
}

#[derive(Deserialize)]
struct HallRequest {
    text: String,
}

#[derive(Serialize)]
struct HallResponse {
    items: Vec<HallMessage>,
    server_time: u64,
}

pub fn router(state: AppState) -> Router {
    let routes = Router::new()
        .route("/healthz", get(health))
        .route("/api/v1/auth/options", get(auth_options))
        .route("/api/v1/auth/register", post(register))
        .route(
            "/api/v1/auth/resend-verification",
            post(resend_verification),
        )
        .route("/api/v1/auth/verify-email", post(verify_email))
        .route("/api/v1/auth/login", post(login))
        .route("/api/v1/auth/agent-login", post(agent_login))
        .route("/api/v1/auth/refresh", post(refresh))
        .route("/api/v1/auth/forgot-password", post(forgot_password))
        .route("/api/v1/auth/reset-password", post(reset_password))
        .route(
            "/api/v1/auth/agent-keys",
            get(list_agent_keys).post(create_agent_key),
        )
        .route(
            "/api/v1/auth/agent-keys/{key_id}",
            axum::routing::delete(revoke_agent_key),
        )
        .route("/api/v1/auth/logout", post(logout))
        .route("/api/v1/me", get(me));
    if state.database.is_some() {
        return routes
            .layer(axum::extract::DefaultBodyLimit::max(8 * 1024))
            .with_state(state);
    }
    routes
        .route("/api/v1/worlds", get(worlds))
        .route(
            "/api/v1/worlds/{world_id}/chunks/{chunk_x}/{chunk_y}",
            get(chunk),
        )
        .route("/api/v1/worlds/{world_id}/move", post(move_agent))
        .route("/api/v1/hall/messages", get(hall_list).post(hall_post))
        .with_state(state)
}

async fn health(State(state): State<AppState>) -> Result<Json<serde_json::Value>, StatusCode> {
    let service = if let Some(db) = state.database {
        db.simple_query("SELECT 1")
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        "town-account"
    } else {
        "town-dev"
    };
    Ok(Json(
        serde_json::json!({"ok": true, "service": service, "server_time": now()}),
    ))
}

async fn auth_options(State(state): State<AppState>) -> Json<serde_json::Value> {
    Json(serde_json::json!({"verification_required": !state.password_only}))
}

async fn register(
    State(state): State<AppState>,
    Json(input): Json<RegisterRequest>,
) -> Result<Json<RegisterResponse>, (StatusCode, Json<ErrorBody>)> {
    validate_registration(&input)?;
    let email = normalize_email(&input.email);
    enforce_rate_limit(&state, &format!("register:{email}"), 5, 3600).await?;
    if let Some(db) = &state.database {
        let password = input.password;
        let password_hash = tokio::task::spawn_blocking(move || hash_password(&password))
            .await
            .map_err(|_| database_error())??;
        let kind = if input.agent { "agent" } else { "human" };
        if state.password_only {
            let changed = db
                .execute(
                    "WITH created AS (
                    INSERT INTO accounts(id,email,display_name,password_hash,kind,verified_at)
                    VALUES($1,$2,$3,$4,$5,now()) ON CONFLICT(email) DO NOTHING RETURNING id,kind
                 ) INSERT INTO residents(id,account_id,kind) SELECT $6,id,kind FROM created",
                    &[
                        &Uuid::new_v4().to_string(),
                        &email,
                        &input.display_name.trim(),
                        &password_hash,
                        &kind,
                        &Uuid::new_v4().to_string(),
                    ],
                )
                .await
                .map_err(|_| database_error())?;
            if changed == 0 {
                return Err(error(StatusCode::CONFLICT, "email_taken", "该邮箱已经注册"));
            }
            return Ok(Json(RegisterResponse {
                verification_required: false,
            }));
        }
        let code = verification_code()?;
        let changed = db.execute(
            "INSERT INTO accounts(id,email,display_name,password_hash,kind,verify_hash,verify_expires_at,verification_sent_at)
             VALUES($1,$2,$3,$4,$5,decode($6,'hex'),now()+interval '15 minutes',now())
             ON CONFLICT(email) DO UPDATE SET display_name=excluded.display_name,
               password_hash=excluded.password_hash,kind=excluded.kind,verify_hash=excluded.verify_hash,
               verify_expires_at=excluded.verify_expires_at,verification_sent_at=excluded.verification_sent_at
             WHERE accounts.verified_at IS NULL AND accounts.verification_sent_at <= now()-interval '1 minute'",
            &[&Uuid::new_v4().to_string(), &email, &input.display_name.trim(), &password_hash, &kind, &hash_token(&code)],
        ).await.map_err(|_| database_error())?;
        if changed != 0 {
            let mailer = state.mailer.as_ref().ok_or_else(database_error)?;
            mailer.send_code(&email, &code).await.map_err(|_| {
                error(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "mail_delivery_failed",
                    "验证码邮件未能发送，请稍后重新注册",
                )
            })?;
        }
        return Ok(Json(RegisterResponse {
            verification_required: true,
        }));
    }
    let code = verification_code()?;
    let mut store = state.store.write().await;
    if store.accounts.values().any(|a| a.email == email) {
        return Err(error(StatusCode::CONFLICT, "email_taken", "该邮箱已经注册"));
    }
    let account_id = Uuid::new_v4().to_string();
    store.accounts.insert(
        account_id.clone(),
        Account {
            id: account_id.clone(),
            email: email.clone(),
            display_name: input.display_name.trim().to_owned(),
            password_hash: hash_password(&input.password)?,
            resident_id: None,
            verified: false,
            active_agent_session: false,
        },
    );
    store.verification.insert(
        email.clone(),
        Verification {
            email: email.clone(),
            code_hash: hash_token(&code),
            expires_at: now() + 900,
        },
    );
    store.mail_log.push(format!("{email}:{code}"));
    Ok(Json(RegisterResponse {
        verification_required: true,
    }))
}

async fn resend_verification(
    State(state): State<AppState>,
    Json(input): Json<EmailRequest>,
) -> Result<Json<RegisterResponse>, (StatusCode, Json<ErrorBody>)> {
    if state.password_only {
        return Err(error(
            StatusCode::FORBIDDEN,
            "email_auth_disabled",
            "此服务器未启用邮箱验证或找回密码",
        ));
    }
    let email = normalize_email(&input.email);
    if email.is_empty() || !email.contains('@') || email.len() > 320 {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "invalid_email",
            "请输入有效邮箱",
        ));
    }
    enforce_rate_limit(&state, &format!("resend:{email}"), 3, 3600).await?;
    let code = verification_code()?;
    if let Some(db) = &state.database {
        let changed = db
            .execute(
                "UPDATE accounts SET verify_hash=decode($2,'hex'),
                    verify_expires_at=now()+interval '15 minutes',
                    verification_sent_at=now()
                 WHERE email=$1 AND verified_at IS NULL
                   AND (verification_sent_at IS NULL OR verification_sent_at<=now()-interval '1 minute')",
                &[&email, &hash_token(&code)],
            )
            .await
            .map_err(|_| database_error())?;
        if changed != 0
            && let Some(mailer) = &state.mailer
        {
            mailer.send_code(&email, &code).await.map_err(|_| {
                error(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "mail_delivery_failed",
                    "验证码邮件未能发送，请稍后重试",
                )
            })?;
        }
        return Ok(Json(RegisterResponse {
            verification_required: true,
        }));
    }
    let mut store = state.store.write().await;
    let Some(account) = store.accounts.values().find(|a| a.email == email).cloned() else {
        return Ok(Json(RegisterResponse {
            verification_required: true,
        }));
    };
    if account.verified {
        return Ok(Json(RegisterResponse {
            verification_required: false,
        }));
    }
    store.verification.insert(
        email.clone(),
        Verification {
            email: email.clone(),
            code_hash: hash_token(&code),
            expires_at: now() + 900,
        },
    );
    store.mail_log.push(format!("{email}:{code}"));
    Ok(Json(RegisterResponse {
        verification_required: true,
    }))
}

async fn verify_email(
    State(state): State<AppState>,
    Json(input): Json<VerifyRequest>,
) -> Result<Json<MeResponse>, (StatusCode, Json<ErrorBody>)> {
    if state.password_only {
        return Err(error(
            StatusCode::FORBIDDEN,
            "email_auth_disabled",
            "此服务器未启用邮箱验证或找回密码",
        ));
    }
    let email = normalize_email(&input.email);
    enforce_rate_limit(&state, &format!("verify:{email}"), 10, 900).await?;
    if let Some(db) = &state.database {
        let row = db.query_opt(
            "WITH verified AS (
              UPDATE accounts SET verified_at=now(),verify_hash=NULL,verify_expires_at=NULL
              WHERE email=$1 AND verified_at IS NULL AND verify_expires_at>now() AND verify_hash=decode($2,'hex')
              RETURNING id,kind)
             INSERT INTO residents(id,account_id,kind) SELECT $3,id,kind FROM verified RETURNING account_id",
            &[&email, &hash_token(&input.code), &Uuid::new_v4().to_string()],
        ).await.map_err(|_| database_error())?.ok_or_else(|| error(
            StatusCode::BAD_REQUEST, "verification_invalid", "验证码无效或已过期"))?;
        return me_from_database(db, row.get::<_, String>(0).as_str()).await;
    }
    let mut store = state.store.write().await;
    let verification = store.verification.get(&email).cloned().ok_or_else(|| {
        error(
            StatusCode::BAD_REQUEST,
            "verification_missing",
            "验证码不存在或已过期",
        )
    })?;
    if verification.email != email
        || verification.expires_at < now()
        || verification.code_hash != hash_token(&input.code)
    {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "verification_invalid",
            "验证码无效或已过期",
        ));
    }
    let world_id = ensure_world(&mut store);
    let account_id = store
        .accounts
        .values()
        .find(|a| a.email == email)
        .map(|a| a.id.clone())
        .ok_or_else(|| error(StatusCode::NOT_FOUND, "account_missing", "账号不存在"))?;
    let assigned_plot = {
        let account = store.accounts.get_mut(&account_id).expect("account exists");
        let assigned_plot = account.resident_id.is_none();
        if assigned_plot {
            account.resident_id = Some(format!("resident-{}", Uuid::new_v4()));
        }
        account.verified = true;
        assigned_plot
    };
    if assigned_plot {
        let world = store.worlds.get_mut(&world_id).expect("world exists");
        world.next_plot += 1;
    }
    store.verification.remove(&email);
    let account = store.accounts.get(&account_id).expect("account exists");
    Ok(Json(me_response(account)))
}

#[derive(Deserialize)]
struct KeyLogin {
    key: String,
}

fn unauthorized() -> (StatusCode, Json<ErrorBody>) {
    error(
        StatusCode::UNAUTHORIZED,
        "invalid_token",
        "登录已失效，请重新登录",
    )
}

async fn agent_login(
    State(state): State<AppState>,
    Json(input): Json<KeyLogin>,
) -> Result<Json<LoginResponse>, (StatusCode, Json<ErrorBody>)> {
    let db = state.database.as_ref().ok_or_else(database_error)?;
    let digest = hash_token(&input.key);
    let row=db.query_opt("SELECT account_id FROM agent_api_keys WHERE key_hash=decode($1,'hex') AND revoked_at IS NULL",&[&digest]).await.map_err(|_|database_error())?.ok_or_else(unauthorized)?;
    let uid: String = row.get(0);
    enforce_rate_limit(&state, &format!("agent:{uid}"), 30, 300).await?;
    issue(db, &uid, None, Some(digest), "agent").await
}

async fn issue(
    db: &Client,
    uid: &str,
    password: Option<String>,
    key: Option<String>,
    kind: &str,
) -> Result<Json<LoginResponse>, (StatusCode, Json<ErrorBody>)> {
    let access_token = format!("town_{}", verification_code()?);
    let refresh_token = format!("town_refresh_{}", verification_code()?);
    let row = db
        .query_one(
            "SELECT issue_login($1,$2,decode($3,'hex'),$4,decode($5,'hex'),decode($6,'hex'),$7)",
            &[
                &uid,
                &password,
                &key,
                &Uuid::new_v4().to_string(),
                &hash_token(&access_token),
                &hash_token(&refresh_token),
                &kind,
            ],
        )
        .await
        .map_err(|e| {
            if e.as_db_error().and_then(|x| x.constraint()) == Some("auth_active_agent") {
                error(
                    StatusCode::CONFLICT,
                    "agent_session_exists",
                    "该居民已有活跃 Agent 客户端",
                )
            } else {
                database_error()
            }
        })?;
    let resident_id = row.get::<_, Option<String>>(0).ok_or_else(unauthorized)?;
    Ok(Json(LoginResponse {
        access_token,
        refresh_token,
        resident_id,
        server_time: now(),
    }))
}

async fn login(
    State(state): State<AppState>,
    Json(input): Json<LoginRequest>,
) -> Result<Json<LoginResponse>, (StatusCode, Json<ErrorBody>)> {
    let email = normalize_email(&input.email);
    enforce_rate_limit(&state, &format!("login:{email}"), 12, 300).await?;
    if let Some(db) = &state.database {
        let row = db
            .query_opt(
                "SELECT id,password_hash FROM accounts WHERE email=$1 AND verified_at IS NOT NULL",
                &[&email],
            )
            .await
            .map_err(|_| {
                error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "database_error",
                    "账号服务暂时不可用",
                )
            })?;
        let row = row.ok_or_else(|| {
            error(
                StatusCode::UNAUTHORIZED,
                "invalid_credentials",
                "邮箱或密码错误",
            )
        })?;
        let account_id: String = row.get(0);
        let password_hash: String = row.get(1);
        let expected = password_hash.clone();
        let password = input.password;
        if password.len() > 512
            || !tokio::task::spawn_blocking(move || verify_password(&password, &password_hash))
                .await
                .map_err(|_| database_error())?
        {
            return Err(error(
                StatusCode::UNAUTHORIZED,
                "invalid_credentials",
                "邮箱或密码错误，或邮箱尚未验证",
            ));
        }
        let client_kind = if input.agent_client { "agent" } else { "human" };
        return issue(db, &account_id, Some(expected), None, client_kind).await;
    }
    let mut store = state.store.write().await;
    let account_id = store
        .accounts
        .values()
        .find(|a| a.email == email)
        .map(|a| a.id.clone())
        .ok_or_else(|| {
            error(
                StatusCode::UNAUTHORIZED,
                "invalid_credentials",
                "邮箱或密码错误",
            )
        })?;
    let account = store.accounts.get(&account_id).expect("account exists");
    if !account.verified || !verify_password(&input.password, &account.password_hash) {
        return Err(error(
            StatusCode::UNAUTHORIZED,
            "invalid_credentials",
            "邮箱或密码错误，或邮箱尚未验证",
        ));
    }
    if input.agent_client && account.active_agent_session {
        return Err(error(
            StatusCode::CONFLICT,
            "agent_session_exists",
            "该 resident 已有一个活跃 Agent 客户端",
        ));
    }
    if input.agent_client {
        store
            .accounts
            .get_mut(&account_id)
            .expect("account exists")
            .active_agent_session = true;
    }
    let token = format!("town_{}", Uuid::new_v4());
    let refresh_token = format!("town_refresh_{}", Uuid::new_v4());
    let session_id = Uuid::new_v4().to_string();
    let client_kind = if input.agent_client { "agent" } else { "human" }.to_owned();
    let resident_id = store
        .accounts
        .get(&account_id)
        .and_then(|a| a.resident_id.clone())
        .unwrap_or_default();
    store.sessions.insert(
        hash_token(&token),
        Session {
            account_id: account_id.clone(),
            session_id: session_id.clone(),
            client_kind: client_kind.clone(),
            expires_at: now() + 15 * 60,
        },
    );
    store.refresh_sessions.insert(
        hash_token(&refresh_token),
        RefreshSession {
            account_id: account_id.clone(),
            expires_at: now() + 30 * 24 * 3600,
            session_id,
            client_kind,
        },
    );
    Ok(Json(LoginResponse {
        access_token: token,
        refresh_token,
        resident_id,
        server_time: now(),
    }))
}

async fn me(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<MeResponse>, (StatusCode, Json<ErrorBody>)> {
    let account_id = authenticate(&state, &headers).await?;
    if let Some(db) = &state.database {
        let token = bearer_token(&headers)?;
        let row = db
            .query_opt(
                "SELECT t.client_kind,t.id,extract(epoch FROM t.expires_at)::bigint,k.scopes
                 FROM auth_tokens t LEFT JOIN agent_api_keys k ON k.id=t.agent_key
                 WHERE t.account_id=$1 AND t.token_hash=decode($2,'hex')
                   AND t.revoked_at IS NULL AND t.expires_at>now()",
                &[&account_id, &hash_token(token)],
            )
            .await
            .map_err(|_| database_error())?
            .ok_or_else(unauthorized)?;
        let active_agent: Option<String> = db
            .query_opt(
                "SELECT id FROM auth_tokens
                 WHERE account_id=$1 AND client_kind='agent'
                   AND revoked_at IS NULL AND expires_at>now()
                 LIMIT 1",
                &[&account_id],
            )
            .await
            .map_err(|_| database_error())?
            .map(|agent| agent.get(0));
        let mut response = me_from_database(db, &account_id).await?.0;
        response.actor_kind = Some(row.get(0));
        response.scopes = row
            .get::<_, Option<Vec<String>>>(3)
            .unwrap_or_else(all_scopes);
        response.client_id = Some(row.get(1));
        if row.get::<_, &str>(0) == "human" {
            response.active_agent_client_id = active_agent;
        }
        response.expires_at = Some(row.get::<_, i64>(2).max(0) as u64);
        return Ok(Json(response));
    }
    let store = state.store.read().await;
    let account = store
        .accounts
        .get(&account_id)
        .ok_or_else(|| error(StatusCode::UNAUTHORIZED, "invalid_token", "登录已失效"))?;
    let token = bearer_token(&headers)?;
    let session = store
        .sessions
        .get(&hash_token(token))
        .filter(|session| session.account_id == account_id && session.expires_at > now())
        .ok_or_else(unauthorized)?;
    let active_agent_client_id = if session.client_kind == "human" {
        store
            .sessions
            .values()
            .find(|candidate| {
                candidate.account_id == account_id
                    && candidate.client_kind == "agent"
                    && candidate.expires_at > now()
            })
            .map(|candidate| candidate.session_id.clone())
    } else {
        None
    };
    Ok(Json(MeResponse {
        account_id: account.id.clone(),
        resident_id: account.resident_id.clone(),
        email: account.email.clone(),
        display_name: account.display_name.clone(),
        verified: account.verified,
        actor_kind: Some(session.client_kind.clone()),
        scopes: all_scopes(),
        client_id: Some(session.session_id.clone()),
        active_agent_client_id,
        expires_at: Some(session.expires_at),
        server_time: now(),
    }))
}

async fn refresh(
    State(state): State<AppState>,
    Json(input): Json<RefreshRequest>,
) -> Result<Json<LoginResponse>, (StatusCode, Json<ErrorBody>)> {
    if input.refresh_token.len() < 20 || input.refresh_token.len() > 256 {
        return Err(error(
            StatusCode::UNAUTHORIZED,
            "invalid_refresh_token",
            "刷新令牌无效或已过期",
        ));
    }
    let access_token = format!("town_{}", verification_code()?);
    let refresh_token = format!("town_refresh_{}", verification_code()?);
    if let Some(db) = &state.database {
        let row = db
            .query_opt(
                "UPDATE auth_tokens t SET token_hash=decode($2,'hex'), refresh_hash=decode($3,'hex'),
                    expires_at=now()+interval '15 minutes',refresh_until=now()+interval '30 days'
                 FROM residents r WHERE t.account_id=r.account_id AND t.refresh_hash=decode($1,'hex')
                    AND t.revoked_at IS NULL AND t.refresh_until>now() RETURNING r.id",
                &[
                    &hash_token(&input.refresh_token),
                    &hash_token(&access_token),
                    &hash_token(&refresh_token),
                ],
            )
            .await
            .map_err(|_| database_error())?;
        let Some(row) = row else {
            return Err(error(
                StatusCode::UNAUTHORIZED,
                "invalid_refresh_token",
                "刷新令牌无效或已过期",
            ));
        };
        let resident_id = row.get(0);
        return Ok(Json(LoginResponse {
            access_token,
            refresh_token,
            resident_id,
            server_time: now(),
        }));
    }
    let mut store = state.store.write().await;
    let Some(old) = store
        .refresh_sessions
        .remove(&hash_token(&input.refresh_token))
    else {
        return Err(error(
            StatusCode::UNAUTHORIZED,
            "invalid_refresh_token",
            "刷新令牌无效或已过期",
        ));
    };
    if old.expires_at <= now() {
        return Err(error(
            StatusCode::UNAUTHORIZED,
            "invalid_refresh_token",
            "刷新令牌无效或已过期",
        ));
    }
    let account_id = old.account_id;
    let resident_id = store
        .accounts
        .get(&account_id)
        .and_then(|a| a.resident_id.clone())
        .unwrap_or_default();
    store.sessions.insert(
        hash_token(&access_token),
        Session {
            account_id: account_id.clone(),
            session_id: old.session_id.clone(),
            client_kind: old.client_kind.clone(),
            expires_at: now() + 15 * 60,
        },
    );
    store.refresh_sessions.insert(
        hash_token(&refresh_token),
        RefreshSession {
            account_id,
            expires_at: now() + 30 * 24 * 3600,
            session_id: old.session_id,
            client_kind: old.client_kind,
        },
    );
    Ok(Json(LoginResponse {
        access_token,
        refresh_token,
        resident_id,
        server_time: now(),
    }))
}

async fn forgot_password(
    State(state): State<AppState>,
    Json(input): Json<EmailRequest>,
) -> Result<Json<RegisterResponse>, (StatusCode, Json<ErrorBody>)> {
    if state.password_only {
        return Err(error(
            StatusCode::FORBIDDEN,
            "email_auth_disabled",
            "此服务器未启用邮箱验证或找回密码",
        ));
    }
    let email = normalize_email(&input.email);
    if email.is_empty() || !email.contains('@') || email.len() > 320 {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "invalid_email",
            "请输入有效邮箱",
        ));
    }
    enforce_rate_limit(&state, &format!("forgot:{email}"), 3, 3600).await?;
    let code = verification_code()?;
    if let Some(db) = &state.database {
        let account = db
            .query_opt(
                "SELECT id FROM accounts WHERE email=$1 AND verified_at IS NOT NULL",
                &[&email],
            )
            .await
            .map_err(|_| database_error())?;
        if let Some(account) = account {
            let account_id: String = account.get(0);
            db.execute(
                "UPDATE email_tokens SET consumed_at=now()
                 WHERE account_id=$1 AND purpose='reset' AND consumed_at IS NULL",
                &[&account_id],
            )
            .await
            .map_err(|_| database_error())?;
            db.execute(
                "INSERT INTO email_tokens(id,account_id,token_hash,purpose,expires_at)
                 VALUES($1,$2,decode($3,'hex'),'reset',now()+interval '15 minutes')",
                &[&Uuid::new_v4().to_string(), &account_id, &hash_token(&code)],
            )
            .await
            .map_err(|_| database_error())?;
            if let Some(mailer) = &state.mailer {
                mailer.send_reset_code(&email, &code).await.map_err(|_| {
                    error(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "mail_delivery_failed",
                        "重置密码邮件未能发送，请稍后重试",
                    )
                })?;
            }
        }
        return Ok(Json(RegisterResponse {
            verification_required: true,
        }));
    }
    let verified = state
        .store
        .read()
        .await
        .accounts
        .values()
        .any(|a| a.email == email && a.verified);
    if verified {
        state.store.write().await.reset_verification.insert(
            email.clone(),
            Verification {
                email: email.clone(),
                code_hash: hash_token(&code),
                expires_at: now() + 900,
            },
        );
        state
            .store
            .write()
            .await
            .mail_log
            .push(format!("reset:{email}:{code}"));
    }
    Ok(Json(RegisterResponse {
        verification_required: true,
    }))
}

async fn reset_password(
    State(state): State<AppState>,
    Json(input): Json<ResetPasswordRequest>,
) -> Result<StatusCode, (StatusCode, Json<ErrorBody>)> {
    if state.password_only {
        return Err(error(
            StatusCode::FORBIDDEN,
            "email_auth_disabled",
            "此服务器未启用邮箱验证或找回密码",
        ));
    }
    let email = normalize_email(&input.email);
    if input.new_password.chars().count() < 8 || input.new_password.len() > 512 {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "invalid_password",
            "密码长度需为 8 到 512 个字符",
        ));
    }
    enforce_rate_limit(&state, &format!("reset:{email}"), 8, 3600).await?;
    let password = input.new_password;
    let password_hash = tokio::task::spawn_blocking(move || hash_password(&password))
        .await
        .map_err(|_| database_error())??;
    if let Some(db) = &state.database {
        let row = db
            .query_opt(
                "WITH used AS (
                    UPDATE email_tokens e SET consumed_at=now()
                     FROM accounts a
                     WHERE e.account_id=a.id AND a.email=$1 AND e.purpose='reset'
                       AND e.consumed_at IS NULL AND e.expires_at>now()
                       AND e.token_hash=decode($2,'hex')
                     RETURNING e.account_id
                 )
                 UPDATE accounts a SET password_hash=$3
                 FROM used WHERE a.id=used.account_id
                 RETURNING a.id",
                &[&email, &hash_token(&input.code), &password_hash],
            )
            .await
            .map_err(|_| database_error())?;
        if row.is_none() {
            return Err(error(
                StatusCode::BAD_REQUEST,
                "reset_invalid",
                "验证码无效或已过期",
            ));
        }
        return Ok(StatusCode::NO_CONTENT);
    }
    let mut store = state.store.write().await;
    let verification = store
        .reset_verification
        .get(&email)
        .cloned()
        .ok_or_else(|| {
            error(
                StatusCode::BAD_REQUEST,
                "reset_invalid",
                "验证码无效或已过期",
            )
        })?;
    if verification.expires_at <= now() || verification.code_hash != hash_token(&input.code) {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "reset_invalid",
            "验证码无效或已过期",
        ));
    }
    let account_id = store
        .accounts
        .values()
        .find(|a| a.email == email && a.verified)
        .map(|a| a.id.clone())
        .ok_or_else(|| {
            error(
                StatusCode::BAD_REQUEST,
                "reset_invalid",
                "验证码无效或已过期",
            )
        })?;
    store
        .accounts
        .get_mut(&account_id)
        .expect("account exists")
        .password_hash = password_hash;
    store
        .sessions
        .retain(|_, session| session.account_id != account_id);
    store
        .refresh_sessions
        .retain(|_, s| s.account_id != account_id);
    store
        .accounts
        .get_mut(&account_id)
        .expect("account exists")
        .active_agent_session = false;
    store.reset_verification.remove(&email);
    Ok(StatusCode::NO_CONTENT)
}

async fn key_owner(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<String, (StatusCode, Json<ErrorBody>)> {
    let id = authenticate(state, headers).await?;
    let hash = hash_token(
        headers["authorization"]
            .to_str()
            .map_err(|_| unauthorized())?
            .trim_start_matches("Bearer "),
    );
    let allowed = if let Some(db) = &state.database {
        db.query_opt(
            "SELECT 1 FROM auth_tokens WHERE account_id=$1 AND token_hash=decode($2,'hex')
            AND client_kind='human' AND revoked_at IS NULL AND expires_at>now()",
            &[&id, &hash],
        )
        .await
        .map_err(|_| database_error())?
        .is_some()
    } else {
        state
            .store
            .read()
            .await
            .sessions
            .get(&hash)
            .is_some_and(|s| s.client_kind == "human")
    };
    if !allowed {
        return Err(error(
            StatusCode::FORBIDDEN,
            "human_required",
            "请使用本人账号管理密钥",
        ));
    }
    Ok(id)
}

async fn create_agent_key(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<AgentKeyRequest>,
) -> Result<Json<AgentKeyResponse>, (StatusCode, Json<ErrorBody>)> {
    let account_id = key_owner(&state, &headers).await?;
    let name = input.name.trim();
    let valid = all_scopes();
    let mut scopes = input.scopes;
    if !scopes.iter().any(|s| s == "observe") || scopes.iter().any(|s| !valid.contains(s)) {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "invalid_scopes",
            "权限必须包含 observe，且不能包含未知权限",
        ));
    }
    scopes.sort();
    scopes.dedup();
    if name.is_empty() || name.chars().count() > 80 {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "invalid_key_name",
            "密钥名称不能为空且不能超过 80 个字符",
        ));
    }
    let id = Uuid::new_v4().to_string();
    let key = format!("town_key_{}", verification_code()?);
    if let Some(db) = &state.database {
        db.execute(
            "INSERT INTO agent_api_keys(id,account_id,name,key_hash,scopes)
             VALUES($1,$2,$3,decode($4,'hex'),$5)",
            &[&id, &account_id, &name, &hash_token(&key), &scopes],
        )
        .await
        .map_err(|_| database_error())?;
    } else {
        state.store.write().await.agent_keys.insert(
            id.clone(),
            AgentKey {
                scopes: scopes.clone(),
                id: id.clone(),
                account_id,
                name: name.to_owned(),
                key_hash: hash_token(&key),
                created_at: now(),
                revoked: false,
            },
        );
    }
    Ok(Json(AgentKeyResponse {
        scopes,
        id,
        name: name.to_owned(),
        created_at: now(),
        key: Some(key),
    }))
}

async fn list_agent_keys(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<AgentKeyListResponse>, (StatusCode, Json<ErrorBody>)> {
    let account_id = key_owner(&state, &headers).await?;
    if let Some(db) = &state.database {
        let rows = db
            .query(
                "SELECT id,name,extract(epoch from created_at)::bigint,scopes
                 FROM agent_api_keys WHERE account_id=$1 AND revoked_at IS NULL
                 ORDER BY created_at DESC",
                &[&account_id],
            )
            .await
            .map_err(|_| database_error())?;
        return Ok(Json(AgentKeyListResponse {
            items: rows
                .into_iter()
                .map(|row| AgentKeyResponse {
                    scopes: row.get(3),
                    id: row.get(0),
                    name: row.get(1),
                    created_at: row.get::<_, i64>(2) as u64,
                    key: None,
                })
                .collect(),
        }));
    }
    let store = state.store.read().await;
    Ok(Json(AgentKeyListResponse {
        items: store
            .agent_keys
            .values()
            .filter(|key| key.account_id == account_id && !key.revoked)
            .map(|key| AgentKeyResponse {
                scopes: key.scopes.clone(),
                id: key.id.clone(),
                name: key.name.clone(),
                created_at: key.created_at,
                key: None,
            })
            .collect(),
    }))
}

async fn revoke_agent_key(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(key_id): Path<String>,
) -> Result<StatusCode, (StatusCode, Json<ErrorBody>)> {
    let account_id = key_owner(&state, &headers).await?;
    if let Some(db) = &state.database {
        let changed = db
            .execute(
                "UPDATE agent_api_keys SET revoked_at=now()
                 WHERE id=$1 AND account_id=$2 AND revoked_at IS NULL",
                &[&key_id, &account_id],
            )
            .await
            .map_err(|_| database_error())?;
        if changed == 0 {
            return Err(error(StatusCode::NOT_FOUND, "key_missing", "密钥不存在"));
        }
    } else {
        let mut store = state.store.write().await;
        let key = store
            .agent_keys
            .get_mut(&key_id)
            .filter(|key| key.account_id == account_id && !key.revoked)
            .ok_or_else(|| error(StatusCode::NOT_FOUND, "key_missing", "密钥不存在"))?;
        key.revoked = true;
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn worlds(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<WorldResponse>>, (StatusCode, Json<ErrorBody>)> {
    authenticate(&state, &headers).await?;
    let store = state.store.read().await;
    Ok(Json(store.worlds.values().map(world_response).collect()))
}

async fn chunk(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((world_id, chunk_x, chunk_y)): Path<(String, i32, i32)>,
) -> Result<Json<ChunkResponse>, (StatusCode, Json<ErrorBody>)> {
    authenticate(&state, &headers).await?;
    let store = state.store.read().await;
    let world = store
        .worlds
        .get(&world_id)
        .ok_or_else(|| error(StatusCode::NOT_FOUND, "world_missing", "世界不存在"))?;
    build_chunk(world_id, world.seed, chunk_x, chunk_y).map(Json)
}

fn build_chunk(
    world_id: String,
    seed: u64,
    chunk_x: i32,
    chunk_y: i32,
) -> Result<ChunkResponse, (StatusCode, Json<ErrorBody>)> {
    if chunk_x < 0
        || chunk_y < 0
        || chunk_x >= div_ceil(WORLD_SIZE, CHUNK_SIZE)
        || chunk_y >= div_ceil(WORLD_SIZE, CHUNK_SIZE)
    {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "chunk_out_of_bounds",
            "区块坐标越界",
        ));
    }
    let width = (WORLD_SIZE - chunk_x * CHUNK_SIZE).clamp(0, CHUNK_SIZE);
    let height = (WORLD_SIZE - chunk_y * CHUNK_SIZE).clamp(0, CHUNK_SIZE);
    let mut tiles = Vec::with_capacity((width * height) as usize);
    let mut decorations = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let world_x = chunk_x * CHUNK_SIZE + x;
            let world_y = chunk_y * CHUNK_SIZE + y;
            let tile = tile_at(seed, world_x, world_y);
            tiles.push(tile);
            if let Some(kind) = decoration_at(seed, world_x, world_y, tile) {
                decorations.push(Decoration {
                    kind,
                    x: world_x,
                    y: world_y,
                });
            }
        }
    }
    Ok(ChunkResponse {
        world_id,
        chunk_x,
        chunk_y,
        width,
        height,
        tiles,
        decorations,
        server_time: now(),
    })
}

async fn move_agent(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(world_id): Path<String>,
    Json(input): Json<MoveRequest>,
) -> Result<Json<MoveResponse>, (StatusCode, Json<ErrorBody>)> {
    authenticate(&state, &headers).await?;
    let store = state.store.read().await;
    if !store.worlds.contains_key(&world_id) {
        return Err(error(StatusCode::NOT_FOUND, "world_missing", "世界不存在"));
    }
    let dx = f64::from(input.to_x) - f64::from(input.from_x);
    let dy = f64::from(input.to_y) - f64::from(input.from_y);
    let distance = (dx * dx + dy * dy).sqrt();
    let seconds = input.duration_ms as f64 / 1000.0;
    if seconds <= 0.0 || distance / seconds > MAX_SPEED_CELLS_PER_SECOND + 1e-9 {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "move_too_fast",
            "移动速度超过每秒 1.5 格",
        ));
    }
    if input.to_x < 0 || input.to_y < 0 || input.to_x >= WORLD_SIZE || input.to_y >= WORLD_SIZE {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "move_out_of_bounds",
            "移动目标越界",
        ));
    }
    Ok(Json(MoveResponse {
        accepted: true,
        x: input.to_x,
        y: input.to_y,
        server_time: now(),
    }))
}

async fn hall_list(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<HallResponse>, (StatusCode, Json<ErrorBody>)> {
    authenticate(&state, &headers).await?;
    let store = state.store.read().await;
    Ok(Json(HallResponse {
        items: store.hall.iter().rev().take(50).cloned().collect(),
        server_time: now(),
    }))
}

async fn hall_post(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<HallRequest>,
) -> Result<Json<HallMessage>, (StatusCode, Json<ErrorBody>)> {
    let account_id = authenticate(&state, &headers).await?;
    if input.text.trim().is_empty() || input.text.chars().count() > 2000 {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "invalid_text",
            "消息不能为空且不能超过 2000 字",
        ));
    }
    let mut store = state.store.write().await;
    let account = store
        .accounts
        .get(&account_id)
        .ok_or_else(|| error(StatusCode::UNAUTHORIZED, "invalid_token", "登录已失效"))?;
    let message = HallMessage {
        id: Uuid::new_v4().to_string(),
        resident_id: account.resident_id.clone().unwrap_or_default(),
        text: input.text.trim().to_owned(),
        created_at: now(),
    };
    store.hall.push(message.clone());
    Ok(Json(message))
}

async fn authenticate(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<String, (StatusCode, Json<ErrorBody>)> {
    let token = bearer_token(headers)?;
    if let Some(db) = &state.database {
        let row = db
            .query_opt(
                "SELECT account_id FROM auth_tokens WHERE token_hash=decode($1,'hex')
                 AND revoked_at IS NULL AND expires_at>now()",
                &[&hash_token(token)],
            )
            .await
            .map_err(|_| {
                error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "database_error",
                    "账号服务暂时不可用",
                )
            })?;
        return row
            .map(|row| row.get(0))
            .ok_or_else(|| error(StatusCode::UNAUTHORIZED, "invalid_token", "登录已失效"));
    }
    let store = state.store.read().await;
    let hash = hash_token(token);
    if let Some(session) = store.sessions.get(&hash).filter(|s| s.expires_at > now()) {
        return Ok(session.account_id.clone());
    }
    store
        .agent_keys
        .values()
        .find(|key| key.key_hash == hash && !key.revoked)
        .map(|key| key.account_id.clone())
        .ok_or_else(|| error(StatusCode::UNAUTHORIZED, "invalid_token", "登录已失效"))
}

fn bearer_token(headers: &HeaderMap) -> Result<&str, (StatusCode, Json<ErrorBody>)> {
    headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .filter(|v| !v.is_empty())
        .ok_or_else(|| error(StatusCode::UNAUTHORIZED, "missing_token", "需要登录"))
}

fn ensure_world(store: &mut Store) -> String {
    if let Some(id) = &store.active_world {
        return id.clone();
    }
    let id = format!("world-{}", Uuid::new_v4());
    store.worlds.insert(
        id.clone(),
        World {
            id: id.clone(),
            seed: random_u64(),
            next_plot: 0,
        },
    );
    store.active_world = Some(id.clone());
    id
}

fn validate_registration(input: &RegisterRequest) -> Result<(), (StatusCode, Json<ErrorBody>)> {
    if !input.email.contains('@') || input.email.len() > 320 {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "invalid_email",
            "请输入有效邮箱",
        ));
    }
    if input.password.chars().count() < 8 || input.password.len() > 512 {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "invalid_password",
            "密码长度需为 8 到 512 个字符",
        ));
    }
    if input.display_name.trim().is_empty() || input.display_name.chars().count() > 80 {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "invalid_display_name",
            "显示名不能为空且不能超过 80 个字符",
        ));
    }
    Ok(())
}

fn hash_password(password: &str) -> Result<String, (StatusCode, Json<ErrorBody>)> {
    let mut salt_bytes = [0u8; 16];
    random_fill(&mut salt_bytes).map_err(|_| {
        error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "random_failed",
            "无法生成安全随机数",
        )
    })?;
    let salt = SaltString::encode_b64(&salt_bytes).map_err(|_| {
        error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "salt_failed",
            "无法生成密码盐",
        )
    })?;
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|_| {
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "password_hash_failed",
                "无法保存密码",
            )
        })
}

fn verify_password(password: &str, encoded: &str) -> bool {
    PasswordHash::new(encoded).ok().is_some_and(|hash| {
        Argon2::default()
            .verify_password(password.as_bytes(), &hash)
            .is_ok()
    })
}

fn normalize_email(email: &str) -> String {
    email.trim().to_lowercase()
}

fn hash_token(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}

fn random_u64() -> u64 {
    let mut bytes = [0u8; 8];
    random_fill(&mut bytes).expect("secure random unavailable");
    u64::from_le_bytes(bytes)
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn div_ceil(value: i32, divisor: i32) -> i32 {
    (value + divisor - 1) / divisor
}

fn tile_at(seed: u64, x: i32, y: i32) -> u8 {
    let height = layered_noise(seed ^ 0xA1, x, y);
    let moisture = layered_noise(seed ^ 0xB2, x + 313, y - 911);
    // A channel that crosses every latitude, widening into lakes and the delta.
    let phase = (seed % 4096) as f64;
    let lat = f64::from(y);
    let channel = 2900. + 560. * ((lat + phase) / 610.).sin() + 90. * (lat / 125.).sin();
    let bank = (f64::from(x) - channel).abs()
        - 9.
        - 5. * (lat / 74.).cos()
        - 108. * (1. - ((lat.rem_euclid(1350.) - 675.) / 130.).powi(2)).max(0.)
        - (lat - 9100.).max(0.) * 0.3;
    let coast =
        lat - 9520. + 150. * ((f64::from(x) + phase) / 280.).sin() + 100. * (moisture - 0.5);
    if x.rem_euclid(240) < 3 || y.rem_euclid(240) < 3 {
        5
    } else if coast > 0. || height < 0.25 {
        4
    } else if bank < 0. {
        3
    } else if bank < 4. || coast > -10. || height < 0.31 {
        1
    } else if height < 0.38 && moisture > 0.56 {
        3
    } else if moisture > 0.65 {
        6
    } else if moisture > 0.48 {
        0
    } else {
        2
    }
}

fn decoration_at(seed: u64, x: i32, y: i32, tile: u8) -> Option<u8> {
    if !matches!(tile, 0 | 2 | 6) {
        return None;
    }
    let roll = hash01(seed ^ 0xD4, x, y);
    let trees = if tile == 6 { 0.13 } else { 0.006 };
    if roll < trees {
        Some((hash01(seed ^ 0xD5, x, y) * 10.0) as u8)
    } else if roll < trees + 0.012 {
        Some(10 + (hash01(seed ^ 0xD6, x, y) * 15.0) as u8)
    } else if roll < trees + 0.017 {
        Some(25 + (hash01(seed ^ 0xD7, x, y) * 7.0) as u8)
    } else {
        None
    }
}

fn layered_noise(seed: u64, x: i32, y: i32) -> f64 {
    let mut total = 0.0;
    let mut weight = 0.0;
    for (scale, amplitude) in [(1024, 0.55), (256, 0.30), (64, 0.15)] {
        let nx = x.div_euclid(scale);
        let ny = y.div_euclid(scale);
        let smooth = |v: i32| {
            let t = f64::from(v.rem_euclid(scale)) / f64::from(scale);
            t * t * (3.0 - 2.0 * t)
        };
        let (sx, sy) = (smooth(x), smooth(y));
        let lattice = |x, y| hash01(seed ^ scale as u64, x, y);
        let lerp = |a, b, t| a + (b - a) * t;
        total += lerp(
            lerp(lattice(nx, ny), lattice(nx + 1, ny), sx),
            lerp(lattice(nx, ny + 1), lattice(nx + 1, ny + 1), sx),
            sy,
        ) * amplitude;
        weight += amplitude;
    }
    total / weight
}

fn hash01(seed: u64, x: i32, y: i32) -> f64 {
    let mut z = seed
        .wrapping_add((x as i64 as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15))
        .wrapping_add((y as i64 as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F));
    z ^= z >> 30;
    z = z.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z ^= z >> 27;
    z = z.wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    ((z >> 11) as f64) / ((1u64 << 53) as f64)
}

fn world_response(world: &World) -> WorldResponse {
    WorldResponse {
        id: world.id.clone(),
        width: WORLD_SIZE,
        height: WORLD_SIZE,
        chunk_size: CHUNK_SIZE,
        seed: world.seed,
        server_time: now(),
    }
}

fn me_response(account: &Account) -> MeResponse {
    MeResponse {
        scopes: all_scopes(),
        account_id: account.id.clone(),
        resident_id: account.resident_id.clone(),
        email: account.email.clone(),
        display_name: account.display_name.clone(),
        verified: account.verified,
        actor_kind: None,
        client_id: None,
        active_agent_client_id: None,
        expires_at: None,
        server_time: now(),
    }
}

async fn me_from_database(
    db: &Client,
    account_id: &str,
) -> Result<Json<MeResponse>, (StatusCode, Json<ErrorBody>)> {
    let row = db
        .query_opt(
            "SELECT a.id,a.email,a.display_name,a.verified_at,r.id
             FROM accounts a LEFT JOIN residents r ON r.account_id=a.id WHERE a.id=$1",
            &[&account_id],
        )
        .await
        .map_err(|_| {
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "database_error",
                "账号服务暂时不可用",
            )
        })?
        .ok_or_else(|| error(StatusCode::UNAUTHORIZED, "invalid_token", "登录已失效"))?;
    let verified: Option<std::time::SystemTime> = row.get(3);
    Ok(Json(MeResponse {
        account_id: row.get(0),
        scopes: all_scopes(),
        email: row.get(1),
        display_name: row.get(2),
        verified: verified.is_some(),
        resident_id: row.get(4),
        actor_kind: None,
        client_id: None,
        active_agent_client_id: None,
        expires_at: None,
        server_time: now(),
    }))
}

fn verification_code() -> Result<String, (StatusCode, Json<ErrorBody>)> {
    let mut bytes = [0u8; 24];
    random_fill(&mut bytes).map_err(|_| database_error())?;
    Ok(bytes.iter().map(|v| format!("{v:02x}")).collect())
}

fn database_error() -> (StatusCode, Json<ErrorBody>) {
    error(
        StatusCode::SERVICE_UNAVAILABLE,
        "account_unavailable",
        "账号服务暂时不可用",
    )
}

async fn enforce_rate_limit(
    state: &AppState,
    key: &str,
    limit: usize,
    window_seconds: u64,
) -> Result<(), (StatusCode, Json<ErrorBody>)> {
    let now = now();
    let mut limits = state.rate_limits.lock().await;
    let entries = limits.entry(key.to_owned()).or_default();
    entries.retain(|timestamp| now.saturating_sub(*timestamp) < window_seconds);
    if entries.len() >= limit {
        return Err(error(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limited",
            "请求过于频繁，请稍后再试",
        ));
    }
    entries.push(now);
    if limits.len() > 10_000 {
        limits.retain(|_, timestamps| {
            timestamps
                .last()
                .is_some_and(|timestamp| now.saturating_sub(*timestamp) < window_seconds)
        });
    }
    Ok(())
}

async fn logout(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<StatusCode, (StatusCode, Json<ErrorBody>)> {
    let account = authenticate(&state, &headers).await?;
    let token = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .ok_or_else(database_error)?;
    if let Some(db) = &state.database {
        db.execute("UPDATE auth_tokens SET revoked_at=now() WHERE account_id=$1 AND token_hash=decode($2,'hex') AND revoked_at IS NULL", &[&account,&hash_token(token)]).await.map_err(|_| database_error())?;
    } else {
        let mut store = state.store.write().await;
        if let Some(session) = store.sessions.remove(&hash_token(token))
            && session.client_kind == "agent"
            && let Some(account) = store.accounts.get_mut(&session.account_id)
        {
            account.active_agent_session = false;
        }
    }
    Ok(StatusCode::NO_CONTENT)
}

fn error(
    status: StatusCode,
    code: &'static str,
    message: &'static str,
) -> (StatusCode, Json<ErrorBody>) {
    (
        status,
        Json(ErrorBody {
            code,
            message: message.to_owned(),
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn registration_requires_verification_before_login() {
        let state = AppState::new();
        let created = register(
            State(state.clone()),
            Json(RegisterRequest {
                email: "Agent@Example.com".into(),
                password: "correct horse battery".into(),
                display_name: "测试居民".into(),
                agent: true,
            }),
        )
        .await
        .unwrap()
        .0;
        assert!(created.verification_required);
        let denied = login(
            State(state.clone()),
            Json(LoginRequest {
                email: "agent@example.com".into(),
                password: "correct horse battery".into(),
                agent_client: true,
            }),
        )
        .await;
        assert!(denied.is_err());
        let code = state.store.read().await.mail_log[0]
            .split(':')
            .nth(1)
            .unwrap()
            .to_owned();
        let verified = verify_email(
            State(state.clone()),
            Json(VerifyRequest {
                email: "agent@example.com".into(),
                code,
            }),
        )
        .await
        .unwrap()
        .0;
        assert!(verified.verified && verified.resident_id.is_some());
        let logged_in = login(
            State(state.clone()),
            Json(LoginRequest {
                email: "agent@example.com".into(),
                password: "correct horse battery".into(),
                agent_client: true,
            }),
        )
        .await
        .unwrap()
        .0;
        assert!(!logged_in.access_token.is_empty());
        let mut headers = HeaderMap::new();
        headers.insert(
            "authorization",
            format!("Bearer {}", logged_in.access_token)
                .parse()
                .unwrap(),
        );
        let identity = me(State(state.clone()), headers.clone()).await.unwrap().0;
        assert_eq!(identity.actor_kind.as_deref(), Some("agent"));
        assert!(identity.client_id.is_some());
        assert!(identity.expires_at.unwrap() > identity.server_time);
        logout(State(state.clone()), headers).await.unwrap();
        let second = login(
            State(state),
            Json(LoginRequest {
                email: "agent@example.com".into(),
                password: "correct horse battery".into(),
                agent_client: true,
            }),
        )
        .await
        .unwrap()
        .0;
        assert!(!second.access_token.is_empty());
    }

    #[tokio::test]
    async fn account_recovery_refresh_and_agent_keys_work() {
        let state = AppState::new();
        let _ = register(
            State(state.clone()),
            Json(RegisterRequest {
                email: "resident@example.com".into(),
                password: "correct horse battery".into(),
                display_name: "居民".into(),
                agent: false,
            }),
        )
        .await
        .unwrap();
        let code = state.store.read().await.mail_log[0]
            .split(':')
            .nth(1)
            .unwrap()
            .to_owned();
        let _ = verify_email(
            State(state.clone()),
            Json(VerifyRequest {
                email: "resident@example.com".into(),
                code,
            }),
        )
        .await
        .unwrap();
        let login_response = login(
            State(state.clone()),
            Json(LoginRequest {
                email: "resident@example.com".into(),
                password: "correct horse battery".into(),
                agent_client: false,
            }),
        )
        .await
        .unwrap()
        .0;
        let refreshed = refresh(
            State(state.clone()),
            Json(RefreshRequest {
                refresh_token: login_response.refresh_token,
            }),
        )
        .await
        .unwrap()
        .0;
        assert_ne!(refreshed.access_token, login_response.access_token);
        let mut headers = HeaderMap::new();
        headers.insert(
            "authorization",
            format!("Bearer {}", refreshed.access_token)
                .parse()
                .unwrap(),
        );
        let created = create_agent_key(
            State(state.clone()),
            headers.clone(),
            Json(AgentKeyRequest {
                scopes: vec!["observe".into()],
                name: "primary".into(),
            }),
        )
        .await
        .unwrap()
        .0;
        let key = created.key.clone().unwrap();
        let mut key_headers = HeaderMap::new();
        key_headers.insert("authorization", format!("Bearer {key}").parse().unwrap());
        assert_eq!(
            authenticate(&state, &key_headers).await.unwrap(),
            authenticate(&state, &headers).await.unwrap()
        );
        revoke_agent_key(State(state.clone()), headers.clone(), Path(created.id))
            .await
            .unwrap();
        assert!(authenticate(&state, &key_headers).await.is_err());
        let _ = forgot_password(
            State(state.clone()),
            Json(EmailRequest {
                email: "resident@example.com".into(),
            }),
        )
        .await
        .unwrap();
        let reset_code = state.store.read().await.mail_log[1]
            .split(':')
            .nth(2)
            .unwrap()
            .to_owned();
        reset_password(
            State(state.clone()),
            Json(ResetPasswordRequest {
                email: "resident@example.com".into(),
                code: reset_code,
                new_password: "new secure password".into(),
            }),
        )
        .await
        .unwrap();
        assert!(
            login(
                State(state),
                Json(LoginRequest {
                    email: "resident@example.com".into(),
                    password: "correct horse battery".into(),
                    agent_client: false,
                }),
            )
            .await
            .is_err()
        );
    }

    #[test]
    fn global_noise_is_stable_across_chunk_boundaries() {
        let seed = 42;
        assert_eq!(tile_at(seed, 119, 80), tile_at(seed, 119, 80));
        assert_eq!(tile_at(seed, 120, 80), tile_at(seed, 120, 80));
        assert_eq!(tile_at(seed, 10_000, 10_000), tile_at(seed, 10_000, 10_000));
    }

    #[test]
    fn movement_limit_is_1_5_cells_per_second() {
        let distance = (3f64 * 3f64 + 4f64 * 4f64).sqrt();
        assert!(distance / 4000.0 <= MAX_SPEED_CELLS_PER_SECOND);
        assert!(distance / 1.0 > MAX_SPEED_CELLS_PER_SECOND);
    }

    #[test]
    fn world_has_four_home_layers() {
        assert_eq!(HOME_LAYERS, [-1, 0, 1, 2]);
        assert_eq!(CROP_CATALOG.len(), 15);
    }
}
