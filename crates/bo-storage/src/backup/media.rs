use super::*;
use std::{collections::BTreeSet, io::Write};

pub(super) const MAX_FILES: usize = 8192;
const UPLOAD: &str = "media/uploads";
const VOICE: &str = "media/tts/voice";
const GENERATED: &str = "media/imagegen/images";

fn token(s: &str) -> bool {
    component(s) && s.len() <= 80 && !s.contains('.')
}

pub(super) fn limit(id: &str) -> Result<u64> {
    let (folder, file) = id.rsplit_once('/').ok_or(Error::Media)?;
    let (stem, ext) = file.rsplit_once('.').ok_or(Error::Media)?;
    if !token(stem) {
        return Err(Error::Media);
    }
    if folder == VOICE && matches!(ext, "wav" | "mp3" | "ogg") {
        return Ok(12 * 1024 * 1024);
    }
    if (folder == GENERATED || folder.strip_prefix("media/uploads/").is_some_and(token))
        && matches!(ext, "png" | "jpg" | "jpeg" | "webp" | "gif")
    {
        return Ok(4 * 1024 * 1024);
    }
    Err(Error::Media)
}

// Actual image decoding remains in the platform's bounded media reader.
pub(super) fn validate(id: &str, b: &[u8]) -> Result<()> {
    if b.len() as u64 > limit(id)? {
        return Err(Limit);
    }
    let valid = match id.rsplit('.').next().ok_or(Error::Media)? {
        "png" => {
            b.starts_with(b"\x89PNG\r\n\x1a\n")
                && b.get(12..16) == Some(b"IHDR")
                && b.ends_with(b"IEND\xaeB`\x82")
        }
        "jpg" | "jpeg" => b.starts_with(b"\xff\xd8\xff") && b.ends_with(b"\xff\xd9"),
        "webp" => b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP") && b.len() >= 20,
        "gif" => {
            (b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a"))
                && b.len() >= 14
                && b.ends_with(b";")
        }
        "wav" => {
            b.starts_with(b"RIFF")
                && b.get(8..12) == Some(b"WAVE")
                && b.len() > 44
                && b.windows(4).any(|w| w == b"data")
        }
        "mp3" => {
            b.len() > 12
                && (b.starts_with(b"ID3") || (b[0] == 255 && b[1] & 0xe0 == 0xe0 && b[1] & 6 != 0))
        }
        "ogg" => b.starts_with(b"OggS") && b.len() > 27,
        _ => false,
    };
    if valid { Ok(()) } else { Err(Error::Media) }
}

pub(super) fn files(dir: &Path) -> Result<BTreeSet<String>> {
    let mut files = BTreeSet::new();
    let mut folders = vec![UPLOAD.to_owned(), VOICE.to_owned(), GENERATED.to_owned()];
    while let Some(folder) = folders.pop() {
        let path = match checked(dir, &folder, false) {
            Err(Error::File(e)) if e.kind() == io::ErrorKind::NotFound => continue,
            p => p?,
        };
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let id = format!("{folder}/{name}");
            let ty = entry.file_type()?;
            if ty.is_dir() && folder == UPLOAD && token(&name) {
                folders.push(id);
            } else if ty.is_file() && limit(&id).is_ok() {
                files.insert(id);
            }
            if files.len() > MAX_FILES || folders.len() > MAX_FILES {
                return Err(Limit);
            }
        }
    }
    Ok(files)
}

pub(super) fn markers(
    text: &str,
    mut handle: impl FnMut(bool, &str) -> Result<String>,
) -> Result<String> {
    let mut tail = text;
    let mut result = String::new();
    while let Some((plain, rest)) = tail.split_once("[[") {
        result.push_str(plain);
        let voice = rest.starts_with("voice:");
        if !voice && !rest.starts_with("img:") {
            result.push_str("[[");
            tail = rest;
            continue;
        }
        let (id, after) = rest[if voice { 6 } else { 4 }..]
            .split_once("]]")
            .ok_or(Error::Media)?;
        if id.len() > 255 || id.contains('[') {
            return Err(Error::Media);
        }
        result.push_str(&handle(voice, id)?);
        tail = after;
    }
    result.push_str(tail);
    Ok(result)
}

pub(super) fn check_markers(text: &str, files: &BTreeSet<String>) -> Result<()> {
    markers(text, |voice, id| {
        limit(id)?;
        if voice != id.starts_with("media/tts/voice/") || !files.contains(id) {
            return Err(Error::Media);
        }
        Ok(String::new())
    })?;
    Ok(())
}

// Media is immutable. Reuse an identical file but never replace an existing one.
// A failed write/transaction removes only files this operation created.
#[derive(Default)]
pub(super) struct Additions(Vec<PathBuf>);
impl Additions {
    pub(super) fn install(&mut self, dir: &Path, id: &str, bytes: &[u8]) -> Result<()> {
        validate(id, bytes)?;
        let path = checked(dir, id, true)?;
        if path.try_exists()? {
            if read_limited(dir, id, limit(id)?)? == bytes {
                return Ok(());
            }
            return Err(Error::Media);
        }
        if self.0.len() >= MAX_FILES {
            return Err(Limit);
        }
        // Publish a complete file atomically, without replacing a concurrent writer.
        let (staging, mut file) = Pending::open(dir, "backup-media.part")?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::hard_link(&staging.0, &path)?;
        self.0.push(path);
        Ok(())
    }
    pub(super) fn commit(&mut self) {
        self.0.clear();
    }
}
impl Drop for Additions {
    fn drop(&mut self) {
        for path in &self.0 {
            let _ = fs::remove_file(path);
        }
    }
}
