use crate::Error;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

const MAX_CALLS: usize = 128;
const MAX_TEXT: usize = 2 * 1024 * 1024;
const MAX_ARGS: usize = 512 * 1024;

#[derive(Default)]
pub(super) struct Options {
    thinking: bool,
    fill_missing: bool,
    response_field: Option<String>,
}

fn field(config: &Value, key: &str) -> Result<Option<String>, Error> {
    if config[key].is_null() {
        return Ok(None);
    }
    let path = config[key].as_str().ok_or(Error::Request)?;
    if path.is_empty() {
        return Ok(None);
    }
    let valid = |part: &str| {
        !part.is_empty()
            && !matches!(part, "__proto__" | "constructor" | "prototype")
            && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    };
    if path.len() > 128
        || path.split('.').count() > 8
        || !path.split('.').all(valid)
        || matches!(
            path.split('.').next(),
            Some(
                "role"
                    | "content"
                    | "tool_calls"
                    | "tool_call_id"
                    | "name"
                    | "function_call"
                    | "reasoning_tokens"
            )
        )
        || (key == "request_field" && path.contains('.'))
    {
        return Err(Error::Request);
    }
    Ok(Some(path.to_owned()))
}

impl Options {
    pub(super) fn prepare(body: &mut Value) -> Result<Self, Error> {
        let thinking = body["thinking"]["type"] == "enabled";
        let request = body.as_object_mut().ok_or(Error::Request)?;
        let config = request
            .remove("reasoning_compatibility")
            .unwrap_or_default();
        if !(config.is_object() || config.is_null()) {
            return Err(Error::Request);
        }
        let response_field = field(&config, "response_field")?;
        let request_field = field(&config, "request_field")?;
        let fill_missing = config["fill_missing"] == true;
        request.insert("stream".into(), Value::Bool(true));
        request
            .entry("stream_options")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .ok_or(Error::Request)?
            .insert("include_usage".into(), Value::Bool(true));
        // reasoning_tokens 是本地附加的用量，不属于续轮协议消息。
        if let Some(messages) = request.get_mut("messages").and_then(Value::as_array_mut) {
            for message in messages.iter_mut().filter(|m| m["role"] == "assistant") {
                let fields = message.as_object_mut().ok_or(Error::Request)?;
                fields.remove("reasoning_tokens");
                if let Some(key) = &request_field
                    && let Some(text) = fields.remove("reasoning_content")
                {
                    fields.insert(key.clone(), text);
                }
            }
        }
        Ok(Self {
            thinking,
            fill_missing,
            response_field,
        })
    }

    fn reasoning<'a>(&self, delta: &'a Value) -> &'a str {
        let custom = self
            .response_field
            .as_ref()
            .and_then(|path| path.split('.').try_fold(delta, |value, key| value.get(key)));
        [
            custom,
            delta.get("reasoning_content"),
            delta.get("reasoning"),
        ]
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .find(|s| !s.is_empty())
        .unwrap_or("")
    }
}

#[derive(Default)]
struct Call {
    id: String,
    name: String,
    arguments: String,
    signature: Option<String>,
}

fn append(target: &mut String, piece: &str, limit: usize) -> Result<(), Error> {
    if piece.len() > limit - target.len() {
        return Err(Error::TooLarge);
    }
    target.push_str(piece);
    Ok(())
}

impl Call {
    fn update(&mut self, part: &Value) -> Result<(), Error> {
        if !part.is_object() || (!part["type"].is_null() && part["type"] != "function") {
            return Err(Error::Format);
        }
        let function = &part["function"];
        for (target, value) in [
            (&mut self.id, &part["id"]),
            (&mut self.name, &function["name"]),
        ] {
            if !value.is_null() {
                let text = value.as_str().ok_or(Error::Format)?;
                if text != target.as_str() {
                    append(target, text, 1024)?;
                }
            }
        }
        if !function["arguments"].is_null() {
            let text = function["arguments"].as_str().ok_or(Error::Format)?;
            append(&mut self.arguments, text, MAX_ARGS)?;
        }
        if let Some(signature) = part["extra_content"]["google"]["thought_signature"].as_str() {
            self.signature = Some(signature.to_owned());
        }
        Ok(())
    }

    fn finish(self) -> Result<Value, Error> {
        if self.id.trim().is_empty() || self.name.trim().is_empty() {
            return Err(Error::Format);
        }
        let arguments = if self.arguments.trim().is_empty() {
            "{}".to_owned()
        } else {
            self.arguments
        };
        if !serde_json::from_str::<Value>(&arguments).is_ok_and(|value| value.is_object()) {
            return Err(Error::Format);
        }
        let mut result = json!({"id": self.id, "type": "function", "function": {"name": self.name, "arguments": arguments}});
        if let Some(signature) = self.signature {
            result["extra_content"] = json!({"google": {"thought_signature": signature}});
        }
        Ok(result)
    }
}

#[derive(Default)]
pub(super) struct Message {
    text: String,
    reasoning: String,
    tokens: Option<u64>,
    usage: Value,
    calls: BTreeMap<u64, Call>,
    last_call: Option<u64>,
    finish_reason: Option<String>,
}

impl Message {
    fn update_calls(&mut self, parts: &[Value]) -> Result<(), Error> {
        for (position, part) in parts.iter().enumerate() {
            let id = part["id"].as_str().unwrap_or("");
            let index = if !part["index"].is_null() {
                part["index"].as_u64().ok_or(Error::Format)?
            } else if !id.is_empty() {
                // 无 index 的兼容服务根据 id 归并。单个无 id 的后续分片附到最近调用。
                self.calls
                    .iter()
                    .find_map(|(&index, call)| (call.id == id).then_some(index))
                    .unwrap_or_else(|| self.calls.last_key_value().map_or(0, |(&key, _)| key + 1))
            } else if parts.len() == 1 {
                self.last_call.unwrap_or(0)
            } else {
                position as u64
            };
            if index >= MAX_CALLS as u64 {
                return Err(Error::TooLarge);
            }
            self.calls.entry(index).or_default().update(part)?;
            self.last_call = Some(index);
        }
        Ok(())
    }

    pub(super) fn update(
        &mut self,
        event: Value,
        options: &Options,
        emit: &mut impl FnMut(&str, &str),
    ) -> Result<(), Error> {
        let usage = &event["usage"];
        if usage.is_object() {
            let input = usage["prompt_tokens"].as_u64();
            let output = usage["completion_tokens"].as_u64();
            let cached = usage["prompt_tokens_details"]["cached_tokens"].as_u64();
            let mut actual = serde_json::Map::new();
            if let Some(value) = input {
                actual.insert("input_tokens".into(), value.into());
            }
            if let Some(value) = output {
                actual.insert("output_tokens".into(), value.into());
            }
            if let Some(value) = cached {
                actual.insert("cached_input_tokens".into(), value.into());
            }
            if !actual.is_empty() {
                self.usage = Value::Object(actual);
            }
        }
        let tokens = &usage["completion_tokens_details"]["reasoning_tokens"];
        if !tokens.is_null() {
            self.tokens = Some(tokens.as_u64().ok_or(Error::Format)?);
        }
        if event["choices"].is_null() && usage.is_object() {
            return Ok(());
        }
        let choices = event["choices"].as_array().ok_or(Error::Format)?;
        let Some(choice) = choices
            .iter()
            .find(|c| c["index"].is_null() || c["index"] == 0)
        else {
            return Ok(());
        };
        if let Some(reason) = choice["finish_reason"].as_str() {
            self.finish_reason = Some(reason.to_owned());
        }
        let delta = &choice["delta"];
        if delta.is_null() && !choice["finish_reason"].is_null() {
            return Ok(());
        }
        if !delta.is_object() {
            return Err(Error::Format);
        }
        let text = delta["content"].as_str().unwrap_or("");
        let reasoning = options.reasoning(delta);
        append(&mut self.text, text, MAX_TEXT)?;
        append(&mut self.reasoning, reasoning, MAX_TEXT)?;
        if !delta["tool_calls"].is_null() {
            self.update_calls(delta["tool_calls"].as_array().ok_or(Error::Format)?)?;
        }
        if !text.is_empty() || !reasoning.is_empty() {
            emit(text, reasoning);
        }
        Ok(())
    }

    pub(super) fn finish(self, options: &Options) -> Result<Value, Error> {
        let tools = !self.calls.is_empty();
        let no_text = self.text.trim().is_empty();
        match self.finish_reason.as_deref() {
            Some("length" | "max_tokens") if tools || no_text => return Err(Error::Length),
            Some("content_filter") => return Err(Error::Filtered),
            Some("error" | "abort" | "cancelled") => return Err(Error::Interrupted),
            Some("insufficient_system_resource") => return Err(Error::ModelBusy),
            Some("tool_calls") if !tools => return Err(Error::Format),
            _ => (),
        }
        let missing = self.reasoning.trim().is_empty();
        if !tools && no_text {
            return Err(if missing {
                Error::Empty
            } else {
                Error::ReasoningOnly
            });
        }
        // 等待 [DONE] 后再校验，因为 usage 常在工具分片之后独立返回。
        let required = tools && (options.thinking || self.tokens.unwrap_or(0) > 0);
        if required && missing && !options.fill_missing {
            return Err(Error::ReasoningProtocol);
        }
        let mut result = json!({"role": "assistant"});
        result["content"] = Value::String(self.text);
        if !missing || required {
            result["reasoning_content"] = Value::String(if missing {
                String::new()
            } else {
                self.reasoning
            });
        }
        if let Some(tokens) = self.tokens {
            result["reasoning_tokens"] = Value::from(tokens);
        }
        if !self.usage.is_null() {
            result["usage"] = self.usage;
        }
        if tools {
            let mut ids = HashSet::new();
            let mut calls = Vec::with_capacity(self.calls.len());
            for call in self.calls.into_values() {
                if !ids.insert(call.id.clone()) {
                    return Err(Error::Format);
                }
                calls.push(call.finish()?);
            }
            result["tool_calls"] = Value::Array(calls);
        }
        Ok(result)
    }
}
