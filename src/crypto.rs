use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use aws_lc_rs::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
use aws_lc_rs::digest::{digest, SHA256};
use aws_lc_rs::pbkdf2::{derive, PBKDF2_HMAC_SHA256};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;

use crate::error::{ApiError, AppResult};
use crate::hex;

const PBKDF2_ITERS: u32 = 600_000;

/// Shown when KOREOGRAF_SECRET_KEY is set but not a valid key. The value
/// itself never appears in the message.
const INVALID_ENV_KEY: &str = "KOREOGRAF_SECRET_KEY is set but is not a valid key. It must be exactly 64 hex characters. Leave it empty to use data/secret.key.";

/// Shown when `data/secret.key` exists but is not a valid key. The file
/// content never appears in the message.
const INVALID_DISK_KEY: &str = "data/secret.key exists but is not a valid key. Startup does not replace it. Restore the original key from a backup.";

/// Shown when the key file is missing and the database already stores
/// ciphertext. Creating a new key would make those values unreadable.
const MISSING_KEY_WITH_SECRETS: &str = "data/secret.key is missing and the database already holds encrypted values. Startup does not create a new key. Restore secret.key from a backup.";

pub struct Cipher {
    key: [u8; 32],
}

impl Cipher {
    pub fn encrypt(&self, plain: &str) -> AppResult<String> {
        let key = LessSafeKey::new(
            UnboundKey::new(&AES_256_GCM, &self.key)
                .map_err(|_| ApiError::Internal("key is invalid".into()))?,
        );
        let mut nonce_bytes = [0u8; 12];
        rand::fill(&mut nonce_bytes);
        let mut packed = nonce_bytes.to_vec();
        let mut in_out = plain.as_bytes().to_vec();
        key.seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce_bytes),
            Aad::empty(),
            &mut in_out,
        )
        .map_err(|_| ApiError::Internal("encryption failed".into()))?;
        packed.extend_from_slice(&in_out);
        Ok(B64.encode(packed))
    }

    pub fn decrypt(&self, packed: &str) -> AppResult<String> {
        let bytes = B64
            .decode(packed.trim())
            .map_err(|_| ApiError::Internal("secret is not a valid record".into()))?;
        if bytes.len() < 13 {
            return Err(ApiError::Internal("secret is too short".into()));
        }
        let (nonce_bytes, ct) = bytes.split_at(12);
        let key = LessSafeKey::new(
            UnboundKey::new(&AES_256_GCM, &self.key)
                .map_err(|_| ApiError::Internal("key is invalid".into()))?,
        );
        let nonce = Nonce::try_assume_unique_for_key(nonce_bytes)
            .map_err(|_| ApiError::Internal("secret cannot be read".into()))?;
        let mut in_out = ct.to_vec();
        let plain = key
            .open_in_place(nonce, Aad::empty(), &mut in_out)
            .map_err(|_| ApiError::Internal("secret cannot be read".into()))?;
        String::from_utf8(plain.to_vec())
            .map_err(|_| ApiError::Internal("secret is not text".into()))
    }
}

pub(crate) fn parse_key(raw: &[u8]) -> AppResult<[u8; 32]> {
    decode_key(raw).map_err(|_| ApiError::bad("the_key_in_the_backup_is_invalid"))
}

pub(crate) fn install_key(data_dir: &Path, raw: &[u8]) -> AppResult<Cipher> {
    let key = parse_key(raw)?;
    write_key(&data_dir.join("secret.key"), &key)?;
    Ok(Cipher { key })
}

const STAGED_KEY: &str = "secret.key.next";

pub(crate) fn staged_key_path(data_dir: &Path) -> std::path::PathBuf {
    data_dir.join(STAGED_KEY)
}

/// Writes `raw` beside `secret.key` so a restore can replace the database
/// before the live key file moves.
pub(crate) fn stage_key(data_dir: &Path, raw: &[u8]) -> AppResult<std::path::PathBuf> {
    let key = parse_key(raw)?;
    let path = staged_key_path(data_dir);
    write_key(&path, &key)?;
    Ok(path)
}

pub(crate) fn commit_staged_key(data_dir: &Path, staged: &Path) -> AppResult<()> {
    fs::rename(staged, data_dir.join("secret.key"))
        .map_err(|e| ApiError::Internal(format!("secret.key: {e}")))
}

pub(crate) fn cipher_from_raw(raw: &[u8]) -> AppResult<Cipher> {
    Ok(Cipher {
        key: parse_key(raw)?,
    })
}

/// Load the cipher for process start. `database_holds_secrets` is true when
/// the open database already stores ciphertext, so a missing key must not
/// be replaced with a new one.
pub fn load_cipher(data_dir: &Path, database_holds_secrets: bool) -> AppResult<Cipher> {
    let env = std::env::var("KOREOGRAF_SECRET_KEY").ok();
    load_cipher_with(data_dir, env.as_deref(), database_holds_secrets)
}

/// `load_cipher` with the value of `KOREOGRAF_SECRET_KEY` passed in. A set
/// value that is not a valid key fails instead of falling back to another
/// key, so data never lands under a key the operator did not choose. An
/// empty value still means unset. A present file that is not a valid key
/// fails and is left unchanged.
fn load_cipher_with(
    data_dir: &Path,
    env_key: Option<&str>,
    database_holds_secrets: bool,
) -> AppResult<Cipher> {
    fs::create_dir_all(data_dir).map_err(|e| ApiError::Internal(e.to_string()))?;
    let path = data_dir.join("secret.key");
    let env = env_key.map(str::trim).filter(|value| !value.is_empty());
    if let Some(env) = &env {
        if decode_key(env.as_bytes()).is_err() {
            return Err(ApiError::Internal(INVALID_ENV_KEY.to_string()));
        }
    }
    if let Some(key) = read_disk_key(&path)? {
        return Ok(Cipher { key });
    }
    if let Some(env) = &env {
        // Validated above, so this cannot fail.
        if let Ok(key) = decode_key(env.as_bytes()) {
            write_key(&path, &key)?;
            return Ok(Cipher { key });
        }
    }
    if database_holds_secrets {
        return Err(ApiError::Internal(MISSING_KEY_WITH_SECRETS.to_string()));
    }
    let mut key = [0u8; 32];
    rand::fill(&mut key);
    write_key(&path, &key)?;
    Ok(Cipher { key })
}

/// `Ok(None)` means the file is missing. A present file that cannot be read
/// or decoded is an error, so startup does not replace it.
fn read_disk_key(path: &Path) -> AppResult<Option<[u8; 32]>> {
    match fs::read(path) {
        Ok(raw) => decode_key(&raw)
            .map(Some)
            .map_err(|_| ApiError::Internal(INVALID_DISK_KEY.to_string())),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(err) => Err(ApiError::Internal(format!("secret.key: {err}"))),
    }
}

fn decode_key(raw: &[u8]) -> Result<[u8; 32], ()> {
    let text = std::str::from_utf8(raw).unwrap_or("").trim();
    if text.len() == 64 {
        if let Ok(bytes) = hex::decode(text) {
            if bytes.len() == 32 {
                let mut key = [0u8; 32];
                key.copy_from_slice(&bytes);
                return Ok(key);
            }
        }
    }
    if raw.len() == 32 {
        let mut key = [0u8; 32];
        key.copy_from_slice(raw);
        return Ok(key);
    }
    Err(())
}

fn write_key(path: &Path, key: &[u8; 32]) -> AppResult<()> {
    let tmp = tmp_key_path(path)?;
    if let Err(err) = write_key_file(&tmp, key) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        ApiError::Internal(format!("secret.key: {e}"))
    })?;
    Ok(())
}

fn tmp_key_path(path: &Path) -> AppResult<PathBuf> {
    let Some(name) = path.file_name() else {
        return Err(ApiError::Internal("secret.key path is invalid".into()));
    };
    let mut tmp_name = OsString::from(name);
    tmp_name.push(".tmp");
    Ok(path.with_file_name(tmp_name))
}

fn write_key_file(path: &Path, key: &[u8; 32]) -> AppResult<()> {
    let mut opts = OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts
        .open(path)
        .map_err(|e| ApiError::Internal(format!("secret.key: {e}")))?;
    file.write_all(hex::encode(key).as_bytes())
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    file.sync_all()
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(())
}

pub fn hash_password(password: &str) -> String {
    let mut salt = [0u8; 16];
    rand::fill(&mut salt);
    let mut out = [0u8; 32];
    let iterations = NonZeroU32::new(PBKDF2_ITERS).unwrap_or(NonZeroU32::MIN);
    derive(
        PBKDF2_HMAC_SHA256,
        iterations,
        &salt,
        password.as_bytes(),
        &mut out,
    );
    format!(
        "pbkdf2${PBKDF2_ITERS}${}${}",
        hex::encode(salt),
        hex::encode(out)
    )
}

pub fn verify_password(stored: &str, password: &str) -> bool {
    let mut parts = stored.split('$');
    if parts.next() != Some("pbkdf2") {
        return false;
    }
    let Some(iters) = parts
        .next()
        .and_then(|v| v.parse::<u32>().ok())
        .and_then(NonZeroU32::new)
    else {
        return false;
    };
    let Some(salt) = parts.next().and_then(|v| hex::decode(v).ok()) else {
        return false;
    };
    let Some(expected) = parts.next().and_then(|v| hex::decode(v).ok()) else {
        return false;
    };
    if iters.get() > 2_000_000 || expected.is_empty() {
        return false;
    }
    let mut out = vec![0u8; expected.len()];
    derive(
        PBKDF2_HMAC_SHA256,
        iters,
        &salt,
        password.as_bytes(),
        &mut out,
    );
    aws_lc_rs::constant_time::verify_slices_are_equal(&out, &expected).is_ok()
}

pub fn password_needs_rehash(stored: &str) -> bool {
    let mut parts = stored.split('$');
    parts.next() == Some("pbkdf2")
        && parts
            .next()
            .and_then(|value| value.parse::<u32>().ok())
            .is_some_and(|iters| iters < PBKDF2_ITERS)
}

pub fn hash_session_token(token: &str) -> String {
    hash_api_token(token)
}

pub fn random_token() -> String {
    let mut buf = [0u8; 32];
    rand::fill(&mut buf);
    hex::encode(buf)
}

pub fn api_token() -> String {
    format!("koro_{}", random_token())
}

pub fn token_prefix(token: &str) -> String {
    token.chars().take(13).collect()
}

pub fn hash_api_token(token: &str) -> String {
    hex::encode(digest(&SHA256, token.as_bytes()))
}

pub fn random_password() -> String {
    let mut buf = [0u8; 18];
    rand::fill(&mut buf);
    hex::encode(buf)
}

pub fn tokens_equal(left: &str, right: &str) -> bool {
    aws_lc_rs::constant_time::verify_slices_are_equal(left.as_bytes(), right.as_bytes()).is_ok()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    const VALID_KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    const FIXTURE_KEY: [u8; 32] = [
        0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e,
        0x0f, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x1b, 0x1c, 0x1d,
        0x1e, 0x1f,
    ];
    const FIXTURE_PLAINTEXT: &str = "koreograf-fixture-secret";
    const FIXTURE_CIPHERTEXT: &str =
        "9ACgay/mgGj8Tt1MTCWJC4kgtXZYrAsaCVp7iasOCVM164uGXDvhdqwgODUNgEQ93mnYeQ==";
    const FIXTURE_PASSWORD: &str = "koreograf-fixture-password";
    const FIXTURE_PASSWORD_HASH: &str = "pbkdf2$120000$fb993fd3e9827ddba933bab117533724$0d8f2ae7617b9699c0a92895332bbf53078e2e5f69c342e9ae328a0eb26cf34d";
    const FIXTURE_TOKEN: &str =
        "koro_0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const FIXTURE_TOKEN_HASH: &str =
        "c0537b3f6bca9f89ad5f47f9136d334276ca99ed541d2d3d18f72ce95040d7f3";

    fn scratch(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("koreograf-crypto-{tag}-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn password_roundtrip() {
        let stored = hash_password("correct horse");
        assert!(verify_password(&stored, "correct horse"));
        assert!(!verify_password(&stored, "nope"));
        assert!(!verify_password("garbage", "correct horse"));
    }

    #[test]
    fn ciphertext_from_the_previous_implementation_decrypts() {
        let cipher = Cipher { key: FIXTURE_KEY };
        assert_eq!(
            cipher.decrypt(FIXTURE_CIPHERTEXT).unwrap(),
            FIXTURE_PLAINTEXT
        );
    }

    #[test]
    fn password_hash_from_the_previous_implementation_verifies() {
        assert!(verify_password(FIXTURE_PASSWORD_HASH, FIXTURE_PASSWORD));
        assert!(!verify_password(FIXTURE_PASSWORD_HASH, "wrong password"));
    }

    #[test]
    fn an_old_hash_needs_a_rehash_and_a_current_hash_does_not() {
        assert!(password_needs_rehash(FIXTURE_PASSWORD_HASH));
        assert!(!password_needs_rehash(&hash_password("correct horse")));
        assert!(!password_needs_rehash("garbage"));
    }

    #[test]
    fn api_token_hash_from_the_previous_implementation_matches() {
        assert_eq!(hash_api_token(FIXTURE_TOKEN), FIXTURE_TOKEN_HASH);
        assert_eq!(hash_session_token(FIXTURE_TOKEN), FIXTURE_TOKEN_HASH);
    }

    #[test]
    fn secret_roundtrip() {
        let cipher = Cipher { key: [7u8; 32] };
        let packed = cipher.encrypt("ssh-key").unwrap();
        assert_eq!(cipher.decrypt(&packed).unwrap(), "ssh-key");
        assert!(cipher.decrypt("AAAA").is_err());
    }

    #[test]
    fn invalid_env_key_fails_startup_without_leaking_the_value() {
        let dir = scratch("invalid-env");
        let values = vec![
            String::from("not a key"),
            String::from("0123456789abcdef"),
            "f".repeat(63),
            "z".repeat(64),
        ];
        for value in &values {
            let err = load_cipher_with(&dir, Some(value.as_str()), false)
                .err()
                .expect("a set but invalid key must fail");
            let text = err.to_string();
            assert!(
                text.contains("KOREOGRAF_SECRET_KEY"),
                "names the variable: {text}"
            );
            assert!(
                text.contains("64 hex characters"),
                "states the requirement: {text}"
            );
            assert!(!text.contains(value.as_str()), "leaks the key: {text}");
            assert!(
                !dir.join("secret.key").exists(),
                "no fallback key may be written"
            );
        }
    }

    #[test]
    fn valid_env_key_is_still_used() {
        let dir = scratch("valid-env");
        let cipher = load_cipher_with(&dir, Some(VALID_KEY), false).expect("a valid key must work");
        let packed = cipher.encrypt("ssh-key").unwrap();
        // The next start without the variable reads the same key from disk.
        let on_disk = load_cipher_with(&dir, None, false).expect("the on-disk key must load");
        assert_eq!(on_disk.decrypt(&packed).unwrap(), "ssh-key");
    }

    #[test]
    fn unset_or_empty_env_falls_back_to_the_disk_key() {
        let known = [9u8; 32];
        for empty in [None::<&str>, Some(""), Some("   ")] {
            let dir = scratch("disk-key");
            write_key(&dir.join("secret.key"), &known).unwrap();
            let cipher = load_cipher_with(&dir, empty, false).expect("the on-disk key must load");
            let packed = cipher.encrypt("ssh-key").unwrap();
            assert_eq!(Cipher { key: known }.decrypt(&packed).unwrap(), "ssh-key");
        }
    }

    #[test]
    fn fresh_start_creates_the_disk_key() {
        let dir = scratch("fresh");
        let cipher =
            load_cipher_with(&dir, None, false).expect("a fresh start must generate a key");
        let packed = cipher.encrypt("ssh-key").unwrap();
        assert_eq!(cipher.decrypt(&packed).unwrap(), "ssh-key");
        let raw = std::fs::read(dir.join("secret.key")).unwrap();
        let text = String::from_utf8(raw).unwrap();
        assert_eq!(text.len(), 64);
        assert!(hex::decode(&text).is_ok());
        assert!(
            !dir.join("secret.key.tmp").exists(),
            "the temporary key file must be renamed away"
        );
    }

    #[test]
    fn a_valid_secret_key_still_loads() {
        let dir = scratch("valid-disk");
        write_key(&dir.join("secret.key"), &FIXTURE_KEY).unwrap();
        let before = std::fs::read(dir.join("secret.key")).unwrap();
        let cipher = load_cipher_with(&dir, None, false).expect("a valid key must load");
        assert_eq!(
            cipher.decrypt(FIXTURE_CIPHERTEXT).unwrap(),
            FIXTURE_PLAINTEXT
        );
        assert_eq!(std::fs::read(dir.join("secret.key")).unwrap(), before);
    }

    #[test]
    fn an_empty_secret_key_fails_and_stays_unchanged() {
        let dir = scratch("empty-disk");
        let path = dir.join("secret.key");
        std::fs::write(&path, b"").unwrap();
        let err = load_cipher_with(&dir, None, false)
            .err()
            .expect("an empty key file must fail");
        let text = err.to_string();
        assert!(text.contains("secret.key"), "{text}");
        assert!(text.contains("not a valid key"), "{text}");
        assert_eq!(std::fs::read(&path).unwrap(), b"");
        assert!(!text.contains(VALID_KEY), "leaks a key: {text}");
    }

    #[test]
    fn an_invalid_secret_key_fails_and_stays_unchanged() {
        let dir = scratch("invalid-disk");
        let path = dir.join("secret.key");
        let damaged = b"not-a-valid-secret-key";
        std::fs::write(&path, damaged).unwrap();
        let err = load_cipher_with(&dir, None, false)
            .err()
            .expect("an invalid key file must fail");
        let text = err.to_string();
        assert!(text.contains("secret.key"), "{text}");
        assert!(
            !text.contains("not-a-valid-secret-key"),
            "leaks the file: {text}"
        );
        assert_eq!(std::fs::read(&path).unwrap(), damaged);
    }

    #[test]
    fn an_invalid_secret_key_is_not_replaced_by_the_env_key() {
        let dir = scratch("invalid-disk-env");
        let path = dir.join("secret.key");
        let damaged = "g".repeat(64);
        std::fs::write(&path, damaged.as_bytes()).unwrap();
        let err = load_cipher_with(&dir, Some(VALID_KEY), false)
            .err()
            .expect("an invalid key file must fail even when the env key is set");
        let text = err.to_string();
        assert!(!text.contains(&damaged), "leaks the file: {text}");
        assert!(!text.contains(VALID_KEY), "leaks the env key: {text}");
        assert_eq!(std::fs::read(&path).unwrap(), damaged.as_bytes());
    }

    #[test]
    fn a_missing_key_is_not_created_when_the_database_holds_secrets() {
        let dir = scratch("missing-with-secrets");
        let err = load_cipher_with(&dir, None, true)
            .err()
            .expect("a missing key with stored secrets must fail");
        let text = err.to_string();
        assert!(text.contains("secret.key"), "{text}");
        assert!(text.contains("encrypted values"), "{text}");
        assert!(
            !dir.join("secret.key").exists(),
            "a new key must not be written"
        );
    }

    #[test]
    fn write_key_replaces_the_file_through_a_rename() {
        let dir = scratch("rename");
        let path = dir.join("secret.key");
        write_key(&path, &FIXTURE_KEY).unwrap();
        write_key(&path, &[7u8; 32]).unwrap();
        let raw = std::fs::read(&path).unwrap();
        assert_eq!(raw, hex::encode([7u8; 32]).as_bytes());
        assert!(!dir.join("secret.key.tmp").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }
}
