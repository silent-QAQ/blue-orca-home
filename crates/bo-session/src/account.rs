//! Shared-account client for api.mcour.homes (new-api protocol).
//! Uses the same credentials as the web console and provisions an application
//! API key automatically so chat/drawing/TTS/STT work without manual setup.
use crate::Platform;
use bo_storage::{
    account, archive, chat,
    providers::{self, Provider, SecretUpdate},
};
use reqwest::{Client, Method, Response, header};
use serde_json::{Value, json};
use std::{
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

pub const SERVER: &str = "https://api.mcour.homes:26555";
const API_BASE: &str = "https://api.mcour.homes:26555/v1";
const LEGACY_SERVER: &str = "https://api.dafeiyu.bond";
pub(crate) const PROVIDER_ID: &str = "dafeiyu_account";
const TOKEN_NAME: &str = "大肥鱼之家自动密钥";
const REFRESH_COOKIE: &str = "new_api_refresh";
const MAX_MODELS: usize = 200;

fn client() -> Result<Client, String> {
    Client::builder()
        .timeout(std::time::Duration::from_secs(25))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| "无法初始化网络客户端".into())
}

fn aad(server: &str, field: &str) -> Vec<u8> {
    format!("bo-account-v1\0{}\0{}", server, field).into_bytes()
}

fn seal_token(key: &dyn Platform, field: &str, plain: &str) -> Result<Vec<u8>, String> {
    key.seal(aad(SERVER, field), plain.as_bytes().to_vec())
        .filter(|bytes| !bytes.is_empty())
        .ok_or_else(|| "系统密钥不可用，未能保存账号凭据".into())
}

fn unseal_token(
    key: &dyn Platform,
    field: &str,
    cipher: Vec<u8>,
) -> Result<(Zeroizing<String>, bool), String> {
    let (bytes, migrated) = if let Some(bytes) = key.decrypt(aad(SERVER, field), cipher.clone()) {
        (bytes, false)
    } else if let Some(bytes) = key.decrypt(aad(LEGACY_SERVER, field), cipher) {
        (bytes, true)
    } else {
        return Err("账号凭据无法解密，请重新登录".into());
    };
    if bytes.is_empty() {
        return Err("账号凭据无法解密，请重新登录".into());
    }
    let text = String::from_utf8(bytes).map_err(|_| "账号凭据无效，请重新登录".to_owned())?;
    Ok((Zeroizing::new(text), migrated))
}

fn stored_token(
    dir: &Path,
    key: &dyn Platform,
    field: &str,
) -> Result<Option<Zeroizing<String>>, String> {
    match account::secret(dir, field).map_err(|_| "读取账号凭据失败".to_owned())? {
        Some(cipher) => {
            let (token, migrated) = unseal_token(key, field, cipher)?;
            if migrated {
                account::put_secret(dir, field, &seal_token(key, field, &token)?)
                    .map_err(|_| "无法迁移账号凭据，请重新登录".to_owned())?;
            }
            Ok(Some(token))
        }
        None => Ok(None),
    }
}

fn provider_context(p: &Provider) -> Vec<u8> {
    format!("bo-provider-v1\0{}\0{}\0{}", p.id, p.protocol, p.base_url).into_bytes()
}

fn cookie_from(response: &Response) -> Option<String> {
    response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|value| {
            let raw = value.to_str().ok()?;
            let pair = raw.split(';').next()?.trim();
            let (name, value) = pair.split_once('=')?;
            (name.trim() == REFRESH_COOKIE && !value.trim().is_empty())
                .then(|| value.trim().to_owned())
        })
        .next()
}

fn expires_soon(profile: Option<&Value>) -> bool {
    let Some(expires) = profile.and_then(|p| p["access_expires_at"].as_i64()) else {
        return false;
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64;
    expires > 0 && expires <= now + 60_000
}

async fn envelope(response: Response) -> Result<Value, String> {
    let status = response.status();
    let body: Value = response
        .json()
        .await
        .map_err(|_| "服务响应无法解析".to_owned())?;
    if body["success"] == false || !status.is_success() {
        let message = body["message"]
            .as_str()
            .or_else(|| body["error"]["message"].as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("请求失败，请稍后重试");
        return Err(message.to_owned());
    }
    Ok(body)
}

fn save_session(
    dir: &Path,
    key: &dyn Platform,
    access: &str,
    refresh: Option<&str>,
    user: &Value,
    expires: Value,
) -> Result<(), String> {
    account::set_server(dir, SERVER).map_err(|_| "保存账号信息失败".to_owned())?;
    account::put_secret(
        dir,
        account::ACCESS_TOKEN,
        &seal_token(key, account::ACCESS_TOKEN, access)?,
    )
    .map_err(|_| "保存登录状态失败".to_owned())?;
    if let Some(refresh) = refresh.filter(|s| !s.is_empty()) {
        account::put_secret(
            dir,
            account::REFRESH_TOKEN,
            &seal_token(key, account::REFRESH_TOKEN, refresh)?,
        )
        .map_err(|_| "保存登录状态失败".to_owned())?;
    }
    let profile = json!({
        "server": SERVER,
        "user": user,
        "access_expires_at": expires,
    });
    account::set_profile(dir, &profile).map_err(|_| "保存账号信息失败".to_owned())?;
    Ok(())
}

async fn do_refresh(client: &Client, dir: &Path, key: &dyn Platform) -> Result<String, String> {
    let refresh =
        stored_token(dir, key, account::REFRESH_TOKEN)?.ok_or("登录已过期，请重新登录")?;
    let response = client
        .request(Method::POST, format!("{SERVER}/api/user/auth/refresh"))
        .header(
            header::COOKIE,
            format!("{REFRESH_COOKIE}={}", refresh.as_str()),
        )
        .header(header::ORIGIN, SERVER)
        .send()
        .await
        .map_err(|_| "无法连接大肥鱼中转站".to_owned())?;
    let cookie = cookie_from(&response);
    let body = envelope(response).await?;
    let data = &body["data"];
    let access = data["access_token"].as_str().ok_or("刷新登录失败")?;
    save_session(
        dir,
        key,
        access,
        cookie.as_deref(),
        &data["user"],
        data["access_expires_at"].clone(),
    )?;
    Ok(access.to_owned())
}

async fn access_token(
    client: &Client,
    dir: &Path,
    key: &dyn Platform,
) -> Result<Zeroizing<String>, String> {
    let profile = account::profile(dir).map_err(|_| "读取账号信息失败".to_owned())?;
    if expires_soon(profile.as_ref()) {
        do_refresh(client, dir, key).await?;
    }
    if let Some(token) = stored_token(dir, key, account::ACCESS_TOKEN)? {
        return Ok(token);
    }
    do_refresh(client, dir, key).await.map(Zeroizing::new)
}

async fn authed_get(
    client: &Client,
    dir: &Path,
    key: &dyn Platform,
    path: &str,
) -> Result<Value, String> {
    let mut token = access_token(client, dir, key).await?;
    for attempt in 0..2 {
        let response = client
            .request(Method::GET, format!("{SERVER}{path}"))
            .bearer_auth(token.as_str())
            .send()
            .await
            .map_err(|_| "无法连接大肥鱼中转站".to_owned())?;
        if response.status() == reqwest::StatusCode::UNAUTHORIZED && attempt == 0 {
            token = do_refresh(client, dir, key).await.map(Zeroizing::new)?;
            continue;
        }
        return envelope(response).await;
    }
    Err("登录已过期，请重新登录".into())
}

async fn user_models(
    client: &Client,
    dir: &Path,
    key: &dyn Platform,
    group: &str,
) -> Result<Vec<Value>, String> {
    let group = group.trim();
    if group.is_empty() || group.len() > 128 || group.chars().any(char::is_control) {
        return Err("请选择有效的中转站分组".into());
    }
    let token = access_token(client, dir, key).await?;
    let response = client
        .request(Method::GET, format!("{SERVER}/api/user/models"))
        .bearer_auth(token.as_str())
        .query(&[("group", group)])
        .send()
        .await
        .map_err(|_| "无法读取中转站模型列表".to_owned())?;
    Ok(envelope(response).await?["data"]
        .as_array()
        .cloned()
        .unwrap_or_default())
}

fn status(dir: &Path) -> Result<Value, String> {
    let profile = account::profile(dir).map_err(|_| "读取账号信息失败".to_owned())?;
    let logged_in = profile.as_ref().is_some_and(|p| p["user"].is_object())
        && account::secret(dir, account::ACCESS_TOKEN)
            .ok()
            .flatten()
            .is_some();
    let provider = providers::list(dir)
        .ok()
        .and_then(|list| list.into_iter().find(|p| p.id == PROVIDER_ID));
    let user = profile
        .as_ref()
        .and_then(|p| p.get("user"))
        .cloned()
        .unwrap_or(Value::Null);
    Ok(json!({
        "logged_in": logged_in,
        "server": SERVER,
        "user": user,
        "quota": user["quota"],
        "group": user["group"],
        "has_key": provider.as_ref().is_some_and(|p| p.has_key),
        "provider_id": PROVIDER_ID,
        "provider_base_url": API_BASE,
        "key_name": TOKEN_NAME,
        "selected_group": account::selected_group(dir)
            .map_err(|_| "读取账号分组失败".to_owned())?
            .unwrap_or_default(),
    }))
}

pub(crate) fn managed_provider(
    dir: &Path,
    key: &dyn Platform,
    activate: bool,
) -> Result<Provider, String> {
    let mut p = providers::list(dir)
        .map_err(|_| "读取连接失败".to_owned())?
        .into_iter()
        .find(|p| p.id == PROVIDER_ID)
        .unwrap_or(Provider {
            id: PROVIDER_ID.into(),
            name: "大肥鱼中转站".into(),
            protocol: "openai-compatible".into(),
            base_url: API_BASE.into(),
            enabled: true,
            timeout_seconds: 120,
            revision: 0,
            has_key: false,
        });
    if p.revision == 0
        || (activate && !p.enabled)
        || p.base_url != API_BASE
        || p.protocol != "openai-compatible"
    {
        if p.revision > 0 {
            let cipher = providers::sealed_key(dir, &p.id, p.revision)
                .map_err(|_| "连接已变更，请刷新后重试".to_owned())?;
            let secret = cipher
                .map(|cipher| {
                    key.decrypt(provider_context(&p), cipher)
                        .filter(|bytes| !bytes.is_empty())
                        .ok_or_else(|| "旧版大肥鱼密钥无法解密，请重新同步账号".to_owned())
                })
                .transpose()?;
            p.enabled = p.enabled || activate;
            p.base_url = API_BASE.into();
            p.protocol = "openai-compatible".into();
            let change = secret
                .map(|secret| {
                    key.seal(provider_context(&p), secret)
                        .filter(|bytes| !bytes.is_empty())
                        .ok_or_else(|| "系统密钥不可用，无法迁移 API 密钥".to_owned())
                        .map(SecretUpdate::Replace)
                })
                .transpose()?
                .unwrap_or(SecretUpdate::Keep);
            providers::save(dir, &p, change)
                .map_err(|_| "无法更新大肥鱼连接，请重新填写密钥".to_owned())?;
        } else {
            providers::save(dir, &p, SecretUpdate::Keep)
                .map_err(|_| "无法创建大肥鱼连接".to_owned())?;
        }
        p = providers::list(dir)
            .map_err(|_| "读取连接失败".to_owned())?
            .into_iter()
            .find(|row| row.id == PROVIDER_ID)
            .ok_or("连接不存在")?;
    }
    Ok(p)
}

async fn remote_key(
    client: &Client,
    dir: &Path,
    key: &dyn Platform,
    force: bool,
) -> Result<String, String> {
    let mut token = access_token(client, dir, key).await?;
    let list = |token: Zeroizing<String>| {
        let client = client.clone();
        async move {
            let response = client
                .request(Method::GET, format!("{SERVER}/api/token/"))
                .bearer_auth(token.as_str())
                .query(&[("p", "1"), ("page_size", "100")])
                .send()
                .await
                .map_err(|_| "无法连接大肥鱼中转站".to_owned())?;
            let body = envelope(response).await?;
            Ok::<Vec<Value>, String>(
                body["data"]["items"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default(),
            )
        }
    };
    let mut items = list(token.clone()).await?;
    if items.is_empty() {
        token = do_refresh(client, dir, key).await.map(Zeroizing::new)?;
        items = list(token.clone()).await?;
    }
    let mut id = items
        .iter()
        .find(|t| t["name"].as_str() == Some(TOKEN_NAME) && t["status"].as_i64() == Some(1))
        .and_then(|t| t["id"].as_i64());
    if id.is_none() || force {
        let response = client
            .request(Method::POST, format!("{SERVER}/api/token/"))
            .bearer_auth(token.as_str())
            .json(&json!({"name": TOKEN_NAME, "unlimited_quota": true, "expired_time": -1}))
            .send()
            .await
            .map_err(|_| "无法创建 API 密钥".to_owned())?;
        envelope(response).await?;
        let search = client
            .request(Method::GET, format!("{SERVER}/api/token/search"))
            .bearer_auth(token.as_str())
            .query(&[("keyword", TOKEN_NAME)])
            .send()
            .await
            .map_err(|_| "无法读取新建密钥".to_owned())?;
        let body = envelope(search).await?;
        id = body["data"]["items"]
            .as_array()
            .and_then(|items| {
                items
                    .iter()
                    .find(|t| t["name"].as_str() == Some(TOKEN_NAME))
            })
            .and_then(|t| t["id"].as_i64())
            .or(id);
    }
    let id = id.ok_or("未能定位应用密钥，请稍后重试")?;
    let reveal = client
        .request(Method::POST, format!("{SERVER}/api/token/{id}/key"))
        .bearer_auth(token.as_str())
        .send()
        .await
        .map_err(|_| "无法读取 API 密钥".to_owned())?;
    let body = envelope(reveal).await?;
    body["data"]["key"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "服务未返回完整密钥".into())
}

async fn provision(
    client: &Client,
    dir: &Path,
    key: &dyn Platform,
    force_key: bool,
    group: &str,
) -> Result<Value, String> {
    let group = group.trim();
    if group.is_empty() || group.len() > 128 || group.chars().any(char::is_control) {
        return Err("请选择有效的中转站分组".into());
    }
    let models = user_models(client, dir, key, group).await?;
    let p = managed_provider(dir, key, true)?;
    let cipher = providers::sealed_key(dir, &p.id, p.revision)
        .map_err(|_| "连接已变更，请刷新后重试".to_owned())?;
    let key_created = force_key || cipher.is_none();
    {
        let secret = remote_key(client, dir, key, force_key).await?;
        if key_created || force_key {
            let sealed = key
                .seal(provider_context(&p), secret.into_bytes())
                .ok_or("系统密钥不可用，未能保存 API 密钥")?;
            let updated = providers::list(dir)
                .map_err(|_| "读取连接失败".to_owned())?
                .into_iter()
                .find(|row| row.id == p.id)
                .ok_or("连接不存在")?;
            providers::save(dir, &updated, SecretUpdate::Replace(sealed))
                .map_err(|_| "无法保存自动创建的密钥".to_owned())?;
        }
    }
    account::set_selected_group(dir, group).map_err(|_| "无法保存中转站分组".to_owned())?;
    let mut imported = 0usize;
    let mut names = Vec::new();
    for model in models.iter().take(MAX_MODELS) {
        if let Some(name) = model.as_str().filter(|s| !s.trim().is_empty())
            && chat::command(
                dir,
                &json!({"op":"put_model", "provider_id": PROVIDER_ID, "name": name}),
            )
            .is_ok()
        {
            imported += 1;
            names.push(name.to_owned());
        }
    }
    let snapshot = archive::settings(dir, &json!({"op":"get_settings"})).unwrap_or(json!({}));
    if snapshot["routes"]["chat"]
        .as_array()
        .is_none_or(|a| a.is_empty())
        && let Some(first) = snapshot["models"]
            .as_array()
            .and_then(|m| m.first())
            .and_then(|m| m["id"].as_str())
    {
        let _ = chat::command(
            dir,
            &json!({"op":"bind", "purpose": "chat", "model_id": first}),
        );
    }
    let mut result = status(dir)?;
    result["key_created"] = json!(key_created);
    result["models_imported"] = json!(imported);
    result["models"] = json!(names);
    Ok(result)
}

fn run<T>(future: impl std::future::Future<Output = Result<T, String>>) -> Result<T, String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(2)
        .build()
        .map_err(|_| "无法启动运行时")?;
    rt.block_on(future)
}

pub fn command(dir: &Path, req: &Value, key: &dyn Platform) -> Result<Value, String> {
    let op = req["op"].as_str().unwrap_or_default();
    match op {
        "account_status" => status(dir),
        "account_groups" => run(async {
            let client = client()?;
            let data = authed_get(&client, dir, key, "/api/user/self/groups").await?;
            let groups = data["data"]
                .as_object()
                .ok_or("中转站未返回可用分组")?
                .keys()
                .cloned()
                .collect::<Vec<_>>();
            Ok(json!(groups))
        }),
        "account_select_group" => {
            let group = req["group"].as_str().unwrap_or("").trim().to_owned();
            if group.is_empty() || group.len() > 128 || group.chars().any(char::is_control) {
                return Err("请选择有效的中转站分组".into());
            }
            run(async {
                let client = client()?;
                let data = authed_get(&client, dir, key, "/api/user/self/groups").await?;
                if !data["data"]
                    .as_object()
                    .is_some_and(|groups| groups.contains_key(&group))
                {
                    return Err("该分组不可用或无权访问".into());
                }
                provision(&client, dir, key, false, &group).await
            })
        }
        "account_login" | "account_register" => {
            let username = req["username"].as_str().unwrap_or("").trim().to_owned();
            let password = req["password"].as_str().unwrap_or("").to_owned();
            if username.is_empty()
                || username.len() > 80
                || password.is_empty()
                || password.len() > 256
            {
                return Err("请输入正确的账号和密码".into());
            }
            let client = client()?;
            let path = if op == "account_login" {
                "/api/user/login"
            } else {
                "/api/user/register"
            };
            let mut body = json!({"username": username, "password": password});
            if op == "account_register"
                && let Some(email) = req["email"].as_str().filter(|s| !s.trim().is_empty())
            {
                body["email"] = json!(email.trim());
            }
            let (cookie, data) = run(async {
                let response = client
                    .request(Method::POST, format!("{SERVER}{path}"))
                    .json(&body)
                    .send()
                    .await
                    .map_err(|_| "无法连接大肥鱼中转站，请检查网络".to_owned())?;
                let cookie = cookie_from(&response);
                let data = envelope(response).await?["data"].clone();
                Ok::<(Option<String>, Value), String>((cookie, data))
            })?;
            if op == "account_register" {
                return command(
                    dir,
                    &json!({"op":"account_login", "username": username, "password": password}),
                    key,
                );
            }
            run(async {
                let access = data["access_token"].as_str().ok_or("服务未返回登录令牌")?;
                save_session(
                    dir,
                    key,
                    access,
                    cookie.as_deref(),
                    &data["user"],
                    data["access_expires_at"].clone(),
                )?;
                let group_data = authed_get(&client, dir, key, "/api/user/self/groups").await?;
                let groups = group_data["data"]
                    .as_object()
                    .ok_or("中转站未返回可用分组")?;
                let group = account::selected_group(dir)
                    .ok()
                    .flatten()
                    .filter(|selected| groups.contains_key(selected))
                    .or_else(|| {
                        data["user"]["group"]
                            .as_str()
                            .filter(|candidate| groups.contains_key(*candidate))
                            .map(str::to_owned)
                    })
                    .or_else(|| groups.keys().next().cloned())
                    .ok_or("账号没有可用的中转站分组")?;
                provision(&client, dir, key, false, &group).await
            })
        }
        "account_sync" | "account_ensure_key" => {
            let force = op == "account_ensure_key" && req["force"] == true;
            run(async {
                let client = client()?;
                let data = authed_get(&client, dir, key, "/api/user/self").await?["data"].clone();
                let profile = account::profile(dir).map_err(|_| "读取账号信息失败".to_owned())?;
                let expires = profile.unwrap_or(Value::Null)["access_expires_at"].clone();
                account::set_profile(
                    dir,
                    &json!({"server": SERVER, "user": data, "access_expires_at": expires}),
                )
                .map_err(|_| "保存账号信息失败".to_owned())?;
                let group_data = authed_get(&client, dir, key, "/api/user/self/groups").await?;
                let groups = group_data["data"]
                    .as_object()
                    .ok_or("中转站未返回可用分组")?;
                let group = account::selected_group(dir)
                    .ok()
                    .flatten()
                    .filter(|selected| groups.contains_key(selected))
                    .or_else(|| {
                        data["group"]
                            .as_str()
                            .filter(|candidate| groups.contains_key(*candidate))
                            .map(str::to_owned)
                    })
                    .or_else(|| groups.keys().next().cloned())
                    .ok_or("账号没有可用的中转站分组")?;
                provision(&client, dir, key, force, &group).await
            })
        }
        "account_api" => {
            let path = req["path"].as_str().unwrap_or("");
            const ALLOWED: &[&str] = &[
                "/api/user/self",
                "/api/user/models",
                "/api/user/self/groups",
                "/api/token/",
                "/api/status",
                "/v1/models",
            ];
            if !ALLOWED.contains(&path) {
                return Err("仅支持读取已开放的接口".into());
            }
            run(async {
                let client = client()?;
                if path.starts_with("/v1/") {
                    let p = managed_provider(dir, key, false)?;
                    if !p.enabled {
                        return Err("连接已停用，请先同步账号".into());
                    }
                    let cipher = providers::sealed_key(dir, &p.id, p.revision)
                        .map_err(|_| "连接已变更".to_owned())?
                        .ok_or("尚未创建密钥")?;
                    let secret = key
                        .decrypt(provider_context(&p), cipher)
                        .filter(|b| !b.is_empty())
                        .ok_or("密钥无法解密，请重新同步账号")?;
                    let text = String::from_utf8(secret).map_err(|_| "密钥无效".to_owned())?;
                    let response = client
                        .request(Method::GET, format!("{SERVER}{path}"))
                        .bearer_auth(text)
                        .send()
                        .await
                        .map_err(|_| "无法连接大肥鱼中转站".to_owned())?;
                    return envelope(response).await;
                }
                if path == "/api/user/models" {
                    let group = account::selected_group(dir)
                        .map_err(|_| "读取账号分组失败".to_owned())?
                        .ok_or("请先选择中转站分组")?;
                    return Ok(json!({"data": user_models(&client, dir, key, &group).await?}));
                }
                authed_get(&client, dir, key, path).await
            })
        }
        "account_logout" => {
            let refresh = stored_token(dir, key, account::REFRESH_TOKEN)
                .ok()
                .flatten();
            let access = stored_token(dir, key, account::ACCESS_TOKEN).ok().flatten();
            if let (Ok(client), Some(access)) = (client(), access) {
                let cookie = refresh.map(|r| format!("{REFRESH_COOKIE}={}", r.as_str()));
                let _ = run(async move {
                    let mut request = client
                        .request(Method::POST, format!("{SERVER}/api/user/auth/logout"))
                        .bearer_auth(access.as_str())
                        .header(header::ORIGIN, SERVER);
                    if let Some(cookie) = cookie {
                        request = request.header(header::COOKIE, cookie);
                    }
                    let _ = request.send().await;
                    Ok::<Value, String>(Value::Null)
                });
            }
            account::clear_secrets(dir).map_err(|_| "清除登录状态失败".to_owned())?;
            account::clear_profile(dir).map_err(|_| "清除账号信息失败".to_owned())?;
            status(dir)
        }
        _ => Err("未知账号操作".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct TestPlatform {
        sealed_contexts: Mutex<Vec<Vec<u8>>>,
        decrypted_contexts: Mutex<Vec<Vec<u8>>>,
        accepted_contexts: Mutex<Vec<Vec<u8>>>,
    }

    impl TestPlatform {
        fn accepting(context: Vec<u8>) -> Self {
            Self {
                sealed_contexts: Mutex::new(Vec::new()),
                decrypted_contexts: Mutex::new(Vec::new()),
                accepted_contexts: Mutex::new(vec![context]),
            }
        }
    }

    impl Platform for TestPlatform {
        fn decrypt(&self, context: Vec<u8>, envelope: Vec<u8>) -> Option<Vec<u8>> {
            if envelope != vec![1; 45] || !self.accepted_contexts.lock().unwrap().contains(&context)
            {
                return None;
            }
            self.decrypted_contexts.lock().unwrap().push(context);
            Some(b"synthetic-key".to_vec())
        }

        fn seal(&self, context: Vec<u8>, plaintext: Vec<u8>) -> Option<Vec<u8>> {
            if plaintext != b"synthetic-key" {
                return None;
            }
            self.sealed_contexts.lock().unwrap().push(context);
            self.accepted_contexts
                .lock()
                .unwrap()
                .push(self.sealed_contexts.lock().unwrap().last()?.clone());
            Some(vec![1; 45])
        }
    }

    #[test]
    fn managed_provider_migrates_legacy_url_and_preserves_disabled_state() {
        let dir = tempfile::tempdir().unwrap();
        bo_storage::initialize(dir.path()).unwrap();
        let old = Provider {
            id: PROVIDER_ID.into(),
            name: "大肥鱼中转站".into(),
            protocol: "openai-compatible".into(),
            base_url: "https://api.dafeiyu.bond/v1".into(),
            enabled: false,
            timeout_seconds: 120,
            revision: 0,
            has_key: false,
        };
        providers::save(dir.path(), &old, SecretUpdate::Replace(vec![1; 45])).unwrap();

        let platform = TestPlatform::accepting(provider_context(&old));
        let migrated = managed_provider(dir.path(), &platform, false).unwrap();

        assert_eq!(migrated.base_url, API_BASE);
        assert!(!migrated.enabled);
        assert!(migrated.has_key);
        assert_eq!(
            platform.decrypted_contexts.lock().unwrap().as_slice(),
            &[provider_context(&old)]
        );
        assert_eq!(
            platform.sealed_contexts.lock().unwrap().as_slice(),
            &[provider_context(&migrated)]
        );
    }

    #[test]
    fn stored_account_token_is_resealed_under_the_new_server_namespace() {
        let dir = tempfile::tempdir().unwrap();
        bo_storage::initialize(dir.path()).unwrap();
        account::put_secret(dir.path(), account::ACCESS_TOKEN, &[1; 45]).unwrap();
        let platform = TestPlatform::accepting(aad(LEGACY_SERVER, account::ACCESS_TOKEN));

        let token = stored_token(dir.path(), &platform, account::ACCESS_TOKEN)
            .unwrap()
            .unwrap();

        assert_eq!(token.as_str(), "synthetic-key");
        assert_eq!(
            platform.sealed_contexts.lock().unwrap().as_slice(),
            &[aad(SERVER, account::ACCESS_TOKEN)]
        );
        assert_eq!(
            stored_token(dir.path(), &platform, account::ACCESS_TOKEN)
                .unwrap()
                .unwrap()
                .as_str(),
            "synthetic-key"
        );
    }
}
