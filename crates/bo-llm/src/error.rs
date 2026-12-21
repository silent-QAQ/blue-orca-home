use std::fmt;

/// 不持有请求地址、请求头、服务端原文或底层错误，避免跨 FFI 泄露凭据。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Endpoint,
    InvalidKey,
    Request,
    Redirect,
    Auth,
    Forbidden,
    Quota,
    RateLimit,
    ContextOverflow,
    ModelBusy,
    ImageUnsupported,
    ReasoningProtocol,
    Timeout,
    Network,
    Format,
    Interrupted,
    TooLarge,
    Length,
    Filtered,
    ReasoningOnly,
    Empty,
    Http(u16),
    Provider,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Endpoint => "模型连接配置无效，请使用 HTTPS 或回环地址的 HTTP 并检查超时设置",
            Self::InvalidKey => "模型密钥格式无效，请检查密钥",
            Self::Request => "模型请求参数或思考字段配置无效",
            Self::Redirect => "已拒绝模型服务重定向，请填写最终服务地址",
            Self::Auth => "模型认证失败（401），请检查 API 密钥",
            Self::Forbidden => "模型服务拒绝访问（403），请检查模型权限",
            Self::Quota => "模型账户额度不足，请检查余额或配额",
            Self::RateLimit => "模型请求触发限流（429），请稍后再试",
            Self::ContextOverflow => "输入超出上下文容量，请减少输入或新建会话",
            Self::ModelBusy => "模型服务繁忙，请稍后再试",
            Self::ImageUnsupported => "当前模型不支持图片输入",
            Self::ReasoningProtocol => "思考模式工具响应缺少 reasoning_content，未执行本次工具调用",
            Self::Timeout => "模型请求超时，请检查网络或调整超时时间",
            Self::Network => "无法连接模型服务，请检查网络、服务地址和证书",
            Self::Format => "模型响应格式不符合 OpenAI 兼容协议",
            Self::Interrupted => "模型响应流意外中断，未收到完整结束标记",
            Self::TooLarge => "模型请求或响应超出大小限制",
            Self::Length => "模型达到输出上限，请调整输出预算",
            Self::Filtered => "模型回复被内容过滤器拦截",
            Self::ReasoningOnly => "模型仅返回思考内容，未生成正文",
            Self::Empty => "模型未返回有效正文或工具调用",
            Self::Http(code) => {
                return write!(f, "模型请求失败（HTTP {code}），请检查服务地址和模型参数");
            }
            Self::Provider => "模型服务返回错误，请检查模型配置或稍后再试",
        })
    }
}

impl std::error::Error for Error {}

impl From<reqwest::Error> for Error {
    fn from(e: reqwest::Error) -> Self {
        if e.is_timeout() {
            Self::Timeout
        } else if e.is_builder() {
            Self::Request
        } else {
            Self::Network
        }
    }
}

impl Error {
    pub(crate) fn classify(status: u16, payload: &[u8]) -> Self {
        match status {
            300..=399 => return Self::Redirect,
            401 => return Self::Auth,
            403 => return Self::Forbidden,
            408 | 504 => return Self::Timeout,
            _ => {}
        }
        let message = String::from_utf8_lossy(payload).to_ascii_lowercase();
        let has = |keys: &[&str]| keys.iter().any(|key| message.contains(key));
        if status == 402
            || has(&[
                "insufficient_quota",
                "insufficient balance",
                "quota exceeded",
                "余额不足",
                "额度不足",
            ])
        {
            Self::Quota
        } else if status == 429 || has(&["rate_limit", "rate limit", "too many requests"]) {
            Self::RateLimit
        } else if has(&[
            "context_length_exceeded",
            "context length",
            "context window",
            "上下文超限",
        ]) {
            Self::ContextOverflow
        } else if has(&["image", "vision"])
            && has(&["not support", "unsupported", "only supported"])
        {
            Self::ImageUnsupported
        } else if has(&["reasoning_content"]) && has(&["required", "missing", "must"]) {
            Self::ReasoningProtocol
        } else if matches!(status, 502 | 503 | 529) || has(&["overloaded", "model busy"]) {
            Self::ModelBusy
        } else if status == 200 {
            Self::Provider
        } else {
            Self::Http(status)
        }
    }
}
