use crate::{
    blocking,
    net::{self, Payload},
};
use encoding_rs::GB18030;
use reqwest::Url;
use scraper::{Html, Selector};
use serde_json::{Value, json};

pub(crate) fn decode(body: &Payload) -> String {
    let sample =
        String::from_utf8_lossy(&body.bytes[..body.bytes.len().min(2048)]).to_ascii_lowercase();
    let gb = ["gbk", "gb2312", "gb18030"].into_iter().any(|e| {
        body.mime.contains(e)
            || sample.contains(&format!("charset={e}"))
            || sample.contains(&format!("charset=\"{e}"))
            || sample.contains(&format!("charset='{e}"))
    });
    if !gb {
        match std::str::from_utf8(&body.bytes) {
            Ok(s) => return s.to_owned(),
            Err(e) if e.error_len().is_none() || body.mime.contains("utf-8") => {
                return String::from_utf8_lossy(&body.bytes).into_owned();
            }
            _ => {}
        }
    }
    GB18030.decode(&body.bytes).0.into_owned()
}
fn compact(s: &str, limit: usize) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(limit)
        .collect()
}
fn parse_rss(body: Payload, count: usize) -> Result<Value, String> {
    let text = decode(&body);
    let doc = roxmltree::Document::parse(&text).map_err(|_| "搜索服务未返回有效 RSS")?;
    let mut items = Vec::new();
    for item in doc.descendants().filter(|n| n.has_tag_name("item")) {
        let field = |name: &str| {
            item.children()
                .find(|n| n.has_tag_name(name))
                .and_then(|n| n.text())
                .unwrap_or_default()
                .trim()
        };
        let title = compact(field("title"), 180);
        let Ok(url) = net::public_url(field("link")) else {
            continue;
        };
        if title.is_empty() {
            continue;
        }
        let description = Html::parse_fragment(field("description"));
        let snippet = compact(&description.root_element().text().collect::<String>(), 400);
        items.push(json!({"title":title,"url":url.as_str(),"snippet":snippet}));
        if items.len() == count.clamp(1, 10) {
            break;
        }
    }
    if !doc.descendants().any(|n| n.has_tag_name("channel")) {
        return Err("搜索服务响应缺少结果列表".into());
    }
    Ok(json!({"items":items}))
}
pub(crate) async fn search(query: &str, count: usize) -> Result<Value, String> {
    let mut last = String::new();
    for base in ["https://www.bing.com/search", "https://cn.bing.com/search"] {
        let mut url = Url::parse(base).map_err(|_| "搜索服务地址无效")?;
        url.query_pairs_mut()
            .append_pair("format", "rss")
            .append_pair("q", query);
        let result = match net::download(url.as_str(), 512 * 1024, false).await {
            Ok(body) => blocking(move || parse_rss(body, count)).await,
            Err(e) => Err(e),
        };
        match result {
            Ok(v) => return Ok(v),
            Err(e) => last = e,
        }
    }
    Err(format!("搜索失败，{last}"))
}
fn page(body: Payload, max: usize) -> Result<Value, String> {
    if !body.mime.is_empty()
        && !body.mime.starts_with("text/")
        && !body.mime.starts_with("application/xhtml+xml")
    {
        return Err("该地址没有返回网页或纯文本".into());
    }
    let source = decode(&body);
    let limit = max.clamp(1, 12000);
    let mut title = String::new();
    let mut text = String::new();
    if body.mime.starts_with("text/plain") {
        text = source;
    } else {
        let doc = Html::parse_document(&source);
        let selector = |s: &str| Selector::parse(s).map_err(|_| "正文解析失败");
        if let Some(t) = doc.select(&selector("title")?).next() {
            title = compact(&t.text().collect::<String>(), 200);
        }
        let main = selector("article,main,[role=main]")?;
        let body = selector("body")?;
        let root = doc
            .select(&main)
            .next()
            .or_else(|| doc.select(&body).next())
            .unwrap_or_else(|| doc.root_element());
        for node in root.descendants() {
            let Some(value) = node.value().as_text() else {
                continue;
            };
            if node
                .ancestors()
                .take(128)
                .filter_map(|n| n.value().as_element())
                .any(|el| {
                    matches!(
                        el.name(),
                        "script"
                            | "style"
                            | "nav"
                            | "head"
                            | "footer"
                            | "aside"
                            | "iframe"
                            | "noscript"
                            | "template"
                            | "svg"
                            | "form"
                    ) || el.attr("hidden").is_some()
                        || el.attr("aria-hidden") == Some("true")
                })
            {
                continue;
            }
            let value = value.trim();
            if value.is_empty() {
                continue;
            }
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(value);
            if text.len() > limit * 4 {
                break;
            }
        }
    }
    let truncated = body.truncated || text.chars().nth(limit).is_some();
    let text: String = text.chars().take(limit).collect();
    if text.trim().is_empty() {
        return Err("没有可读取的静态正文，网页可能需要脚本或登录".into());
    }
    Ok(json!({"title":title,"text":text,"truncated":truncated}))
}
pub(crate) async fn read(url: &str, max: usize) -> Result<Value, String> {
    let (body, community) = net::static_page(url).await?;
    let mut result = blocking(move || page(body, max)).await?;
    if community {
        result["evidence_text"] = json!("");
        result["reading_scope"] =
            json!("静态页面未区分作者与评论，只作浏览。请用 browse_page 打开详情页核实来源。");
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chinese_page_and_feed() {
        let bytes=GB18030.encode("<title>鲸鱼</title><nav>广告</nav><article><script>脚本</script><p>海洋里的鲸鱼</p></article>").0.into_owned();
        let body = Payload {
            bytes,
            mime: "text/html;charset=gbk".into(),
            truncated: false,
        };
        let data = page(body, 4).unwrap();
        assert_eq!(data["title"], "鲸鱼");
        assert_eq!(data["text"], "海洋里的");
        assert_eq!(data["truncated"], true);
        let rss = "<rss><channel><item><title>鲸鱼</title><link>https://test.example/news</link><description>&lt;b&gt;科普&lt;/b&gt;</description></item><item><title>内网</title><link>http://127.0.0.1</link></item></channel></rss>";
        let data = parse_rss(
            Payload {
                bytes: rss.as_bytes().to_vec(),
                mime: String::new(),
                truncated: false,
            },
            10,
        )
        .unwrap();
        assert_eq!(data["items"].as_array().unwrap().len(), 1);
        assert_eq!(data["items"][0]["snippet"], "科普");
    }
}
