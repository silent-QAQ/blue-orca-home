//! Public downloads have an independent client. Never forward model credentials to them.
use bo_llm::Endpoint;
use reqwest::{
    Client, Response, Url,
    dns::{Addrs, Name, Resolve, Resolving},
    header,
    redirect::Policy,
};
use serde_json::Value;
use std::{
    net::{IpAddr, SocketAddr},
    sync::Arc,
    time::Duration,
};
use tokio::{net::lookup_host, time::timeout};

pub(crate) struct Payload {
    pub bytes: Vec<u8>,
    pub mime: String,
    pub truncated: bool,
}

pub(crate) fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let [a, b, c, _] = v.octets();
            !matches!(
                (a, b, c),
                (0 | 10 | 127 | 224..=255, _, _)
                    | (100, 64..=127, _)
                    | (169, 254, _)
                    | (172, 16..=31, _)
                    | (192, 0, 0 | 2)
                    | (192, 88, 99)
                    | (192, 168, _)
                    | (198, 18..=19, _)
                    | (198, 51, 100)
                    | (203, 0, 113)
                    | (168, 63, 129)
            )
        }
        IpAddr::V6(v) => {
            let [a, b, ..] = v.segments();
            // Global unicast only. Exclude transition, special-use and documentation prefixes.
            (0x2000..=0x3fff).contains(&a)
                && !matches!(
                    (a, b),
                    (0x2001, 0..=0x1ff | 0xdb8) | (0x2002, _) | (0x3fff, 0..=0xfff)
                )
        }
    }
}

fn policy(url: &Url) -> Result<(&str, u16), String> {
    let host = url.host_str().ok_or("链接缺少主机")?;
    let port = url.port_or_known_default().ok_or("链接协议无效")?;
    if url.as_str().len() > 8192
        || !matches!(url.scheme(), "https" | "http")
        || !matches!(port, 80 | 443 | 8080 | 8443)
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("仅支持无凭据的公网 HTTP(S) 链接与常规端口".into());
    }
    let host = host.trim_matches(['[', ']']);
    let name = host.trim_end_matches('.');
    if name == "localhost"
        || name.ends_with(".localhost")
        || name.ends_with(".local")
        || name.ends_with(".internal")
        || host.parse::<IpAddr>().is_ok_and(|ip| !public(ip))
    {
        return Err("不允许访问内网或保留地址".into());
    }
    Ok((host, port))
}

pub fn public_url(input: &str) -> Result<Url, String> {
    if input.len() > 8192 || input.contains('\\') || input.chars().any(char::is_control) {
        return Err("链接无效".into());
    }
    let url = Url::parse(input).map_err(|_| "链接无效")?;
    policy(&url)?;
    Ok(url)
}

#[derive(Debug)]
struct Pinned(Vec<SocketAddr>);
impl Resolve for Pinned {
    fn resolve(&self, _: Name) -> Resolving {
        let addrs: Addrs = Box::new(self.0.clone().into_iter());
        Box::pin(async move { Ok(addrs) })
    }
}
fn pinned(addrs: Vec<SocketAddr>) -> Result<Pinned, String> {
    if addrs.is_empty() || addrs.iter().any(|a| !public(a.ip())) {
        return Err("域名解析为空或含非公网地址".into());
    }
    Ok(Pinned(addrs))
}
fn network(e: reqwest::Error) -> String {
    if e.is_timeout() {
        "请求超时，请检查网络或调整连接超时"
    } else if e.is_connect() {
        "连接失败，请检查网络、地址与证书"
    } else {
        "网络传输失败，请检查服务状态"
    }
    .into()
}
fn client(secs: u64) -> reqwest::ClientBuilder {
    Client::builder()
        .redirect(Policy::none())
        .no_proxy()
        .connect_timeout(Duration::from_secs(secs.min(12)))
        .timeout(Duration::from_secs(secs))
}
async fn read(mut response: Response, max: usize, truncate: bool) -> Result<Payload, String> {
    let code = response.status();
    if !code.is_success() {
        let reason = match code.as_u16() {
            401 | 403 => "未获授权，请检查访问权限或密钥",
            404 => "地址或模型不存在",
            400 | 422 => "服务不支持请求参数，请检查模型、音色或格式",
            429 => "服务限流或额度不足",
            500..=599 => "远端服务暂不可用",
            300..=399 => "不允许模型接口重定向",
            _ => "服务拒绝请求",
        };
        return Err(format!("{reason}（HTTP {}）", code.as_u16()));
    }
    if !truncate && response.content_length().is_some_and(|n| n > max as u64) {
        return Err(TOO_LARGE.into());
    }
    let mime = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|h| h.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(network)? {
        let room = max - bytes.len();
        if chunk.len() > room {
            if !truncate {
                return Err(TOO_LARGE.into());
            }
            bytes.extend_from_slice(&chunk[..room]);
            return Ok(Payload {
                bytes,
                mime,
                truncated: true,
            });
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(Payload {
        bytes,
        mime,
        truncated: false,
    })
}

/// Only canonical DNS names are usable as plugin grants. No wildcard, IP,
/// port, path, trailing dot or implicit subdomain matching.
pub fn plugin_domain(host: &str) -> bool {
    host.len() <= 253
        && host.contains('.')
        && host.parse::<IpAddr>().is_err()
        && host.split('.').all(|s| {
            (1..=63).contains(&s.len())
                && !s.starts_with('-')
                && !s.ends_with('-')
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
        && public_url(&format!("https://{host}/")).is_ok_and(|url| url.host_str() == Some(host))
}

const DENIED: &str = "插件未获目标域名访问权限";
const TOO_LARGE: &str = "响应超过大小限制";

#[derive(Clone, Copy, Debug)]
pub enum PluginHttpError {
    Denied,
    TooLarge,
    Timeout,
    Failed,
}

/// Anonymous HTTPS GET only. Check the live policy before resolution and
/// again before sending each hop. The caller may impose a shorter deadline.
pub async fn plugin_https_get(
    input: &str,
    max: usize,
    mut allowed: impl FnMut(&str) -> bool,
) -> Result<Vec<u8>, PluginHttpError> {
    let url = public_url(input).map_err(|_| PluginHttpError::Denied)?;
    let get = download_checked(url, max.min(16 * 1024), false, 4, |url, host| {
        if url.scheme() != "https"
            || url.port_or_known_default() != Some(443)
            || url.fragment().is_some()
            || !plugin_domain(host)
            || !allowed(host)
        {
            return Err(DENIED.into());
        }
        Ok(())
    });
    match timeout(Duration::from_secs(2), get).await {
        Err(_) => Err(PluginHttpError::Timeout),
        Ok(Err(e)) if e == DENIED => Err(PluginHttpError::Denied),
        Ok(Err(e)) if e == TOO_LARGE => Err(PluginHttpError::TooLarge),
        Ok(Err(_)) => Err(PluginHttpError::Failed),
        Ok(Ok(payload)) => Ok(payload.bytes),
    }
}

/// Download a OneBot attachment without following redirects or using a proxy.
pub async fn public_media(input: &str, max: usize) -> Result<Vec<u8>, String> {
    let url = public_url(input)?;
    if url.scheme() != "https" || url.fragment().is_some() {
        return Err("媒体地址无效".into());
    }
    let payload = download_checked(url, max, false, 0, |_, _| Ok(())).await?;
    Ok(payload.bytes)
}

pub(crate) async fn download(input: &str, max: usize, truncate: bool) -> Result<Payload, String> {
    let url = public_url(input)?;
    timeout(
        Duration::from_secs(20),
        download_checked(url, max, truncate, 4, |_, _| Ok(())),
    )
    .await
    .map_err(|_| "公网读取超时")?
}

pub(crate) async fn static_page(input: &str) -> Result<(Payload, bool), String> {
    let url = public_url(input)?;
    let mut community = false;
    let request = download_checked(url, 3 * 1024 * 1024, true, 4, |_, host| {
        let name = host.trim_end_matches('.');
        community |= ["bilibili.com", "qzone.qq.com", "xiaoheihe.cn"]
            .iter()
            .any(|domain| {
                name == *domain
                    || name
                        .strip_suffix(domain)
                        .is_some_and(|prefix| prefix.ends_with('.'))
            });
        Ok(())
    });
    let body = timeout(Duration::from_secs(20), request)
        .await
        .map_err(|_| "公网读取超时")??;
    Ok((body, community))
}

pub(crate) async fn static_forum_page(url: Url) -> Result<Payload, String> {
    timeout(
        Duration::from_secs(8),
        download_checked(url, 2 * 1024 * 1024, false, 0, |_, _| Ok(())),
    )
    .await
    .map_err(|_| "论坛静态页面读取超时")?
}

async fn download_checked(
    mut url: Url,
    max: usize,
    truncate: bool,
    redirects: usize,
    mut authorize: impl FnMut(&Url, &str) -> Result<(), String>,
) -> Result<Payload, String> {
    for _ in 0..=redirects {
        let (host, port) = policy(&url)?;
        authorize(&url, host)?;
        let answers = lookup_host((host, port))
            .await
            .map_err(|_| "域名解析失败")?
            .collect();
        // Fresh client per hop, with no system resolver fallback. Keep URL host for SNI.
        let http = client(15)
            .dns_resolver(Arc::new(pinned(answers)?))
            .build()
            .map_err(network)?;
        authorize(&url, host)?;
        let response = http
            .get(url.clone())
            .header(header::USER_AGENT, "BlueOrcaHome/0.1")
            .send()
            .await
            .map_err(network)?;
        if !response.status().is_redirection() {
            return read(response, max, truncate).await;
        }
        let next = response
            .headers()
            .get(header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .filter(|s| s.len() <= 8192 && !s.contains('\\') && !s.chars().any(char::is_control))
            .and_then(|s| url.join(s).ok())
            .ok_or("重定向地址无效")?;
        if url.scheme() == "https" && next.scheme() != "https" {
            return Err("拒绝不安全的重定向".into());
        }
        url = next;
    }
    Err("重定向次数过多".into())
}

fn route(base: &str, action: &str) -> Result<Url, String> {
    let mut url = Url::parse(base).map_err(|_| "模型地址无效")?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("模型地址无效".into());
    }
    let path = url.path().trim_end_matches('/');
    let prefix = [
        "/chat/completions",
        "/images/generations",
        "/audio/speech",
        "/audio/transcriptions",
    ]
    .into_iter()
    .find_map(|suffix| path.strip_suffix(suffix))
    .unwrap_or(path);
    let target = if path.is_empty() {
        format!("/v1/{action}")
    } else {
        format!("{prefix}/{action}")
    };
    url.set_path(&target);
    Ok(url)
}
pub(crate) async fn post(
    ep: &Endpoint,
    action: &str,
    body: Value,
    max: usize,
) -> Result<Payload, String> {
    let request = model_request(ep, action)?.json(&body);
    drop(body);
    read(request.send().await.map_err(network)?, max, false).await
}

fn model_request(ep: &Endpoint, action: &str) -> Result<reqwest::RequestBuilder, String> {
    let url = route(&ep.base_url, action)?;
    let http = client(u64::from(ep.timeout_seconds.clamp(1, 600)))
        .build()
        .map_err(network)?;
    let mut request = http.post(url);
    if !ep.key.is_empty() {
        let key = std::str::from_utf8(&ep.key).map_err(|_| "密钥格式无效")?;
        request = request.bearer_auth(key);
    }
    Ok(request)
}

// NanoWhisper's OpenAI-compatible transport, using the host's authenticated client.
pub(crate) async fn transcribe(
    ep: &Endpoint,
    model: &str,
    audio: Vec<u8>,
    language: &str,
) -> Result<Payload, String> {
    use reqwest::multipart::{Form, Part};
    let (ext, mime) = crate::store::audio_type(&audio)?;
    let file = Part::bytes(audio)
        .file_name(format!("audio.{ext}"))
        .mime_str(mime)
        .map_err(network)?;
    let mut form = Form::new()
        .part("file", file)
        .text("model", model.to_owned());
    match language {
        "auto" => (),
        "zh-Hans" | "zh-Hant" => form = form.text("language", "zh"),
        code if code.len() == 2 && code.bytes().all(|b| b.is_ascii_lowercase()) => {
            form = form.text("language", code.to_owned())
        }
        _ => return Err("转写语言无效".into()),
    }
    let request = model_request(ep, "audio/transcriptions")?.multipart(form);
    read(request.send().await.map_err(network)?, 128 * 1024, false).await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_special_addresses_and_mixed_dns() {
        for s in [
            "file:///a.png",
            "http://127.1",
            "http://[::1]",
            "http://[::ffff:10.1.2.3]",
            "https://[fc00::1]",
            "http://169.254.169.254",
            "http://100.64.0.1",
            "https://user@example.org",
            "http://a.test:2222",
            "http://192.168.1.1",
            "http://0x7f000001",
        ] {
            assert!(public_url(s).is_err(), "{s}");
        }
        let external = "8.8.8.8:443".parse().unwrap();
        assert!(pinned(vec![external]).is_ok());
        assert!(pinned(vec![external, "127.0.0.1:443".parse().unwrap()]).is_err());
        let redirect = public_url("https://site.test/")
            .unwrap()
            .join("//10.0.0.1/x")
            .unwrap();
        assert!(policy(&redirect).is_err());
        assert_eq!(
            route("http://127.0.0.1:9234/v1/chat/completions", "audio/speech")
                .unwrap()
                .path(),
            "/v1/audio/speech"
        );
    }
}
