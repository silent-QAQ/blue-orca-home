use crate::Error;
use serde_json::Value;

pub(super) const MAX_EVENT: usize = 512 * 1024;

#[derive(Default)]
pub(super) struct Decoder {
    line: Vec<u8>,
    event: Vec<u8>,
    first_line_read: bool,
    scanner: Scanner,
}

#[derive(Default)]
struct Scanner {
    depth: usize,
    quoted: bool,
    escaped: bool,
}

impl Scanner {
    // 只定位最外层对象的结束位置。嵌套和字符串是否合法由 serde_json 统一检查。
    fn complete(&mut self, data: &[u8]) -> Result<bool, Error> {
        if self.depth == 0 && !data.starts_with(b"{") {
            return Err(Error::Format);
        }
        for &byte in data {
            if self.escaped {
                self.escaped = false;
            } else if self.quoted && byte == b'\\' {
                self.escaped = true;
            } else if byte == b'"' {
                self.quoted = !self.quoted;
            } else if !self.quoted {
                match byte {
                    b'{' | b'[' => self.depth += 1,
                    b'}' | b']' => self.depth = self.depth.checked_sub(1).ok_or(Error::Format)?,
                    _ => (),
                }
            }
        }
        if self.quoted {
            return Err(Error::Format);
        }
        Ok(self.depth == 0)
    }
}

impl Decoder {
    /// 只按字节识别换行符，UTF-8 解码交给完整事件的 JSON 解析器。
    pub(super) fn push(
        &mut self,
        bytes: &[u8],
        mut emit: impl FnMut(Value) -> Result<(), Error>,
    ) -> Result<bool, Error> {
        for part in bytes.split_inclusive(|&byte| byte == b'\n') {
            if part.len() > MAX_EVENT - self.line.len() {
                return Err(Error::TooLarge);
            }
            self.line.extend_from_slice(part);
            if !part.ends_with(b"\n") {
                continue;
            }
            self.line.pop();
            let mut line = self.line.strip_suffix(b"\r").unwrap_or(&self.line);
            if !self.first_line_read {
                line = line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line);
                self.first_line_read = true;
            }
            if line.is_empty() {
                if !self.event.is_empty() {
                    return Err(Error::Format);
                }
            } else if let Some(data) = line.strip_prefix(b"data:") {
                let data = data.trim_ascii();
                if data == b"[DONE]" {
                    return if self.event.is_empty() {
                        Ok(true)
                    } else {
                        Err(Error::Format)
                    };
                }
                if !data.is_empty() {
                    if data.len() > MAX_EVENT - self.event.len() {
                        return Err(Error::TooLarge);
                    }
                    self.event.extend_from_slice(data);
                    // 兼容连续 data 行间省略空行的服务，也支持一个 JSON 跨多个 data 行。
                    if self.scanner.complete(data)? {
                        let value: Value =
                            serde_json::from_slice(&self.event).map_err(|_| Error::Format)?;
                        if !value["error"].is_null() {
                            return Err(Error::classify(200, &self.event));
                        }
                        emit(value)?;
                        self.event.clear();
                    }
                    if !self.event.is_empty() {
                        if self.event.len() == MAX_EVENT {
                            return Err(Error::TooLarge);
                        }
                        self.event.push(b'\n');
                    }
                }
            }
            self.line.clear();
        }
        Ok(false)
    }

    pub(super) fn eof(&self) -> Result<bool, Error> {
        if self.line.trim_ascii().starts_with(b"{") {
            if let Ok(value) = serde_json::from_slice::<Value>(&self.line)
                && !value["error"].is_null()
            {
                return Err(Error::classify(200, &self.line));
            }
            return Err(Error::Format);
        }
        Ok(self.event.is_empty()
            && self
                .line
                .strip_prefix(b"data:")
                .is_some_and(|d| d.trim_ascii() == b"[DONE]"))
    }
}
