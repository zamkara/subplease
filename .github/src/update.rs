//! Signed self-update from GitHub releases.
//!
//! Every release publishes, per target, a raw executable named
//! `subplease-v<version>-<target>[.exe]`, a `SHA256SUMS` file covering all
//! assets, and `SHA256SUMS.sig`: a base64 Ed25519 signature of `SHA256SUMS`
//! made in CI with the release signing key. An update is installed only when
//! the signature verifies against a key in `.github/release-signing.pub` (compiled
//! in) and the downloaded executable matches its signed checksum. The new
//! executable must start before it replaces the old one, which is kept as
//! `<exe>.old`.

use crate::api::transport::{HttpResponse, Transport, TransportError};
use graviola::hashing::sha2::Sha256Context;
use graviola::signing::eddsa::Ed25519VerifyingKey;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const REPOSITORY: &str = "zamkara/subplease";
const DEFAULT_API: &str = "https://api.github.com";
/// Overrides the GitHub API base URL (tests and mirrors). Plain HTTP is
/// accepted only for loopback hosts.
pub const URL_ENV: &str = "SUBPLEASE_UPDATE_URL";
/// Extra trusted keys, honoured only together with a loopback `URL_ENV`
/// (for tests; it can never redirect trust for real downloads).
pub const TEST_KEYS_ENV: &str = "SUBPLEASE_UPDATE_KEYS";
/// Set to any value to disable the automatic daily check.
pub const NO_CHECK_ENV: &str = "SUBPLEASE_NO_UPDATE_CHECK";
/// Build target of this executable.
pub const TARGET: &str = env!("SUBPLEASE_TARGET");
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const TRUSTED_KEYS: &str = include_str!("../release-signing.pub");
const STATE_FILE: &str = "last-update-check";
const CHECK_INTERVAL_SECS: u64 = 24 * 3600;
const MAX_JSON: u64 = 4 * 1024 * 1024;
const MAX_BINARY: u64 = 128 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateError {
    Network(TransportError),
    Status(u16),
    BadResponse(&'static str),
    NoAsset,
    Unsigned,
    BadSignature,
    BadChecksum,
    Install(String),
    SelfTest,
}

/// A semantic version `major.minor.patch`; pre-release suffixes sort lower.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    major: u64,
    minor: u64,
    patch: u64,
    stable: bool,
}

impl Version {
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim().trim_start_matches('v');
        let (core, pre) = match text.split_once(['-', '+']) {
            Some((c, rest)) => (c, !text[c.len()..].starts_with('+') && !rest.is_empty()),
            None => (text, false),
        };
        let mut parts = core.split('.').map(|p| p.parse::<u64>().ok());
        let v = Self {
            major: parts.next()??,
            minor: parts.next()??,
            patch: parts.next()??,
            stable: !pre,
        };
        parts.next().is_none().then_some(v)
    }
}

/// The latest release as reported by GitHub.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub tag: String,
    pub version: Version,
    pub notes: String,
    /// (asset name, download URL)
    pub assets: Vec<(String, String)>,
}

impl Release {
    fn asset(&self, name: &str) -> Option<&str> {
        self.assets
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, u)| u.as_str())
    }

    /// The version without the leading `v`.
    pub fn version_text(&self) -> &str {
        self.tag.trim_start_matches('v')
    }

    /// The executable asset for `target`.
    pub fn binary_name(&self, target: &str) -> String {
        let ext = if target.contains("windows") {
            ".exe"
        } else {
            ""
        };
        format!("subplease-{}-{target}{ext}", self.tag)
    }

    /// Release notes up to the generated build details.
    pub fn summary(&self) -> String {
        let cut = self.notes.find("\n## Build").unwrap_or(self.notes.len());
        self.notes
            .get(..cut)
            .unwrap_or(&self.notes)
            .trim()
            .to_owned()
    }
}

pub fn parse_release(v: &Value) -> Option<Release> {
    let tag = v.get("tag_name")?.as_str()?.to_owned();
    let version = Version::parse(&tag)?;
    let notes = v
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or("")
        .replace("\r\n", "\n");
    let assets = v
        .get("assets")?
        .as_array()?
        .iter()
        .filter_map(|a| {
            Some((
                a.get("name")?.as_str()?.to_owned(),
                a.get("browser_download_url")?.as_str()?.to_owned(),
            ))
        })
        .collect();
    Some(Release {
        tag,
        version,
        notes,
        assets,
    })
}

/// Decode standard base64 (padding optional, whitespace ignored).
pub fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let mut bits: u32 = 0;
    let mut count = 0;
    let mut out = Vec::new();
    for c in text
        .bytes()
        .filter(|b| !b.is_ascii_whitespace() && *b != b'=')
    {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        bits = (bits << 6) | u32::from(v);
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push(((bits >> count) & 0xFF) as u8);
        }
    }
    Some(out)
}

/// Parse trusted keys: one base64 Ed25519 public key per line, `#` comments.
pub fn parse_keys(text: &str) -> Vec<[u8; 32]> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(base64_decode)
        .filter_map(|k| k.try_into().ok())
        .collect()
}

/// Verify a base64 signature over `message` with any of `keys`.
pub fn verify_signature(message: &[u8], signature_b64: &str, keys: &[[u8; 32]]) -> bool {
    let Some(signature) = base64_decode(signature_b64) else {
        return false;
    };
    keys.iter().any(|k| {
        Ed25519VerifyingKey::from_bytes(k).is_ok_and(|key| key.verify(&signature, message).is_ok())
    })
}

pub fn sha256_hex(data: &[u8]) -> String {
    let mut ctx = Sha256Context::new();
    ctx.update(data);
    ctx.finish().iter().map(|b| format!("{b:02x}")).collect()
}

/// The checksum listed for `name` in a `sha256sum`-format file.
pub fn checksum_for<'a>(sums: &'a str, name: &str) -> Option<&'a str> {
    sums.lines().find_map(|line| {
        let (hash, file) = line.split_once(char::is_whitespace)?;
        let file = file.trim_start().trim_start_matches('*');
        (file == name && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
            .then_some(hash)
    })
}

/// Whether an executable lives in Cargo's install directory, in which case
/// Cargo, not subplease, should update it.
pub fn installed_by_cargo(exe: &Path, cargo_home: Option<&Path>, home: Option<&Path>) -> bool {
    let bin = match (cargo_home, home) {
        (Some(c), _) => c.join("bin"),
        (None, Some(h)) => h.join(".cargo").join("bin"),
        (None, None) => return false,
    };
    let bin = fs::canonicalize(&bin).unwrap_or(bin);
    exe.parent().is_some_and(|p| p == bin)
}

fn loopback(url: &str) -> bool {
    let rest = url.strip_prefix("http://").unwrap_or("");
    let host = rest.split('/').next().unwrap_or("");
    let host = host.rsplit_once(':').map_or(host, |(h, _)| h);
    !url.contains('@') && matches!(host, "127.0.0.1" | "localhost" | "[::1]")
}

/// Update source: API base and trusted keys.
pub struct Source {
    api: String,
    keys: Vec<[u8; 32]>,
    allow_http: bool,
}

impl Source {
    pub fn from_env() -> Result<Self, UpdateError> {
        let mut keys = parse_keys(TRUSTED_KEYS);
        let api = match std::env::var(URL_ENV) {
            Ok(url) => {
                let url = url.trim_end_matches('/').to_owned();
                if loopback(&url) {
                    keys.extend(parse_keys(
                        &std::env::var(TEST_KEYS_ENV).unwrap_or_default(),
                    ));
                } else if !url.starts_with("https://") || url.contains('@') {
                    return Err(UpdateError::BadResponse("invalid update URL"));
                }
                url
            }
            Err(_) => DEFAULT_API.to_owned(),
        };
        let allow_http = loopback(&api);
        Ok(Self {
            api,
            keys,
            allow_http,
        })
    }

    fn get<T: Transport>(&self, t: &T, url: &str, max: u64) -> Result<HttpResponse, UpdateError> {
        let mut current = url.to_owned();
        for _ in 0..5 {
            if !current.starts_with("https://") && !(self.allow_http && loopback(&current)) {
                return Err(UpdateError::BadResponse("insecure download URL"));
            }
            let r = t
                .get(
                    &current,
                    &[(
                        "Accept",
                        "application/vnd.github+json, application/octet-stream",
                    )],
                    max,
                )
                .map_err(UpdateError::Network)?;
            match r.status {
                200..=299 => return Ok(r),
                301 | 302 | 303 | 307 | 308 => {
                    current = r
                        .header("location")
                        .ok_or(UpdateError::BadResponse("redirect without location"))?
                        .to_owned();
                }
                s => return Err(UpdateError::Status(s)),
            }
        }
        Err(UpdateError::BadResponse("too many redirects"))
    }

    pub fn latest<T: Transport>(&self, t: &T) -> Result<Release, UpdateError> {
        let url = format!("{}/repos/{REPOSITORY}/releases/latest", self.api);
        let r = self.get(t, &url, MAX_JSON)?;
        let v: Value = serde_json::from_slice(&r.body)
            .map_err(|_| UpdateError::BadResponse("invalid JSON"))?;
        parse_release(&v).ok_or(UpdateError::BadResponse("missing release fields"))
    }

    /// Download and verify the executable for `target` from `release`.
    pub fn download<T: Transport>(
        &self,
        t: &T,
        release: &Release,
        target: &str,
    ) -> Result<Vec<u8>, UpdateError> {
        let name = release.binary_name(target);
        let binary_url = release.asset(&name).ok_or(UpdateError::NoAsset)?;
        let sums_url = release.asset("SHA256SUMS").ok_or(UpdateError::Unsigned)?;
        let sig_url = release
            .asset("SHA256SUMS.sig")
            .ok_or(UpdateError::Unsigned)?;
        let sums = self.get(t, sums_url, MAX_JSON)?.body;
        let sig = self.get(t, sig_url, 4096)?.body;
        if !verify_signature(&sums, &String::from_utf8_lossy(&sig), &self.keys) {
            return Err(UpdateError::BadSignature);
        }
        let sums = String::from_utf8(sums).map_err(|_| UpdateError::BadChecksum)?;
        let expected = checksum_for(&sums, &name)
            .ok_or(UpdateError::BadChecksum)?
            .to_ascii_lowercase();
        let binary = self.get(t, binary_url, MAX_BINARY)?.body;
        if sha256_hex(&binary) != expected {
            return Err(UpdateError::BadChecksum);
        }
        Ok(binary)
    }
}

/// Replace `exe` with `binary`. The new file must run `--version`
/// successfully before the swap; the previous executable is kept as
/// `<exe>.old`. Returns the backup path.
pub fn install(exe: &Path, binary: &[u8]) -> Result<PathBuf, UpdateError> {
    let name = exe
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let staged = exe.with_file_name(format!(".{name}.new"));
    let backup = exe.with_file_name(format!("{name}.old"));
    let err = |e: std::io::Error| UpdateError::Install(e.to_string());
    let _ = fs::remove_file(&staged);
    fs::write(&staged, binary).map_err(err)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(exe)
            .map(|m| m.permissions().mode() & 0o777)
            .unwrap_or(0o755)
            | 0o100;
        fs::set_permissions(&staged, fs::Permissions::from_mode(mode)).map_err(err)?;
    }
    let works = Command::new(&staged)
        .arg("--version")
        .env("LC_ALL", "C")
        .output()
        .is_ok_and(|o| o.status.success() && o.stdout.starts_with(b"subplease "));
    if !works {
        let _ = fs::remove_file(&staged);
        return Err(UpdateError::SelfTest);
    }
    let _ = fs::remove_file(&backup);
    // Renaming a running executable is allowed on Unix and Windows.
    if let Err(e) = fs::rename(exe, &backup) {
        let _ = fs::remove_file(&staged);
        return Err(err(e));
    }
    if let Err(e) = fs::rename(&staged, exe) {
        let _ = fs::rename(&backup, exe);
        let _ = fs::remove_file(&staged);
        return Err(err(e));
    }
    Ok(backup)
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Whether the daily check is due, given the stored timestamp.
pub fn check_due(state: Option<&str>, now: u64) -> bool {
    match state.and_then(|s| s.trim().parse::<u64>().ok()) {
        Some(last) => now.saturating_sub(last) >= CHECK_INTERVAL_SECS || last > now,
        None => true,
    }
}

/// Automatic check: at most once a day, quietly. Returns a newer release.
/// Failures are ignored: this must never disturb a normal run.
pub fn background_check<T: Transport>(t: &T, config_dir: &Path) -> Option<Release> {
    let state = config_dir.join(STATE_FILE);
    let previous = fs::read_to_string(&state).ok();
    let now = now_secs();
    if !check_due(previous.as_deref(), now) {
        return None;
    }
    let _ = crate::fsio::write_atomic(&state, now.to_string().as_bytes(), 0o600);
    let release = Source::from_env().ok()?.latest(t).ok()?;
    let current = Version::parse(VERSION)?;
    (release.version.stable && release.version > current).then_some(release)
}

/// Timeout for the automatic check.
pub const BACKGROUND_TIMEOUT: Duration = Duration::from_secs(5);

#[cfg(test)]
mod tests {
    use super::*;
    use graviola::signing::eddsa::Ed25519SigningKey;
    use serde_json::json;

    #[test]
    fn versions() {
        let v = |s| Version::parse(s).unwrap();
        assert!(v("v0.3.0") > v("0.2.9"));
        assert!(v("1.0.0") > v("1.0.0-rc.1"));
        assert_eq!(v("1.2.3+build"), v("1.2.3"));
        assert!(Version::parse("1.2").is_none());
        assert!(Version::parse("1.2.3.4").is_none());
        assert!(Version::parse("x").is_none());
    }

    #[test]
    fn signatures_and_checksums() {
        let key = Ed25519SigningKey::generate().unwrap();
        let public = key.public_key().as_bytes();
        let sums = format!("{}  subplease-v1.0.0-x\n", sha256_hex(b"binary"));
        let sig: String = encode(&key.sign(sums.as_bytes()));
        let keys = parse_keys(&format!("# comment\n{}\n", encode(&public)));
        assert!(verify_signature(sums.as_bytes(), &sig, &keys));
        assert!(!verify_signature(b"tampered", &sig, &keys));
        let other = Ed25519SigningKey::generate()
            .unwrap()
            .public_key()
            .as_bytes();
        assert!(!verify_signature(sums.as_bytes(), &sig, &[other]));
        assert_eq!(
            checksum_for(&sums, "subplease-v1.0.0-x"),
            Some(sha256_hex(b"binary").as_str())
        );
        assert_eq!(checksum_for(&sums, "other"), None);
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn embedded_keys_parse() {
        assert!(!parse_keys(TRUSTED_KEYS).is_empty());
        assert_eq!(base64_decode("aGk="), Some(b"hi".to_vec()));
        assert_eq!(base64_decode("a$"), None);
    }

    #[test]
    fn release_parsing_and_assets() {
        let v = json!({"tag_name": "v1.4.0", "body": "## Added\r\n- x\r\n\n## Build\n- y",
            "assets": [{"name": "subplease-v1.4.0-x86_64-pc-windows-msvc.exe", "browser_download_url": "https://e/x"}]});
        let r = parse_release(&v).unwrap();
        assert_eq!(r.summary(), "## Added\n- x");
        assert_eq!(
            r.binary_name("x86_64-pc-windows-msvc"),
            "subplease-v1.4.0-x86_64-pc-windows-msvc.exe"
        );
        assert_eq!(
            r.binary_name("aarch64-apple-darwin"),
            "subplease-v1.4.0-aarch64-apple-darwin"
        );
        assert!(
            r.asset("subplease-v1.4.0-x86_64-pc-windows-msvc.exe")
                .is_some()
        );
    }

    #[test]
    fn daily_schedule() {
        assert!(check_due(None, 1000));
        assert!(check_due(Some("garbage"), 1000));
        assert!(!check_due(Some("1000"), 1000 + 3600));
        assert!(check_due(Some("1000"), 1000 + CHECK_INTERVAL_SECS));
        assert!(check_due(Some("5000"), 1000), "a clock moved backwards");
    }

    #[test]
    fn cargo_install_detection() {
        let home = Path::new("/nonexistent-home");
        assert!(installed_by_cargo(
            Path::new("/nonexistent-home/.cargo/bin/subplease"),
            None,
            Some(home)
        ));
        assert!(!installed_by_cargo(
            Path::new("/usr/local/bin/subplease"),
            None,
            Some(home)
        ));
        assert!(installed_by_cargo(
            Path::new("/c/bin/subplease"),
            Some(Path::new("/c")),
            Some(home)
        ));
    }

    fn encode(data: &[u8]) -> String {
        const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for c in data.chunks(3) {
            let b = |i: usize| u32::from(c.get(i).copied().unwrap_or(0));
            let n = (b(0) << 16) | (b(1) << 8) | b(2);
            for i in 0..4 {
                let idx = ((n >> (18 - 6 * i)) & 63) as usize;
                out.push(if i <= c.len() {
                    char::from(T[idx])
                } else {
                    '='
                });
            }
        }
        out
    }
}
