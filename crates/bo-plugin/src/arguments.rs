//! Shared contract for the catalog, Agent approval and direct Wasm invocation.
use serde_json::{Value, json};
use std::collections::BTreeSet;

const BAD: &str = "插件工具参数声明无效，请检查字段类型、范围和必填项";
const INVALID: &str = "插件参数不符合声明，请检查必填项、类型、选项和取值范围";
const SAFE_INT: i64 = 9_007_199_254_740_991;
pub(crate) const MAX_FIELDS: usize = 16;
pub(crate) const MAX_INPUT: usize = 16 * 1024;
type Checked<T> = Result<T, &'static str>;

fn keys(value: &Value, allowed: &[&str]) -> Checked<()> {
    for (key, item) in value.as_object().ok_or(BAD)? {
        match key.as_str() {
            "title" | "description" => {
                if !item
                    .as_str()
                    .is_some_and(|s| s.len() <= 256 && !s.chars().any(char::is_control))
                {
                    return Err(BAD);
                }
            }
            k if allowed.contains(&k) => (),
            _ => return Err(BAD),
        }
    }
    Ok(())
}

fn bound(field: &Value, key: &str, fallback: i64) -> Checked<i64> {
    match field.get(key) {
        Some(v) => v
            .as_i64()
            .filter(|n| (-SAFE_INT..=SAFE_INT).contains(n))
            .ok_or(BAD),
        None => Ok(fallback),
    }
}

fn numeric_bound(field: &Value, key: &str, fallback: i64) -> Checked<f64> {
    if field["type"] == "integer" {
        return bound(field, key, fallback).map(|n| n as f64);
    }
    match field.get(key) {
        Some(v) => v.as_f64().filter(|n| n.abs() <= SAFE_INT as f64).ok_or(BAD),
        None => Ok(fallback as f64),
    }
}

fn check_field(field: &Value) -> Checked<()> {
    match field["type"].as_str() {
        Some("string") => {
            keys(field, &["type", "minLength", "maxLength", "enum"])?;
            let min = bound(field, "minLength", 0)?;
            let max = bound(field, "maxLength", 4096)?;
            if min < 0 || min > max || max > 4096 {
                return Err(BAD);
            }
            if let Some(options) = field.get("enum") {
                let options = options.as_array().ok_or(BAD)?;
                let mut seen = BTreeSet::new();
                if !(1..=32).contains(&options.len()) {
                    return Err(BAD);
                }
                for option in options {
                    let s = option.as_str().ok_or(BAD)?;
                    if s.trim().is_empty()
                        || s.len() > 128
                        || s.chars().any(char::is_control)
                        || !(min..=max).contains(&(s.chars().count() as i64))
                        || !seen.insert(s)
                    {
                        return Err(BAD);
                    }
                }
            }
        }
        Some("integer" | "number") => {
            keys(field, &["type", "minimum", "maximum"])?;
            if numeric_bound(field, "minimum", -SAFE_INT)?
                > numeric_bound(field, "maximum", SAFE_INT)?
            {
                return Err(BAD);
            }
        }
        Some("boolean") => keys(field, &["type"])?,
        _ => return Err(BAD),
    }
    Ok(())
}

pub(crate) fn check_schema(schema: &Value) -> Checked<()> {
    keys(
        schema,
        &["type", "properties", "required", "additionalProperties"],
    )?;
    if schema["type"] != "object"
        || schema
            .get("additionalProperties")
            .is_some_and(|x| x != false)
    {
        return Err(BAD);
    }
    let props = schema["properties"].as_object().ok_or(BAD)?;
    if props.len() > MAX_FIELDS {
        return Err(BAD);
    }
    for (name, field) in props {
        if name.len() > 48
            || !name.starts_with(|c: char| c.is_ascii_alphabetic())
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return Err(BAD);
        }
        check_field(field)?;
    }
    if let Some(required) = schema.get("required") {
        let mut seen = BTreeSet::new();
        for name in required.as_array().ok_or(BAD)? {
            let name = name.as_str().ok_or(BAD)?;
            if !props.contains_key(name) || !seen.insert(name) {
                return Err(BAD);
            }
        }
    }
    Ok(())
}

fn fits(field: &Value, value: &Value) -> bool {
    match field["type"].as_str() {
        Some("string") => value.as_str().is_some_and(|s| {
            let n = s.chars().count() as u64;
            !s.contains('\0')
                && n >= field["minLength"].as_u64().unwrap_or(0)
                && n <= field["maxLength"].as_u64().unwrap_or(4096)
                && field["enum"]
                    .as_array()
                    .is_none_or(|opts| opts.contains(value))
        }),
        Some("boolean") => value.is_boolean(),
        Some("number" | "integer") => {
            (field["type"] != "integer" || value.is_i64())
                && value.as_f64().is_some_and(|n| {
                    n >= field["minimum"].as_f64().unwrap_or(-SAFE_INT as f64)
                        && n <= field["maximum"].as_f64().unwrap_or(SAFE_INT as f64)
                })
        }
        _ => false,
    }
}

/// Only explicitly opted-in tools can receive JSON. A legacy tool with an
/// unfamiliar schema must not silently become available to the Agent.
pub struct ToolInput {
    schema: Value,
    structured: bool,
}

impl ToolInput {
    pub(crate) fn structured(schema: &Value) -> Checked<Self> {
        check_schema(schema)?;
        let mut schema = schema.clone();
        schema["additionalProperties"] = json!(false);
        Ok(Self {
            schema,
            structured: true,
        })
    }

    pub fn from_spec(spec: &Value) -> Option<Self> {
        let schema = &spec["schema"];
        match spec.get("input_format") {
            Some(format) if format == "json" => return Self::structured(schema).ok(),
            Some(format) if format != "text" => return None,
            _ => (),
        }
        if !schema.is_null()
            && (schema["type"] != "string"
                || keys(schema, &["type", "minLength", "maxLength"]).is_err())
        {
            return None;
        }
        let min = bound(schema, "minLength", 0).ok()?;
        let max = bound(schema, "maxLength", 4096).ok()?.min(4096);
        if min < 0 || min > max {
            return None;
        }
        let schema = json!({"type":"object","additionalProperties":false,"required":["input"],
            "properties":{"input":{"type":"string","minLength":min,"maxLength":max}}});
        Some(Self {
            schema,
            structured: false,
        })
    }

    pub fn parameters(&self) -> &Value {
        &self.schema
    }

    pub fn encode(&self, args: &Value) -> Checked<String> {
        let fields = args.as_object().ok_or(INVALID)?;
        for name in self.schema["required"].as_array().into_iter().flatten() {
            if !fields.contains_key(name.as_str().ok_or(INVALID)?) {
                return Err(INVALID);
            }
        }
        for (name, value) in fields {
            if !fits(&self.schema["properties"][name], value) {
                return Err(INVALID);
            }
        }
        let encoded = if self.structured {
            args.to_string()
        } else {
            args["input"].as_str().ok_or(INVALID)?.to_owned()
        };
        if encoded.len() > MAX_INPUT {
            return Err("插件工具输入超过 16 KiB");
        }
        Ok(encoded)
    }
}
