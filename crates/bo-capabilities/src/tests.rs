use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use image::{ImageFormat, RgbImage};
use std::{
    io::{BufRead, BufReader, Cursor, Read, Write},
    net::TcpListener,
    thread,
    time::Duration,
};
use tempfile::tempdir;

fn sample(width: u32, format: ImageFormat) -> Vec<u8> {
    let mut encoded = Cursor::new(Vec::new());
    RgbImage::new(width, 2)
        .write_to(&mut encoded, format)
        .unwrap();
    encoded.into_inner()
}
fn pcm() -> net::Payload {
    net::Payload {
        bytes: vec![0; 480],
        mime: "audio/pcm".into(),
        truncated: false,
    }
}

#[test]
fn gif_is_preserved_for_stickers_and_only_first_frame_reaches_vision() {
    use image::{Frame, Rgba, RgbaImage, codecs::gif::GifEncoder};

    let frames = |count| {
        let mut bytes = Vec::new();
        {
            let mut gif = GifEncoder::new(&mut bytes);
            for index in 0..count {
                let pixel = if index == 0 {
                    [255, 0, 0, 255]
                } else {
                    [0, 0, 255, 255]
                };
                gif.encode_frame(Frame::new(RgbaImage::from_pixel(2, 2, Rgba(pixel))))
                    .unwrap();
            }
        }
        bytes
    };
    let dir = tempdir().unwrap();
    let gif = frames(2);
    let saved = store::save_image(dir.path(), Some("onebot"), &gif, "image/gif").unwrap();
    let id = saved["id"].as_str().unwrap().to_owned();
    assert!(id.ends_with(".gif"));
    assert_eq!(store::sticker_bytes(dir.path(), &id).unwrap(), gif);
    let parts = image_parts(dir.path(), &[id]).unwrap();
    let data = parts[0]["image_url"]["url"].as_str().unwrap();
    let (prefix, encoded) = data.split_once(',').unwrap();
    assert_eq!(prefix, "data:image/png;base64");
    let png = STANDARD.decode(encoded).unwrap();
    assert_eq!(
        image::load_from_memory(&png)
            .unwrap()
            .into_rgba8()
            .get_pixel(0, 0)
            .0,
        [255, 0, 0, 255]
    );
    assert!(store::save_image(dir.path(), Some("onebot"), &gif[..gif.len() - 1], "").is_err());
    assert!(
        store::save_image(dir.path(), Some("onebot"), &frames(301), "")
            .unwrap_err()
            .contains("GIF 帧数")
    );
}

#[test]
fn validate_types_sizes_and_reference_only_history() {
    let home = tempdir().unwrap();
    let dir = home.path();
    for (format, mime) in [
        (ImageFormat::Png, "image/png"),
        (ImageFormat::Jpeg, "image/jpeg"),
        (ImageFormat::WebP, "image/webp"),
    ] {
        let bytes = sample(3, format);
        let saved = store::save_image(dir, Some("session"), &bytes, mime).unwrap();
        let id = saved["id"].as_str().unwrap().to_owned();
        assert_eq!(saved["marker"], format!("[[img:{id}]]"));
        assert!(!saved.to_string().contains("base64"));
        assert_eq!(store::validated_mime(&id, &bytes).unwrap(), mime);
        assert!(store::validated_mime("media/uploads/../fake.png", &bytes).is_err());
        assert!(store::validated_mime("media/tts/voice/say-bad.wav", &bytes).is_err());
        let parts = image_parts(dir, &[id]).unwrap();
        assert_eq!(
            parts[0]["image_url"]["url"],
            format!("data:{mime};base64,{}", STANDARD.encode(bytes))
        );
    }
    let mut png = sample(2, ImageFormat::Png);
    assert!(store::save_image(dir, None, &png, "image/jpeg").is_err());
    assert!(store::save_image(dir, None, &png[..16], "image/png").is_err());
    assert!(store::save_image(dir, None, &sample(8193, ImageFormat::Png), "").is_err());
    assert!(store::save_image(dir, Some(".."), &png, "").is_err());
    png.resize(IMAGE + 1, 0);
    assert!(store::save_image(dir, None, &png, "").is_err());
    png.truncate(IMAGE);
    let saved = store::save_image(dir, None, &png, "").unwrap();
    let id = saved["id"].as_str().unwrap().to_owned();
    assert!(
        image_parts(dir, &vec![id.clone(); 5])
            .unwrap_err()
            .contains("合计")
    );
    assert!(image_parts(dir, &vec![id; 17]).is_err());
    for bad in [
        "../test.png",
        "media/uploads/../x.png",
        "media/uploads/a/..\\b.png",
        "media/uploads/a/b.png:stream",
        "/media/tts/voice/a.wav",
    ] {
        assert!(store::open(dir, bad).is_err());
    }
}
#[cfg(unix)]
#[test]
fn linked_dir_is_not_a_media_root() {
    let home = tempdir().unwrap();
    let outside = tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), home.path().join("media")).unwrap();
    assert!(store::save_image(home.path(), Some("s"), &sample(2, ImageFormat::Png), "").is_err());
    assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn gallery_survives_reopen_with_both_image_encodings_and_audio() {
    let home = tempdir().unwrap();
    let dir = home.path();
    let png = sample(3, ImageFormat::Png);
    let inline = json!({"data":[{"b64_json":STANDARD.encode(&png)}]});
    let first = picture(dir, inline, |_| async {
        panic!("base64 must not trigger a request")
    })
    .await
    .unwrap();
    let remote = json!({"data":[{"url":"https://example.test/out.png"}]});
    let second = picture(dir, remote, |url| async move {
        assert_eq!(url, "https://example.test/out.png");
        Ok(net::Payload {
            mime: "image/png".into(),
            bytes: png,
            truncated: false,
        })
    })
    .await
    .unwrap();
    let wav = audio(pcm()).unwrap();
    let third = store::save_audio(dir, &wav).unwrap();
    assert!(image_parts(dir, &[third["id"].as_str().unwrap().into()]).is_err());
    let reopened = dir.canonicalize().unwrap();
    let gallery = command(&reopened, &json!({"op":"media_list"}), None, "")
        .await
        .unwrap();
    assert_eq!(gallery["total"], 3);
    for saved in [first, second, third] {
        let opened = command(
            &reopened,
            &json!({"op":"media_open","id":saved["id"]}),
            None,
            "",
        )
        .await
        .unwrap();
        assert_eq!(opened["bytes"], saved["bytes"]);
    }
}

// A one-shot local model. Public image and web downloads never use this endpoint.
fn model(
    status: u16,
    mime: &'static str,
    response: Vec<u8>,
) -> (Endpoint, thread::JoinHandle<(String, Value)>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let ep = Endpoint {
        base_url: format!("http://{}", listener.local_addr().unwrap()),
        key: b"synthetic-test-only".to_vec(),
        timeout_seconds: 5,
    };
    let worker = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut reader = BufReader::new(&socket);
        let mut route = String::new();
        reader.read_line(&mut route).unwrap();
        let mut len = 0;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if line.trim().is_empty() {
                break;
            }
            if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                len = n.trim().parse().unwrap();
            }
        }
        let mut body = vec![0; len];
        reader.read_exact(&mut body).unwrap();
        let request = if route.contains("/audio/transcriptions ") {
            Value::String(String::from_utf8_lossy(&body).into_owned())
        } else {
            serde_json::from_slice(&body).unwrap()
        };
        write!(socket,"HTTP/1.1 {status} Test\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",response.len()).unwrap();
        socket.write_all(&response).unwrap();
        (route, request)
    });
    (ep, worker)
}
#[tokio::test]
async fn onebot_audio_keeps_the_container_and_rejects_unknown_bytes() {
    let temp = tempdir().unwrap();
    for (prefix, ext, mime) in [("ID3", "mp3", "audio/mpeg"), ("OggS", "ogg", "audio/ogg")] {
        let (ep, mock) = model(200, "application/json", br#"{"text":"test"}"#.to_vec());
        let sample = format!("{prefix}{}", "x".repeat(40 - prefix.len()));
        let mut req = json!({"op":"media_stt","purpose":"stt","encoded_audio":true,"data":STANDARD.encode([0;40])});
        let error = command(temp.path(), &req, Some(&ep), "mock")
            .await
            .unwrap_err();
        assert!(error.contains("音频格式"));
        req["data"] = json!(STANDARD.encode(&sample));
        command(temp.path(), &req, Some(&ep), "mock").await.unwrap();
        let (_, body) = mock.join().unwrap();
        let parts = body.as_str().unwrap();
        assert!(parts.contains(&format!("filename=\"audio.{ext}\"")));
        assert!(parts.contains(mime));
        assert!(parts.contains(&format!("\r\n\r\n{sample}\r\n")));
    }
}

#[tokio::test]
async fn capture_uses_wav_and_ephemeral_jpeg() {
    let temp = tempdir().unwrap();
    let (mut ep, mock) = model(200, "application/json", br#"{"text":" test "}"#.to_vec());
    ep.base_url.push_str("/v1/audio/transcriptions/");
    let mut req = json!({"op":"media_stt","purpose":"stt","language":"zh-Hans","data":STANDARD.encode([0;640])});
    assert_eq!(
        command(temp.path(), &req, Some(&ep), "whisper-test")
            .await
            .unwrap()["text"],
        "test"
    );
    let (route, body) = mock.join().unwrap();
    assert!(route.starts_with("POST /v1/audio/transcriptions "));
    let parts = body.as_str().unwrap();
    for part in [
        "filename=\"audio.wav\"",
        "audio/wav",
        "RIFF",
        "WAVEfmt ",
        "name=\"language\"\r\n\r\nzh",
        "name=\"model\"\r\n\r\nwhisper-test",
    ] {
        assert!(parts.contains(part), "{part}");
    }
    req["data"] = json!(STANDARD.encode([0; 3]));
    assert!(
        command(temp.path(), &req, Some(&ep), "whisper-test")
            .await
            .unwrap_err()
            .contains("采样")
    );
    let (ep, mock) = model(
        200,
        "application/json",
        br#"{"choices":[{"message":{"content":"done"}}]}"#.to_vec(),
    );
    let req = json!({"op":"media_screen","purpose":"vision","data":STANDARD.encode(sample(8,ImageFormat::Jpeg))});
    assert_eq!(
        command(temp.path(), &req, Some(&ep), "vision")
            .await
            .unwrap()["text"],
        "done"
    );
    let (_, body) = mock.join().unwrap();
    assert!(
        body["messages"][0]["content"][1]["image_url"]["url"]
            .as_str()
            .unwrap()
            .starts_with("data:image/jpeg;base64,")
    );
    assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), 0);
}
#[tokio::test]
async fn speech_vision_drawing_and_sanitized_failure() {
    let temp = tempdir().unwrap();
    let dir = temp.path();
    let speech = json!({"op":"media_tts","purpose":"tts","text":"你好","voice":"alice"});
    let (ep, mock) = model(200, "audio/wav", audio(pcm()).unwrap());
    let result = command(dir, &speech, Some(&ep), "test-model")
        .await
        .unwrap();
    let (route, body) = mock.join().unwrap();
    assert!(route.starts_with("POST /v1/audio/speech "));
    assert_eq!(body["voice"], "alice");
    assert_eq!(body["model"], "test-model");
    assert!(
        result["marker"]
            .as_str()
            .unwrap()
            .starts_with("[[voice:media/tts/voice/")
    );
    let data = json!({"data":[{"url":format!("data:image/png;base64,{}",STANDARD.encode(sample(2,ImageFormat::Png)))}]});
    let (ep, mock) = model(200, "application/json", data.to_string().into_bytes());
    let draw = json!({"op":"media_image","purpose":"image","text":"海浪"});
    let result = command(dir, &draw, Some(&ep), "painter").await.unwrap();
    assert!(
        mock.join()
            .unwrap()
            .0
            .starts_with("POST /v1/images/generations ")
    );
    let response = json!({"choices":[{"message":{"content":"海浪"}}]});
    let (ep, mock) = model(200, "application/json", response.to_string().into_bytes());
    let vision = json!({"op":"media_vision","purpose":"vision","id":result["id"]});
    assert_eq!(
        command(dir, &vision, Some(&ep), "vision").await.unwrap()["text"],
        "海浪"
    );
    let (route, body) = mock.join().unwrap();
    assert!(route.starts_with("POST /v1/chat/completions "));
    assert_eq!(body["messages"][0]["content"][1]["type"], "image_url");
    let (ep, mock) = model(401, "text/plain", b"synthetic-test-only".to_vec());
    let err = command(dir, &speech, Some(&ep), "model").await.unwrap_err();
    mock.join().unwrap();
    assert!(err.contains("401") && !err.contains("synthetic-test-only"));
}
