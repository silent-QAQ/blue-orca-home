//! Desktop credential vault. Only the salt and a sealed check value are stored here.
use aes_gcm::{
    Aes256Gcm, KeyInit, Nonce,
    aead::{Aead, Payload},
};
use argon2::{Algorithm, Argon2, Params, Version};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    path::Path,
};
use zeroize::Zeroizing;

pub type Failure = &'static str;
const CHECK: &[u8] = b"bo-desktop-vault-v1";
const UNAVAILABLE: Failure = "无法打开本机密钥库，请检查数据目录";
const RANDOM: Failure = "系统随机数不可用";

pub fn token() -> Result<String, Failure> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| RANDOM)?;
    use std::fmt::Write as _;
    let mut value = String::with_capacity(64);
    for byte in bytes {
        write!(&mut value, "{byte:02x}").map_err(|_| RANDOM)?;
    }
    Ok(value)
}

pub struct Vault(Zeroizing<[u8; 32]>, pub(super) bool);

impl Vault {
    /// Only a locally provisioned v1 vault may be used by the LAN endpoint.
    /// The verifier itself is authenticated at login with the user's password.
    pub fn provisioned(dir: &Path) -> bool {
        let path = dir.join("desktop.vault");
        let expected = 16 + 1 + 12 + CHECK.len() + 16; // salt, version, nonce, sealed check, tag
        if !path
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() == expected as u64)
        {
            return false;
        }
        let mut header = [0u8; 17];
        File::open(path)
            .and_then(|mut f| f.read_exact(&mut header))
            .is_ok()
            && header[16] == 1
    }

    pub fn unlock(dir: &Path, password: Zeroizing<String>, create: bool) -> Result<Self, Failure> {
        use bo_session::Platform;
        if password.trim().chars().count() < 8 || password.len() > 512 {
            return Err("口令至少需要 8 个字符，最多 512 字节");
        }
        let path = dir.join("desktop.vault");
        let mut salt = [0u8; 16];
        let mut check = Vec::new();
        if create {
            getrandom::fill(&mut salt).map_err(|_| RANDOM)?;
        } else {
            let mut file = File::open(&path).map_err(|_| UNAVAILABLE)?;
            file.read_exact(&mut salt).map_err(|_| UNAVAILABLE)?;
            file.take(128)
                .read_to_end(&mut check)
                .map_err(|_| UNAVAILABLE)?;
        }
        // v1 uses fixed Argon2id parameters (19 MiB, 2 passes, one lane).
        let params = Params::new(19 * 1024, 2, 1, Some(32)).map_err(|_| UNAVAILABLE)?;
        let mut key = Zeroizing::new([0u8; 32]);
        Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
            .hash_password_into(password.as_bytes(), &salt, &mut *key)
            .map_err(|_| UNAVAILABLE)?;
        let vault = Self(key, false);
        if create {
            let verifier = vault.seal(CHECK, CHECK)?;
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options
                .open(path)
                .map_err(|_| "密钥库已存在或不可写，请刷新后重试")?;
            file.write_all(&salt)
                .and_then(|_| file.write_all(&verifier))
                .and_then(|_| file.sync_all())
                .map_err(|_| UNAVAILABLE)?;
        } else if vault.decrypt(CHECK.to_vec(), check).as_deref() != Some(CHECK) {
            return Err("口令错误或本机密钥库已损坏");
        }
        Ok(vault)
    }

    pub fn seal(&self, aad: &[u8], msg: &[u8]) -> Result<Vec<u8>, Failure> {
        if !(1..=4096).contains(&msg.len()) {
            return Err("密钥长度应在 1 到 4096 字节之间");
        }
        let mut nonce = [0u8; 12];
        getrandom::fill(&mut nonce).map_err(|_| RANDOM)?;
        let cipher = Aes256Gcm::new_from_slice(&*self.0).map_err(|_| UNAVAILABLE)?;
        let encrypted = cipher
            .encrypt(&Nonce::from(nonce), Payload { msg, aad })
            .map_err(|_| UNAVAILABLE)?;
        let mut out = vec![1];
        out.extend(nonce);
        out.extend(encrypted);
        Ok(out)
    }
}

impl bo_session::Platform for Vault {
    fn linux_request(&self, request: String) -> Option<String> {
        if !self.1 {
            return None;
        }
        crate::local_tools::request(request)
    }

    fn seal(&self, context: Vec<u8>, plaintext: Vec<u8>) -> Option<Vec<u8>> {
        Vault::seal(self, &context, &plaintext).ok()
    }

    fn decrypt(&self, context: Vec<u8>, envelope: Vec<u8>) -> Option<Vec<u8>> {
        if !(30..=4125).contains(&envelope.len()) || envelope[0] != 1 {
            return None;
        }
        let nonce: [u8; 12] = envelope[1..13].try_into().ok()?;
        Aes256Gcm::new_from_slice(&*self.0)
            .ok()?
            .decrypt(
                &Nonce::from(nonce),
                Payload {
                    msg: &envelope[13..],
                    aad: &context,
                },
            )
            .ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bo_session::Platform;

    #[test]
    fn credentials_are_bound_to_connection_and_authenticated() {
        let vault = Vault(Zeroizing::new([7; 32]), false);
        let context = b"bo-provider-v1\0test\0openai-compatible\0https://example.invalid/v1";
        let mut data = vault.seal(context, b"synthetic").unwrap();
        assert_eq!(data.len(), 38);
        assert_eq!(
            vault.decrypt(context.to_vec(), data.clone()),
            Some(b"synthetic".to_vec())
        );
        assert_eq!(vault.decrypt(b"other".to_vec(), data.clone()), None);
        data[20] ^= 1;
        assert_eq!(vault.decrypt(context.to_vec(), data), None);
        assert_eq!(vault.decrypt(context.to_vec(), vec![]), None);
    }
}
