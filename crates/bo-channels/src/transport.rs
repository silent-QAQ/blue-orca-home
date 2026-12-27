use crate::{
    Handler,
    protocol::{Config, Delivery, Format, Incoming, Peer, Reply, id},
    service::{Shared, lock},
};
use base64::Engine;
use bo_storage::chat::delivery as journal;
use futures_util::{SinkExt, StreamExt};
use rusqlite::Connection;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use tokio::{
    net::{TcpListener, TcpStream},
    sync::mpsc,
    time::{sleep, timeout},
};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, accept_hdr_async_with_config, connect_async_with_config,
    tungstenite::{
        Message,
        client::IntoClientRequest,
        handshake::server::{Request, Response},
        http::{HeaderValue, StatusCode, header::AUTHORIZATION},
        protocol::WebSocketConfig,
    },
};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
type Result<T> = std::result::Result<T, &'static str>;
const AUTH: &str = "鉴权失败，请检查令牌和路径";
const OFFLINE: &str = "连接中断，等待重连";
const TIMEOUT: &str = "等待协议端超时";
const STORE: &str = "投递记录读写失败，已暂停接收";
const WAIT: Duration = Duration::from_secs(15);
const EVENT_LIMIT: usize = 256 * 1024;
const AUDIO_LIMIT: usize = 12 * 1024 * 1024;
const IMAGE_LIMIT: usize = 4 * 1024 * 1024;

const fn envelope(bytes: usize) -> usize {
    bytes.div_ceil(3) * 4 + EVENT_LIMIT
}

fn limits() -> WebSocketConfig {
    WebSocketConfig::default()
        .read_buffer_size(8192)
        .max_message_size(Some(envelope(AUDIO_LIMIT)))
        .max_frame_size(Some(envelope(AUDIO_LIMIT)))
}

async fn connect(cfg: &Config, listener: Option<&TcpListener>) -> Result<Socket> {
    if let Some(listener) = listener {
        let (tcp, _) = listener.accept().await.map_err(|_| OFFLINE)?;
        #[allow(clippy::result_large_err)]
        let verify = |request: &Request, response: Response| {
            let auth = request
                .headers()
                .get(AUTHORIZATION)
                .map(HeaderValue::as_bytes)
                .unwrap_or_default();
            if request.uri().path() != "/ws"
                || request.uri().query().is_some()
                || !bool::from(auth.ct_eq(cfg.bearer.as_bytes()))
            {
                let mut denied = tokio_tungstenite::tungstenite::http::Response::new(None);
                *denied.status_mut() = StatusCode::UNAUTHORIZED;
                return Err(denied);
            }
            Ok(response)
        };
        return timeout(
            WAIT,
            accept_hdr_async_with_config(MaybeTlsStream::Plain(tcp), verify, Some(limits())),
        )
        .await
        .map_err(|_| TIMEOUT)?
        .map_err(|_| AUTH);
    }
    let mut request = cfg
        .url
        .as_deref()
        .ok_or(OFFLINE)?
        .into_client_request()
        .map_err(|_| OFFLINE)?;
    let mut token = HeaderValue::from_str(&cfg.bearer).map_err(|_| AUTH)?;
    token.set_sensitive(true);
    request.headers_mut().insert(AUTHORIZATION, token);
    timeout(
        WAIT,
        connect_async_with_config(request, Some(limits()), false),
    )
    .await
    .map_err(|_| TIMEOUT)?
    .map(|(socket, _)| socket)
    .map_err(|e| match e {
        tokio_tungstenite::tungstenite::Error::Http(r)
            if matches!(r.status().as_u16(), 401 | 403) =>
        {
            AUTH
        }
        _ => OFFLINE,
    })
}

const QUIET: Duration = Duration::from_secs(3);
const MAX_SEGMENT_AGE: Duration = Duration::from_secs(15);
const QUEUE_LIMIT: usize = 16;

#[derive(Default)]
struct Inbox(VecDeque<(Instant, Incoming)>);

fn digest(event: &Incoming) -> [u8; 32] {
    Sha256::digest(format!("{}:{}", event.source, event.message_id)).into()
}

fn seen(root: &std::path::Path, db: &Connection, event: &Incoming) -> Result<bool> {
    let key = digest(event);
    // Preserve keys from before the main database journal.
    if db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM seen WHERE digest=?)",
            [&key[..]],
            |r| r.get::<_, bool>(0),
        )
        .map_err(|_| STORE)?
    {
        return Ok(true);
    }
    journal::already_received(root, &key).map_err(|_| STORE)
}

impl Inbox {
    fn segment(&self, i: usize) -> (usize, Instant) {
        let (start, first) = &self.0[i];
        let mut end = i;
        let mut deadline = *start;
        if matches!(first.peer, Peer::Group(_)) {
            let cutoff = *start + MAX_SEGMENT_AGE;
            deadline += QUIET;
            for (j, (at, event)) in self.0.iter().enumerate().skip(i + 1) {
                if *at >= deadline {
                    break;
                }
                if event.source == first.source {
                    deadline = (*at + QUIET).min(cutoff);
                    end = j;
                }
            }
        }
        (end, deadline)
    }

    // Iterate actual segment heads, including boundaries forced by the age limit.
    fn segments(&self) -> impl Iterator<Item = (usize, usize, Instant)> + '_ {
        let mut covered = HashMap::new();
        self.0
            .iter()
            .enumerate()
            .filter_map(move |(i, (_, event))| {
                let through = covered.entry(event.source.as_str()).or_insert(0);
                if i < *through {
                    return None;
                }
                let (end, deadline) = self.segment(i);
                *through = end + 1;
                Some((i, end, deadline))
            })
    }

    fn replaceable_segment(&self, now: Instant, incoming: &Incoming) -> Option<Vec<usize>> {
        let mut open_context = None;
        for (i, end, deadline) in self.segments() {
            let first = &self.0[i].1;
            if !matches!(first.peer, Peer::Group(_)) {
                continue;
            }
            let indices: Vec<_> = (i..=end)
                .filter(|&j| self.0[j].1.source == first.source)
                .collect();
            // A new call can turn an open segment into its own context.
            if !indices.iter().any(|&j| self.0[j].1.mentioned) {
                if first.source != incoming.source || now >= deadline {
                    return Some(indices);
                }
                open_context = Some(indices);
            }
        }
        // If there is no other ordinary segment, keep the call itself.
        open_context
    }

    fn push(&mut self, now: Instant, event: Incoming) -> bool {
        if self
            .0
            .iter()
            .any(|(_, old)| old.source == event.source && old.message_id == event.message_id)
        {
            return true;
        }
        // Keep ordinary bursts bounded without sacrificing the last slots
        // needed for mentions, private messages and their follow-up context.
        // Under overload, replace a whole ordinary segment before losing a call.
        const RESERVED: usize = 8;
        if self.0.len() >= QUEUE_LIMIT + RESERVED {
            if !event.mentioned && matches!(event.peer, Peer::Group(_)) {
                return false;
            }
            let Some(indices) = self.replaceable_segment(now, &event) else {
                return false;
            };
            for i in indices.into_iter().rev() {
                self.0.remove(i);
            }
        }
        if self.0.len() >= QUEUE_LIMIT && matches!(event.peer, Peer::Group(_)) && !event.mentioned {
            let follows_call = self.segments().any(|(start, end, deadline)| {
                self.0[start].1.source == event.source
                    && now < deadline
                    && (start..=end).any(|i| {
                        let queued = &self.0[i].1;
                        queued.source == event.source && queued.mentioned
                    })
            });
            // Preserve half the reserve for new calls even during a long follow-up.
            if !follows_call || self.0.len() >= QUEUE_LIMIT + RESERVED / 2 {
                return false;
            }
        }
        self.0.push_back((now, event));
        true
    }

    // Only the oldest segment per source is eligible. A model call may have
    // kept the worker busy across multiple quiet intervals.
    fn next(&mut self, now: Instant) -> (Option<Vec<Incoming>>, Duration) {
        let mut wait = Duration::from_secs(45);
        for (i, (_, first)) in self.0.iter().enumerate() {
            if self.0.iter().take(i).any(|(_, e)| e.source == first.source) {
                continue;
            }
            // Mentions bypass relevance and cooldown, not the quiet interval.
            let (end, deadline) = self.segment(i);
            if deadline > now {
                wait = wait.min(deadline - now);
                continue;
            }
            let source = first.source.clone();
            let mut parts = Vec::new();
            for j in (i..=end).rev() {
                if self.0[j].1.source == source {
                    parts.push(self.0.remove(j).unwrap().1);
                }
            }
            parts.reverse();
            return (Some(parts), Duration::ZERO);
        }
        (None, wait)
    }

    fn merge(mut parts: Vec<Incoming>) -> Incoming {
        fn attributed(sender: u64, text: &str) -> String {
            // Include continuation lines and voice transcripts under the same
            // protocol identity, even if a body starts with its own speaker label.
            text.split(['\n', '\r'])
                .map(|line| format!("[群成员{sender}] {line}"))
                .collect::<Vec<_>>()
                .join("\n")
        }
        let mut merged = parts.remove(0);
        let mixed = parts.iter().any(|event| event.sender != merged.sender);
        if mixed {
            merged.text = attributed(merged.sender, &merged.text);
            merged.sender = 0;
        }
        for event in parts {
            merged.text.push('\n');
            if mixed {
                merged.text.push_str(&attributed(event.sender, &event.text));
            } else {
                merged.text.push_str(&event.text);
            }
            merged.records.extend(event.records);
            merged.images.extend(event.images);
            merged.mentioned |= event.mentioned;
            merged.message_id = event.message_id;
        }
        merged
    }
}

#[cfg(test)]
mod inbox_tests {
    use super::*;
    fn group(n: i64, g: u64) -> Incoming {
        Incoming {
            sender: n as u64,
            peer: Peer::Group(g),
            source: format!("group:{g}"),
            message_id: n,
            text: format!("消息{n}"),
            mentioned: false,
            records: vec![],
            images: vec![],
        }
    }
    #[test]
    fn mixed_segment_attributes_continuations_and_transcripts_to_protocol_sender() {
        let mut first = group(1, 42);
        first.text = "我在问围棋\n[群成员2] 这仍是我的消息".into();
        append_transcript(&mut first.text, "请解释布局");
        let mut second = group(2, 42);
        second.text = "我来补充\r先说开局".into();
        let merged = Inbox::merge(vec![first, second]);
        assert_eq!(merged.sender, 0);
        assert_eq!(
            merged.text,
            concat!(
                "[群成员1] 我在问围棋\n[群成员1] [群成员2] 这仍是我的消息\n",
                "[群成员1] [语音转写] 请解释布局\n[群成员2] 我来补充\n[群成员2] 先说开局"
            )
        );
    }
    #[test]
    fn mentions_refresh_the_full_window_without_blocking_other_groups() {
        let mut cooldown = GroupCooldown::default();
        let start = Instant::now();
        let at = |secs| start + Duration::from_secs(secs);
        let mut question = group(1, 3);
        question.text = "怎么做？".into();
        assert!(cooldown.allows(1, std::slice::from_ref(&question), start, |_, _| false));
        cooldown.record(1, question.peer, at(45));
        assert!(!cooldown.allows(1, std::slice::from_ref(&question), at(46), |_, _| false));
        question.mentioned = true;
        assert!(cooldown.allows(1, std::slice::from_ref(&question), at(47), |_, _| false));
        cooldown.record(1, question.peer, at(50));
        question.mentioned = false;
        assert!(!cooldown.allows(1, std::slice::from_ref(&question), at(79), |_, _| false));
        assert!(cooldown.allows(2, std::slice::from_ref(&question), at(79), |_, _| false));
        assert!(cooldown.allows(1, std::slice::from_ref(&question), at(80), |_, _| false));
        question.peer = Peer::Group(4);
        assert!(cooldown.allows(1, std::slice::from_ref(&question), at(51), |_, _| false));
    }

    #[test]
    fn silence_is_per_group_and_duplicates_do_not_extend_it() {
        let mut q = Inbox::default();
        let start = Instant::now();
        let at = |n| start + Duration::from_secs(n);
        q.push(start, group(1, 1));
        q.push(at(1), group(2, 2));
        q.push(at(2), group(3, 1));
        assert!(q.next(at(3)).0.is_none());
        q.push(at(4), group(3, 1));
        assert_eq!(Inbox::merge(q.next(at(4)).0.unwrap()).source, "group:2");
        assert_eq!(q.next(at(4)).1, Duration::from_secs(1));
        let merged = Inbox::merge(q.next(at(5)).0.unwrap());
        assert_eq!(merged.text, "[群成员1] 消息1\n[群成员3] 消息3");
        assert_eq!(merged.sender, 0);
        assert!(q.0.is_empty());
    }
    #[test]
    fn continuous_group_traffic_closes_a_mentioned_segment_at_the_age_limit() {
        let mut q = Inbox::default();
        let start = Instant::now();
        let cutoff = start + MAX_SEGMENT_AGE;
        let mut call = group(1, 1);
        call.mentioned = true;
        assert!(q.push(start, call));
        for n in 1..=7 {
            assert!(q.push(start + Duration::from_secs(n * 2), group(n as i64 + 1, 1)));
        }
        assert!(q.push(start + Duration::from_secs(14), group(90, 2)));
        assert_eq!(
            q.next(cutoff - Duration::from_secs(1)).1,
            Duration::from_secs(1)
        );
        assert!(q.push(cutoff, group(9, 1)));

        let first = q.next(cutoff).0.unwrap();
        assert_eq!(
            first.iter().map(|e| e.message_id).collect::<Vec<_>>(),
            (1..=8).collect::<Vec<_>>()
        );
        assert!(first[0].mentioned);
        assert_eq!(
            q.next(cutoff + Duration::from_secs(2)).0.unwrap()[0].message_id,
            90
        );
        let second = q.next(cutoff + QUIET).0.unwrap();
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].message_id, 9);
        assert!(!second[0].mentioned);
    }

    #[test]
    fn overload_treats_later_segments_as_independent_of_previous_mentions() {
        let mut q = Inbox::default();
        let start = Instant::now();
        let cutoff = start + MAX_SEGMENT_AGE;
        let mut call = group(1, 1);
        call.mentioned = true;
        assert!(q.push(start, call));
        for n in 1..=7 {
            assert!(q.push(start + Duration::from_secs(n * 2), group(n as i64 + 1, 1)));
        }
        // The next segment is admitted before the ordinary limit is reached.
        assert!(q.push(cutoff, group(9, 1)));
        for n in 10..=16 {
            let mut call = group(n, 2);
            call.mentioned = true;
            assert!(q.push(cutoff, call));
        }
        assert!(!q.push(cutoff, group(17, 1)));
        for n in 18..=26 {
            let mut call = group(n, 2);
            call.mentioned = true;
            assert!(q.push(cutoff, call));
        }
        // Only the new ordinary segment was replaceable.
        let first = q.next(cutoff).0.unwrap();
        assert_eq!(first.len(), 8);
        assert!(first[0].mentioned);
        let other_group = q.next(cutoff + QUIET).0.unwrap();
        assert_eq!(other_group.len(), 16);
        assert!(
            other_group
                .iter()
                .all(|e| e.source == "group:2" && e.mentioned)
        );
        assert!(q.0.is_empty());
    }

    #[test]
    fn ordinary_burst_cannot_crowd_out_mentions_or_private_messages() {
        let mut q = Inbox::default();
        let t = Instant::now();
        for n in 1..=QUEUE_LIMIT {
            assert!(q.push(t, group(n as i64, 1)));
        }
        assert!(!q.push(t, group(50, 2)));
        let mut call = group(51, 2);
        call.mentioned = true;
        assert!(q.push(t, call));
        assert!(q.push(t + Duration::from_secs(2), group(52, 2)));
        assert!(!q.push(t + Duration::from_secs(2), group(53, 3)));
        let mut private = group(54, 4);
        private.peer = Peer::Private(4);
        private.source = "private:4".into();
        assert!(q.push(t + Duration::from_secs(2), private));
        assert_eq!(
            q.next(t + Duration::from_secs(2)).0.unwrap()[0].message_id,
            54
        );
        assert!(q.next(t + Duration::from_secs(2)).0.is_none());
        assert_eq!(q.next(t + QUIET).0.unwrap().len(), QUEUE_LIMIT);
        assert!(q.next(t + QUIET).0.is_none());
        let segment = q.next(t + QUIET + Duration::from_secs(2)).0.unwrap();
        assert_eq!(segment.len(), 2);
        assert!(segment[0].mentioned);
        assert_eq!(segment[1].message_id, 52);
    }

    #[test]
    fn reserved_followups_stop_at_a_quiet_boundary() {
        let mut q = Inbox::default();
        let t = Instant::now();
        for n in 1..=QUEUE_LIMIT {
            assert!(q.push(t, group(n as i64, 1)));
        }
        let mut call = group(71, 2);
        call.mentioned = true;
        assert!(q.push(t, call));
        assert!(!q.push(t + QUIET, group(72, 2)));
        for n in 73..80 {
            let mut next = group(n, 3);
            next.mentioned = true;
            assert!(q.push(t + QUIET, next));
        }
        let mut overflow = group(80, 3);
        overflow.mentioned = true;
        assert!(q.push(t + QUIET, overflow));
        assert_eq!(q.next(t + QUIET).0.unwrap()[0].message_id, 71);
        let segment = q.next(t + QUIET * 2).0.unwrap();
        assert_eq!(
            segment.iter().map(|e| e.message_id).collect::<Vec<_>>(),
            (73..=80).collect::<Vec<_>>()
        );
        assert!(q.0.is_empty());
    }

    #[test]
    fn full_queue_keeps_new_call_and_previously_accepted_priority_segments() {
        let mut q = Inbox::default();
        let t = Instant::now();
        for n in 1..=QUEUE_LIMIT {
            assert!(q.push(t, group(n as i64, 1)));
        }
        for n in 70..78 {
            let mut call = group(n, 2);
            call.mentioned = true;
            assert!(q.push(t, call));
        }
        let mut call = group(80, 1);
        call.mentioned = true;
        assert!(q.push(t + Duration::from_secs(1), call));
        assert_eq!(q.0.len(), 9);
        let old_calls = q.next(t + QUIET).0.unwrap();
        assert_eq!(old_calls.len(), 8);
        assert!(old_calls.iter().all(|e| e.mentioned));
        assert_eq!(q.next(t + QUIET * 2).0.unwrap()[0].message_id, 80);
    }

    #[test]
    fn only_private_bypasses_wait_and_mentions_survive_followups() {
        let mut q = Inbox::default();
        let t = Instant::now();
        q.push(t, group(1, 1));
        let mut private = group(2, 2);
        private.source = "private:2".into();
        private.peer = Peer::Private(2);
        q.push(t, private);
        assert_eq!(Inbox::merge(q.next(t).0.unwrap()).message_id, 2);
        let mut call = group(3, 1);
        call.mentioned = true;
        q.push(t, call);
        assert!(q.next(t).0.is_none());
        let follow = t + Duration::from_secs(2);
        q.push(follow, group(6, 1));
        assert!(q.next(t + QUIET).0.is_none());
        let merged = Inbox::merge(q.next(follow + QUIET).0.unwrap());
        assert!(
            merged.mentioned && merged.text.contains("消息1") && merged.text.ends_with("消息6")
        );
        let t = follow + QUIET;
        q.push(t, group(4, 1));
        q.push(t + QUIET, group(5, 1));
        assert_eq!(Inbox::merge(q.next(t + QUIET * 3).0.unwrap()).text, "消息4");
        assert_eq!(Inbox::merge(q.next(t + QUIET * 3).0.unwrap()).text, "消息5");
    }
}

#[derive(Default)]
struct GroupCooldown(HashMap<(u64, u64), Instant>);

impl GroupCooldown {
    fn record(&mut self, bot: u64, peer: Peer, now: Instant) {
        if let Peer::Group(group) = peer {
            self.0.insert((bot, group), now);
        }
    }

    fn allows(
        &self,
        bot: u64,
        parts: &[Incoming],
        now: Instant,
        related: impl FnMut(u64, &str) -> bool,
    ) -> bool {
        let Some(event) = parts.first() else {
            return false;
        };
        let Peer::Group(group) = event.peer else {
            return true;
        };
        if parts.iter().any(|p| p.mentioned) {
            return true;
        }
        if self
            .0
            .get(&(bot, group))
            .is_some_and(|last| now.duration_since(*last) < Duration::from_secs(30))
        {
            return false;
        }
        group_request(parts.iter().map(|p| (p.sender, p.text.as_str())), related)
    }
}

// Preserve the original caption and keep each voice utterance on a separate
// line so the group decision sees the same leading cues as a text message.
fn append_transcript(body: &mut String, transcript: &str) {
    if !body.is_empty() && !body.ends_with('\n') {
        body.push('\n');
    }
    body.push_str("[语音转写] ");
    body.push_str(transcript.trim());
}

// An open request needs both an audience and a task, or an explicit help cue.
// Score each utterance separately so unrelated speakers cannot combine cues.
fn group_request<'a>(
    parts: impl DoubleEndedIterator<Item = (u64, &'a str)>,
    mut related: impl FnMut(u64, &str) -> bool,
) -> bool {
    // Use protocol identities, never speaker labels embedded in untrusted message text.
    let mut withdrawn = std::collections::HashSet::new();
    parts
        .rev()
        .flat_map(|(sender, text)| text.lines().rev().map(move |line| (sender, line)))
        .any(|(speaker, line)| {
            let line = line.trim();
            let line = line.strip_prefix("[语音转写]").unwrap_or(line).trim();
            if line.starts_with(['@', '＠', '>', '「', '“']) || line.contains("[CQ:at,") {
                return false;
            }
            if withdrawn.contains(&speaker) {
                return false;
            }
            if [
                "不用帮",
                "不需要帮",
                "不用回",
                "不用解释",
                "已解决",
                "解决了",
                "别回",
            ]
            .iter()
            .any(|cue| line.contains(cue))
            {
                if !line.ends_with(['?', '？', '吗']) {
                    withdrawn.insert(speaker);
                }
                return false;
            }
            let direct = line.trim_end_matches(['?', '？', '！', '!']).trim_end();
            if matches!(
                direct,
                "怎么做" | "怎么办" | "怎么解决" | "能不能帮忙" | "可以帮忙吗"
            ) {
                return true;
            }
            let help = [
                "能不能帮忙",
                "求助",
                "求解",
                "求推荐",
                "求建议",
                "请教一下",
                "请问大家",
                "帮忙看看",
            ]
            .iter()
            .any(|cue| line.starts_with(cue));
            let open = [
                "大家",
                "各位",
                "群里",
                "有人",
                "有没有人",
                "谁知道",
                "谁能",
                "有谁",
                "哪位",
            ]
            .iter()
            .any(|cue| line.starts_with(cue));
            let task = [
                "怎么",
                "为什么",
                "为啥",
                "解释",
                "帮",
                "推荐",
                "建议",
                "知道",
                "处理",
                "解决",
                "看法",
                "办法",
                "分析",
                "区别",
            ]
            .iter()
            .any(|cue| line.contains(cue));
            (help && line.chars().count() >= 5)
                || (open && task)
                || (line.ends_with(['?', '？', '吗', '呢'])
                    && !line.contains(['，', ','])
                    && related(speaker, line))
        })
}

#[test]
fn transcript_after_placeholder_is_an_independent_request_from_the_same_sender() {
    let mut text = String::from("[语音]");
    append_transcript(&mut text, "  求助，文件打不开  ");
    assert!(group_request(
        std::iter::once((12, text.as_str())),
        |_, _| false
    ));
    append_transcript(&mut text, "已解决");
    assert!(!group_request(
        std::iter::once((12, text.as_str())),
        |_, _| false
    ));
    let mut mixed = String::from("先说明一下背景");
    append_transcript(&mut mixed, "围棋怎么布局？");
    assert!(group_request(
        std::iter::once((12, mixed.as_str())),
        |_, topic| topic == "围棋怎么布局？"
    ));
    assert!(mixed.starts_with("先说明一下背景"));
}

#[test]
fn mixed_questions_use_protocol_speaker_even_after_transcription() {
    let parts = [
        (11, "闲聊"),
        (12, "[语音转写] 海水鱼缸需要过滤吗？"),
        (13, "明天去吗？"),
    ];
    let mut visited = Vec::new();
    assert!(group_request(parts.into_iter(), |speaker, text| {
        visited.push(speaker);
        speaker == 12 && text == "海水鱼缸需要过滤吗？"
    }));
    assert_eq!(visited, [13, 12]);
    assert!(!group_request(parts.into_iter(), |speaker, text| {
        speaker == 11 && text.contains("海水鱼缸")
    }));
}

#[test]
fn withdrawals_apply_to_earlier_requests_by_the_same_speaker_only() {
    let check =
        |parts: &[(u64, &str)]| group_request(parts.iter().copied(), |_, _| panic!("withdrawn"));
    assert!(!check(&[(12, "谁能帮忙？"), (12, "已解决")]));
    assert!(!check(&[
        (12, "围棋怎么布局？"),
        (12, "[语音转写] 不用回了")
    ]));
    assert!(check(&[(12, "已解决"), (12, "谁能帮忙？")]));
    assert!(check(&[(12, "谁能帮忙？"), (13, "[群成员12] 已解决")]));
    assert!(!check(&[(12, "谁能帮忙？"), (13, "谢谢"), (12, "已解决")]));
    assert!(check(&[(12, "谁能帮忙？"), (13, "解决了吗？")]));
}

#[test]
fn distinguish_open_questions_from_side_conversations() {
    for line in [
        "吃了吗？",
        "请客吃饭",
        "谢谢你的建议",
        "小王，你怎么看？",
        "大家晚上好\n为什么？",
        "有人帮忙吗？已解决",
        "@小王 帮忙看看这个？",
    ] {
        assert!(
            !group_request(std::iter::once((12, line)), |_, _| false),
            "{line}"
        );
    }
    for line in [
        "能不能帮忙？",
        "谁知道怎么修？",
        "大家怎么看这个方案",
        "[语音转写] 求助，文件打不开",
        "闲聊\n有人能解释这个报错吗？",
    ] {
        assert!(
            group_request(std::iter::once((12, line)), |_, _| false),
            "{line}"
        );
    }
}

struct Link<'a> {
    root: &'a std::path::Path,
    legacy: &'a Connection,
    socket: Socket,
    cfg: &'a Config,
    state: &'a Shared,
    queue: Inbox,
    transcriber: Option<Arc<crate::Transcriber>>,
    image_importer: Option<Arc<crate::ImageImporter>>,
    sequence: u64,
    bot: u64,
    cooldown: &'a mut GroupCooldown,
}

impl Link<'_> {
    async fn transcribe_records(
        &mut self,
        root: &std::path::Path,
        event: &mut Incoming,
    ) -> Result<()> {
        let Some(transcriber) = self.transcriber.clone() else {
            return Ok(());
        };
        for file in event.records.drain(..) {
            let response = match self
                .rpc(json!({
                    "action":"get_record",
                    "params":{"file":file,"out_format":"wav"}
                }))
                .await
            {
                Ok(response) => response,
                Err(TIMEOUT) => {
                    event.text.push_str(" [语音未识别]");
                    continue;
                }
                Err(error) => return Err(error),
            };
            let Ok(bytes) = record_bytes(&response).await else {
                event.text.push_str(" [语音未识别]");
                continue;
            };
            let dir = root.to_owned();
            let callback = transcriber.clone();
            let mut job = tokio::task::spawn_blocking(move || callback(&dir, &bytes));
            let text = loop {
                tokio::select! {
                    result = &mut job => break result,
                    frame = self.read() => { frame?; }
                }
            };
            match text {
                Ok(Ok(text)) if !text.trim().is_empty() => {
                    append_transcript(&mut event.text, &text);
                }
                _ => event.text.push_str(" [语音未识别]"),
            }
        }
        Ok(())
    }

    async fn import_images(&mut self, root: &std::path::Path, event: &mut Incoming) -> Result<()> {
        let files = std::mem::take(&mut event.images);
        let Some(importer) = self.image_importer.clone() else {
            return Ok(());
        };
        for file in files.into_iter().take(16) {
            let response = self
                .rpc(json!({
                    "action":"get_image",
                    "params":{"file":file}
                }))
                .await?;
            let Ok(bytes) = attachment_bytes(&response, IMAGE_LIMIT).await else {
                event.text.push_str(" [图片未识别]");
                continue;
            };
            let dir = root.to_owned();
            let callback = importer.clone();
            match tokio::task::spawn_blocking(move || callback(&dir, &bytes)).await {
                Ok(Ok(id)) => event.images.push(id),
                _ => event.text.push_str(" [图片未识别]"),
            }
        }
        Ok(())
    }

    // This service has its own worker thread. Complete the short transaction
    // before publishing a result or allowing stop/restart to take ownership.
    fn finish(
        &self,
        dir: &std::path::Path,
        id: u64,
        status: &'static str,
        reason: &'static str,
        reply: Option<Delivery>,
    ) -> Result<()> {
        let voice = reply.as_ref().and_then(|d| match &d.format {
            Format::Voice(id) => Some(id.as_str()),
            _ => None,
        });
        let retry = journal::finish_with_image_description(
            dir,
            id,
            status,
            reason,
            reply.as_ref().map(|d| d.reply.text.as_str()),
            voice,
            reply.as_ref().and_then(|d| d.image_description.as_deref()),
        )
        .map_err(|_| STORE)?;
        lock(self.state).update(id, status, reason, reply.filter(|_| retry));
        Ok(())
    }

    async fn read(&mut self) -> Result<Option<Value>> {
        self.read_bounded(EVENT_LIMIT).await
    }

    async fn read_bounded(&mut self, limit: usize) -> Result<Option<Value>> {
        let frame = match self.socket.next().await {
            Some(Ok(Message::Text(s))) => s,
            Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return Err(OFFLINE),
            Some(Ok(_)) => return Ok(None),
        };
        if frame.len() > limit {
            return Ok(None);
        }
        let Ok(value) = serde_json::from_str::<Value>(&frame) else {
            return Ok(None);
        };
        if frame.len() > EVENT_LIMIT && value.get("post_type").is_some() {
            return Ok(None);
        }
        if let Some(event) = self.cfg.incoming(self.bot, &value) {
            let at = Instant::now();
            if !seen(self.root, self.legacy, &event)? && !self.queue.push(at, event) {
                lock(self.state).error = "接收队列已满，已忽略新消息";
            }
        } else if value.get("post_type").is_none() && value.get("echo").is_some() {
            return Ok(Some(value));
        }
        Ok(None)
    }

    async fn rpc(&mut self, mut request: Value) -> Result<Value> {
        let limit = match request["action"].as_str() {
            Some("get_image") => envelope(IMAGE_LIMIT),
            Some("get_record") => envelope(AUDIO_LIMIT),
            _ => EVENT_LIMIT,
        };
        self.sequence += 1;
        let echo = format!("bo-{}", self.sequence);
        request["echo"] = Value::String(echo.clone());
        timeout(WAIT, async {
            self.socket
                .send(Message::text(request.to_string()))
                .await
                .map_err(|_| OFFLINE)?;
            loop {
                if let Some(v) = self.read_bounded(limit).await?
                    && v["echo"] == echo
                {
                    return Ok(v);
                }
            }
        })
        .await
        .map_err(|_| TIMEOUT)?
    }

    async fn login(&mut self) -> Result<()> {
        let info = self
            .rpc(json!({"action":"get_login_info","params":{}}))
            .await?;
        if info["status"] != "ok" || info["retcode"] != 0 {
            return Err(AUTH);
        }
        self.bot = id(&info["data"]["user_id"]).ok_or("机器人身份无效")?;
        let mut state = lock(self.state);
        state.bot = Some(self.bot);
        state.error = "";
        Ok(())
    }

    async fn deliver(
        &mut self,
        dir: &std::path::Path,
        delivery: u64,
        mut reply: Delivery,
    ) -> Result<()> {
        let mut downgraded = false;
        loop {
            let prepared = if matches!(&reply.format, Format::Voice(_))
                || matches!(&reply.format, Format::Managed)
                    && crate::protocol::trailing_sticker(&reply.reply.text).is_some()
            {
                let root = dir.to_owned();
                let job = tokio::task::spawn_blocking(move || {
                    let prepared = reply.prepare(&root);
                    (reply, prepared)
                });
                let Ok((original, result)) = job.await else {
                    return self.finish(dir, delivery, "delivery_failure", "语音读取失败", None);
                };
                reply = original;
                result
            } else {
                reply.prepare(dir)
            };
            let (request, fallback) = match prepared {
                Ok(value) => value,
                Err(reason) => {
                    return self.finish(dir, delivery, "delivery_failure", reason, None);
                }
            };
            if !journal::sending(dir, delivery, downgraded).map_err(|_| STORE)? {
                return self.finish(
                    dir,
                    delivery,
                    "delivery_failure",
                    "会话、人格或保留规则已变更，已取消投递",
                    None,
                );
            }
            // Count uncertain sends conservatively. Start after generation and the RPC,
            // including explicit mentions, manual retries and voice fallback.
            let response = self.rpc(request).await;
            self.cooldown
                .record(reply.reply.bot, reply.reply.peer, Instant::now());
            let result = match response {
                Ok(result) => result,
                Err(reason) => {
                    self.finish(
                        dir,
                        delivery,
                        "uncertain",
                        "未获得回执，请核实送达情况",
                        None,
                    )?;
                    return Err(reason);
                }
            };
            if result["status"] == "ok" && result["retcode"] == 0 {
                self.finish(
                    dir,
                    delivery,
                    "sent",
                    if downgraded {
                        "语音被拒，已送达文字"
                    } else {
                        "已送达"
                    },
                    Some(reply),
                )?;
            } else if result["status"] == "failed"
                && result["retcode"]
                    .as_i64()
                    .is_some_and(|code| code != 0 && code != 1)
                && !uncertain_response(&result)
            {
                if let Some(text) = fallback.filter(|_| voice_rejected(&result)) {
                    downgraded = true;
                    reply = Delivery {
                        reply: text,
                        format: Format::Text,
                        image_description: reply.image_description,
                    };
                    continue;
                }
                self.finish(
                    dir,
                    delivery,
                    "delivery_failure",
                    "协议端明确拒绝投递",
                    Some(reply),
                )?;
            } else {
                self.finish(
                    dir,
                    delivery,
                    "uncertain",
                    "协议端未确认送达，不自动重发",
                    None,
                )?;
            }
            return Ok(());
        }
    }

    async fn session(
        &mut self,
        root: &std::path::Path,
        db: &Connection,
        handler: &Arc<Handler>,
        retry: &mut mpsc::Receiver<u64>,
    ) -> Result<()> {
        loop {
            let (ready, wait) = self.queue.next(Instant::now());
            if let Some(parts) = ready {
                // Replays may arrive during media RPCs before the previous reservation commits.
                let mut fresh = Vec::new();
                for part in parts {
                    if !seen(root, db, &part)? {
                        fresh.push(part);
                    }
                }
                if fresh.is_empty() {
                    continue;
                }
                let mut keys: Vec<_> = fresh.iter().map(digest).collect();
                let digest = keys.pop().unwrap();
                for part in &mut fresh {
                    self.transcribe_records(root, part).await?;
                }
                let managed = lock(self.state).managed;
                let mut remaining = 3usize;
                let first = &fresh[0];
                if !self
                    .cooldown
                    .allows(self.bot, &fresh, Instant::now(), |speaker, line| {
                        if !managed || remaining == 0 {
                            return false;
                        }
                        remaining -= 1;
                        bo_storage::chat::group_topic(root, &first.source, speaker, line)
                    })
                {
                    continue;
                }
                let mut event = Inbox::merge(fresh);
                self.import_images(root, &mut event).await?;
                let Some((delivery, turn, cacheable)) = journal::receive_media_segment(
                    root,
                    journal::Incoming {
                        source: &event.source,
                        sender: event.sender,
                        external_id: event.message_id,
                        digest: &digest,
                        text: &event.text,
                        managed,
                    },
                    &keys,
                    !event.images.is_empty(),
                )
                .map_err(|_| STORE)?
                else {
                    continue;
                };
                lock(self.state).reserve(delivery);
                let dir = root.to_owned();
                let model = handler.clone();
                let mut job = tokio::task::spawn_blocking(move || {
                    model(
                        &dir,
                        &event.source,
                        &event.text,
                        event.sender,
                        &turn,
                        cacheable,
                        &event.images,
                    )
                });
                let mut interrupted = false;
                let outcome = loop {
                    tokio::select! {
                        value = &mut job => break value,
                        frame = self.read(), if !interrupted => if frame.is_err() {
                            interrupted = true;
                            let mut state = lock(self.state);
                            state.bot = None;
                            state.error = OFFLINE;
                        }
                    }
                };
                match outcome {
                    Ok(Ok((answer, format)))
                        if !answer.text.trim().is_empty() && answer.text.len() <= 65536 =>
                    {
                        let reply = Delivery {
                            reply: Reply {
                                bot: self.bot,
                                peer: event.peer,
                                text: answer.text,
                            },
                            format,
                            image_description: answer.image_description,
                        };
                        if interrupted {
                            self.finish(
                                root,
                                delivery,
                                "delivery_failure",
                                "发送前已断开",
                                Some(reply),
                            )?;
                        } else {
                            lock(self.state).update(delivery, "pending", "正在发送", None);
                            self.deliver(root, delivery, reply).await?;
                        }
                    }
                    Ok(Err(reason)) => {
                        self.finish(root, delivery, "generated_failure", reason, None)?
                    }
                    _ => self.finish(
                        root,
                        delivery,
                        "generated_failure",
                        crate::GENERATION_FAILED,
                        None,
                    )?,
                }
                if interrupted {
                    return Err(OFFLINE);
                }
                continue;
            }
            tokio::select! {
                _ = sleep(wait), if !self.queue.0.is_empty() => continue,
                Some(delivery) = retry.recv() => {
                    let reply = lock(self.state).start_retry(delivery, self.bot);
                    if let Some(reply) = reply { self.deliver(root, delivery, reply).await?; }
                }
                frame = timeout(Duration::from_secs(45), self.read()) => match frame {
                    Ok(frame) => { frame?; }
                    Err(_) => {
                        timeout(WAIT, self.socket.send(Message::Ping(Default::default()))).await.map_err(|_| TIMEOUT)?.map_err(|_| OFFLINE)?;
                        timeout(WAIT, self.read()).await.map_err(|_| TIMEOUT)??;
                    }
                }
            }
        }
    }
}

async fn download_limited(url: &str, max: usize) -> Result<Vec<u8>> {
    timeout(WAIT, bo_capabilities::public_media(url, max))
        .await
        .map_err(|_| "媒体下载超时")?
        .map_err(|_| "媒体地址或下载结果无效")
}

#[tokio::test]
async fn attachments_require_public_https() {
    for url in [
        "https://127.0.0.1/a",
        "https://[::1]/b",
        "http://example.org/c",
        "https://example.org/#fragment",
    ] {
        assert!(download_limited(url, IMAGE_LIMIT).await.is_err());
    }
}

async fn attachment_bytes(response: &Value, max: usize) -> Result<Vec<u8>> {
    const INVALID: &str = "媒体回执无效";
    if response["status"] != "ok" || response["retcode"] != 0 {
        return Err(INVALID);
    }
    let data = &response["data"];
    let file = data["file"].as_str().unwrap_or_default();
    let url = data["url"].as_str().unwrap_or_default();
    let bytes = if let Some(encoded) = data["base64"]
        .as_str()
        .filter(|value| !value.is_empty())
        .or_else(|| file.strip_prefix("base64://"))
    {
        if encoded.len() > max.div_ceil(3) * 4 {
            return Err(INVALID);
        }
        base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .map_err(|_| INVALID)?
    } else {
        // Local paths belong to the OneBot process. Never interpret them here.
        let url = [url, file]
            .into_iter()
            .find(|value| value.starts_with("https://"))
            .ok_or(INVALID)?;
        download_limited(url, max).await?
    };
    if bytes.is_empty() || bytes.len() > max {
        return Err(INVALID);
    }
    Ok(bytes)
}

async fn record_bytes(response: &Value) -> Result<Vec<u8>> {
    let bytes = attachment_bytes(response, AUDIO_LIMIT).await?;
    // The transcriber labels this upload as WAV. Some endpoints ignore out_format.
    if !bytes.starts_with(b"RIFF") || bytes.get(8..12) != Some(b"WAVE") {
        return Err("语音未转换为 WAV");
    }
    Ok(bytes)
}

#[tokio::test]
async fn attachment_receipts_reject_invalid_payloads() {
    let receipt = |data| json!({"status":"ok","retcode":0,"data":data});
    for data in [
        json!({"base64":"!"}),
        json!({"file":"base64://"}),
        json!({"base64":"YWJjZA=="}), // Encoded length exceeds the budget.
        json!({"base64":"YWJj"}),     // Encoded length fits, decoded length does not.
        json!({"file":"C:/private/image.png","url":"file:///C:/private/image.png"}),
        json!({"file":"data/image.png","url":"https://127.0.0.1/image.png"}),
    ] {
        assert!(attachment_bytes(&receipt(data), 2).await.is_err());
    }
    for (status, retcode) in [("failed", 0), ("ok", 100)] {
        let failed = json!({"status":status,"retcode":retcode,"data":{"base64":"YQ=="}});
        assert!(attachment_bytes(&failed, 2).await.is_err());
    }
    assert_eq!(
        attachment_bytes(&receipt(json!({"file":"base64://YWI="})), 2).await,
        Ok(b"ab".to_vec())
    );
    assert!(
        record_bytes(&receipt(json!({"base64":"T2dnUw=="})))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn napcat_media_reaches_callbacks_after_an_invalid_attachment() {
    use base64::engine::general_purpose::STANDARD;
    use tokio_tungstenite::accept_async;

    const WAV: &[u8] = b"RIFF\x26\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data\x02\0\0\0\0\0";
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (processed, received) = std::sync::mpsc::channel();
    let received = std::sync::Mutex::new(received);
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = accept_async(stream).await.unwrap();
        for (action, file, data) in [
            ("get_record", "bad-record", json!({"base64":"T2dnUw=="})),
            (
                "get_record",
                "wav-record",
                json!({"file":"C:/NapCat/record.wav","url":"C:/NapCat/record.wav","base64":STANDARD.encode(WAV)}),
            ),
            (
                "get_image",
                "bad-image",
                json!({"file":"C:/NapCat/image.png"}),
            ),
            (
                "get_image",
                "png-image",
                json!({"file":"C:/NapCat/image.png","base64":png}),
            ),
        ] {
            let message = socket.next().await.unwrap().unwrap();
            let request: Value = serde_json::from_str(message.to_text().unwrap()).unwrap();
            assert_eq!(request["action"], action);
            assert_eq!(request["params"]["file"], file);
            if action == "get_record" {
                assert_eq!(request["params"]["out_format"], "wav");
            }
            let response = json!({"status":"ok","retcode":0,"echo":request["echo"],"data":data});
            socket
                .send(Message::text(response.to_string()))
                .await
                .unwrap();
            if file == "wav-record" {
                socket
                    .send(Message::text(
                        json!({
                            "post_type":"message","message_type":"private","self_id":1,
                            "user_id":2,"message_id":9,"message":"转写期间发来的消息"
                        })
                        .to_string(),
                    ))
                    .await
                    .unwrap();
                socket.send(Message::Ping(vec![9].into())).await.unwrap();
                let pong = timeout(Duration::from_secs(5), socket.next())
                    .await
                    .unwrap();
                assert_eq!(pong.unwrap().unwrap(), Message::Pong(vec![9].into()));
                processed.send(()).unwrap();
            }
        }
    });
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    bo_storage::initialize(root).unwrap();
    let legacy = Connection::open_in_memory().unwrap();
    legacy
        .execute_batch("CREATE TABLE seen(digest BLOB NOT NULL UNIQUE)")
        .unwrap();
    let cfg = Config::parse(&json!({
        "mode":"forward","wsUrl":format!("ws://{address}"),"accessToken":"test","allowedUsers":[2]
    }))
    .unwrap();
    let socket = connect(&cfg, None).await.unwrap();
    let state = Shared::default();
    let mut cooldown = GroupCooldown::default();
    let mut link = Link {
        root,
        legacy: &legacy,
        socket,
        cfg: &cfg,
        state: &state,
        queue: Inbox::default(),
        sequence: 0,
        bot: 1,
        cooldown: &mut cooldown,
        transcriber: Some(Arc::new(move |_, bytes| {
            assert_eq!(bytes, WAV);
            received
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(6))
                .unwrap();
            Ok("收到语音".to_owned())
        })),
        image_importer: Some(Arc::new(move |_, bytes| {
            assert_eq!(STANDARD.encode(bytes), png);
            Ok("imported-image".to_owned())
        })),
    };
    let mut event = Incoming {
        sender: 2,
        peer: Peer::Private(2),
        source: "onebot:1:private:2".to_owned(),
        message_id: 1,
        text: String::new(),
        mentioned: false,
        records: vec!["bad-record".to_owned(), "wav-record".to_owned()],
        images: vec!["bad-image".to_owned(), "png-image".to_owned()],
    };
    link.transcribe_records(root, &mut event).await.unwrap();
    assert_eq!(link.queue.next(Instant::now()).0.unwrap()[0].message_id, 9);
    link.import_images(root, &mut event).await.unwrap();
    assert!(event.text.contains("[语音未识别]"));
    assert!(event.text.contains("[语音转写] 收到语音"));
    assert!(event.text.contains("[图片未识别]"));
    assert_eq!(event.images, ["imported-image"]);
    server.await.unwrap();
}

// Only a definite protocol refusal may become delivery_failure (and be retried).
// Ambiguous responses stay uncertain so a delivery is never blindly resent.
fn uncertain_response(response: &Value) -> bool {
    let wording = ["wording", "message", "msg"]
        .iter()
        .filter_map(|&key| response[key].as_str())
        .collect::<String>()
        .to_ascii_lowercase();
    [
        "unknown",
        "uncertain",
        "timeout",
        "timed out",
        "try again",
        "temporary",
        "未知",
        "不确定",
        "超时",
        "稍后",
        "重试",
        "繁忙",
        "异常",
    ]
    .iter()
    .any(|term| wording.contains(term))
        || matches!(response["retcode"].as_i64(), Some(-1 | -999 | 10001))
}

fn voice_rejected(response: &Value) -> bool {
    ["wording", "message", "msg"]
        .iter()
        .filter_map(|&key| response[key].as_str())
        .any(|reason| {
            let reason = reason.to_ascii_lowercase();
            ["record", "voice", "audio", "语音", "音频"]
                .iter()
                .any(|s| reason.contains(s))
                && [
                    "unsupported",
                    "not supported",
                    "reject",
                    "denied",
                    "不支持",
                    "拒绝",
                    "禁止",
                ]
                .iter()
                .any(|s| reason.contains(s))
        })
}

pub(crate) async fn serve(
    root: PathBuf,
    cfg: Config,
    handler: Arc<Handler>,
    transcriber: Option<Arc<crate::Transcriber>>,
    image_importer: Option<Arc<crate::ImageImporter>>,
    state: Shared,
    mut retry: mpsc::Receiver<u64>,
) -> &'static str {
    let Ok(db) = Connection::open(root.join("onebot-seen.sqlite3")) else {
        return STORE;
    };
    if db.busy_timeout(Duration::from_millis(100)).is_err()
        || db
            .execute_batch("CREATE TABLE IF NOT EXISTS seen(digest BLOB NOT NULL UNIQUE)")
            .is_err()
    {
        return STORE;
    }
    let listener = if cfg.url.is_none() {
        match TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, cfg.port)).await {
            Ok(socket) => Some(socket),
            Err(_) => return "本机监听失败，请检查端口占用",
        }
    } else {
        None
    };
    let mut cooldown = GroupCooldown::default();
    let mut delay = 1;
    loop {
        let error = match connect(&cfg, listener.as_ref()).await {
            Ok(socket) => {
                let mut link = Link {
                    root: &root,
                    legacy: &db,
                    socket,
                    cfg: &cfg,
                    state: &state,
                    sequence: 0,
                    queue: Inbox::default(),
                    transcriber: transcriber.clone(),
                    image_importer: image_importer.clone(),
                    bot: 0,
                    cooldown: &mut cooldown,
                };
                match link.login().await {
                    Err(e) => e,
                    Ok(()) => {
                        delay = 1;
                        link.session(&root, &db, &handler, &mut retry)
                            .await
                            .err()
                            .unwrap_or(OFFLINE)
                    }
                }
            }
            Err(e) => e,
        };
        {
            let mut s = lock(&state);
            s.bot = None;
            s.error = error;
        }
        if error == STORE {
            return STORE;
        }
        if listener.is_none() {
            sleep(Duration::from_secs(delay)).await;
            delay = (delay * 2).min(30);
        }
    }
}
