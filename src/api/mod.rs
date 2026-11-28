//! SubSource API client.
//!
//! Documented at <https://subsource.net/api-docs>: base URL
//! `https://api.subsource.net/api/v1`, `X-API-Key` authentication, and rate
//! limits of 60 requests/minute for free keys. The client spaces requests,
//! honours `Retry-After` and rate-limit headers, retries transient failures
//! a bounded number of times, never follows a redirect to another origin
//! with the key attached, and caches downloads for the duration of a run.

pub mod models;
pub mod transport;

use crate::config::Secret;
use models::{Page, SubtitleInfo, TitleResult};
use serde_json::Value;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use transport::{HttpResponse, Transport, TransportError};

pub const DEFAULT_BASE_URL: &str = "https://api.subsource.net/api/v1";
/// Environment variable overriding the API base URL (testing and mirrors).
pub const BASE_URL_ENV: &str = "SUBPLEASE_API_URL";

const MAX_JSON_BYTES: u64 = 8 * 1024 * 1024;
const MAX_ATTEMPTS: u32 = 4;
const PAGE_SIZE: u32 = 100;
const MAX_PAGES: u32 = 20;
const MAX_REDIRECTS: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApiError {
    KeyRejected(String),
    RateLimited { retry_after_secs: u64 },
    NotFound,
    BadRequest(String),
    Status(u16),
    Service(String),
    Timeout,
    Network(String),
    Interrupted(String),
    BadResponse(&'static str),
    TooLarge,
    BadBaseUrl,
}

impl ApiError {
    /// Whether the whole run should stop (no later request can succeed).
    pub fn is_fatal(&self) -> bool {
        matches!(
            self,
            Self::KeyRejected(_) | Self::RateLimited { .. } | Self::BadBaseUrl
        )
    }
}

/// Validate a base URL: HTTPS anywhere, plain HTTP only for loopback.
pub fn validate_base_url(url: &str) -> Result<String, ApiError> {
    let url = url.trim().trim_end_matches('/');
    let ok = if let Some(rest) = url.strip_prefix("https://") {
        !rest.is_empty()
    } else if let Some(rest) = url.strip_prefix("http://") {
        let host = rest.split('/').next().unwrap_or("");
        let host = host.rsplit_once(':').map_or(host, |(h, _)| h);
        matches!(host, "127.0.0.1" | "localhost" | "[::1]")
    } else {
        false
    };
    // `user@host` would let "http://localhost@evil" pass the loopback check.
    if ok && !url.contains(char::is_whitespace) && !url.contains('@') {
        Ok(url.to_owned())
    } else {
        Err(ApiError::BadBaseUrl)
    }
}

fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn origin(url: &str) -> &str {
    let after_scheme = url.find("://").map_or(0, |i| i + 3);
    let end = url
        .get(after_scheme..)
        .and_then(|r| r.find('/'))
        .map_or(url.len(), |i| after_scheme + i);
    url.get(..end).unwrap_or(url)
}

/// Make server-supplied text safe to show: no control characters, bounded
/// length, and never the key itself.
fn sanitize(message: &str, key: &Secret) -> String {
    let cleaned: String = message
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect();
    if key.expose().len() >= 4 {
        cleaned.replace(key.expose(), "<redacted>")
    } else {
        cleaned
    }
}

fn error_message(body: &[u8]) -> Option<String> {
    let v: Value = serde_json::from_slice(body).ok()?;
    let m = v.get("message").or_else(|| v.get("error"))?.as_str()?;
    Some(m.to_owned())
}

fn parse_retry_after(value: &str) -> Option<u64> {
    value.trim().parse().ok()
}

/// Seconds until a rate-limit window resets. Accepts delta seconds or a
/// Unix timestamp.
fn parse_reset(value: &str) -> Option<u64> {
    let n: u64 = value.trim().parse().ok()?;
    if n > 1_000_000_000 {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
        Some(n.saturating_sub(now))
    } else {
        Some(n)
    }
}

pub type Sleeper = Box<dyn FnMut(Duration)>;

pub struct Client<T: Transport> {
    transport: T,
    base: String,
    key: Secret,
    min_interval: Duration,
    max_wait: Duration,
    next_allowed: Option<Instant>,
    sleep: Sleeper,
    searches: HashMap<String, Rc<Vec<TitleResult>>>,
    downloads: HashMap<u64, Result<Rc<Vec<u8>>, ApiError>>,
    pub requests: u32,
}

impl<T: Transport> Client<T> {
    pub fn new(transport: T, base: &str, key: Secret) -> Result<Self, ApiError> {
        Ok(Self {
            transport,
            base: validate_base_url(base)?,
            key,
            // 60 requests/minute on free keys; stay below it.
            min_interval: Duration::from_millis(1_100),
            max_wait: Duration::from_secs(120),
            next_allowed: None,
            sleep: Box::new(std::thread::sleep),
            searches: HashMap::new(),
            downloads: HashMap::new(),
            requests: 0,
        })
    }

    /// Replace the sleep function (tests record waits instead of sleeping).
    pub fn with_sleeper(mut self, sleep: Sleeper) -> Self {
        self.sleep = sleep;
        self
    }

    fn wait_turn(&mut self) -> Result<(), ApiError> {
        if let Some(at) = self.next_allowed {
            let wait = at.saturating_duration_since(Instant::now());
            if wait > self.max_wait {
                return Err(ApiError::RateLimited {
                    retry_after_secs: wait.as_secs(),
                });
            }
            if !wait.is_zero() {
                (self.sleep)(wait);
            }
        }
        self.next_allowed = Some(Instant::now() + self.min_interval);
        Ok(())
    }

    fn note_rate_headers(&mut self, r: &HttpResponse) {
        let remaining = ["x-ratelimit-remaining", "ratelimit-remaining"]
            .iter()
            .find_map(|h| r.header(h)?.trim().parse::<u64>().ok());
        if remaining == Some(0) {
            let reset = ["x-ratelimit-reset", "ratelimit-reset"]
                .iter()
                .find_map(|h| parse_reset(r.header(h)?))
                .unwrap_or(60);
            self.next_allowed = Some(Instant::now() + Duration::from_secs(reset.max(1)));
        }
    }

    /// GET with pacing, bounded retries and same-origin redirects.
    fn get(&mut self, url: &str, max_body: u64) -> Result<HttpResponse, ApiError> {
        let mut attempt = 0;
        loop {
            attempt += 1;
            self.wait_turn()?;
            let result = self.get_following(url, max_body);
            let backoff = Duration::from_secs(2u64.pow(attempt));
            match result {
                Ok(r) if r.status == 429 => {
                    let secs = r
                        .header("retry-after")
                        .and_then(parse_retry_after)
                        .or_else(|| {
                            ["x-ratelimit-reset", "ratelimit-reset"]
                                .iter()
                                .find_map(|h| parse_reset(r.header(h)?))
                        })
                        .unwrap_or(10 * u64::from(attempt));
                    let wait = Duration::from_secs(secs.max(1));
                    if attempt >= MAX_ATTEMPTS || wait > self.max_wait {
                        return Err(ApiError::RateLimited {
                            retry_after_secs: secs,
                        });
                    }
                    self.next_allowed = Some(Instant::now() + wait);
                }
                Ok(r) if matches!(r.status, 500 | 502 | 503 | 504) && attempt < MAX_ATTEMPTS => {
                    self.next_allowed = Some(Instant::now() + backoff);
                }
                Ok(r) => {
                    self.note_rate_headers(&r);
                    return self.check_status(r);
                }
                Err(TransportError::Timeout | TransportError::Interrupted(_))
                    if attempt < MAX_ATTEMPTS =>
                {
                    self.next_allowed = Some(Instant::now() + backoff);
                }
                Err(TransportError::Connect(_)) if attempt < 2 => {
                    self.next_allowed = Some(Instant::now() + backoff);
                }
                Err(e) => {
                    return Err(match e {
                        TransportError::Timeout => ApiError::Timeout,
                        TransportError::TooLarge => ApiError::TooLarge,
                        TransportError::Interrupted(m) => {
                            ApiError::Interrupted(sanitize(&m, &self.key))
                        }
                        TransportError::Connect(m) => ApiError::Network(sanitize(&m, &self.key)),
                    });
                }
            }
        }
    }

    fn get_following(&mut self, url: &str, max_body: u64) -> Result<HttpResponse, TransportError> {
        let base_origin = origin(&self.base).to_owned();
        let mut current = url.to_owned();
        for _ in 0..=MAX_REDIRECTS {
            self.requests += 1;
            let same_origin = origin(&current) == base_origin;
            let key = self.key.expose().to_owned();
            let headers: Vec<(&str, &str)> = if same_origin {
                vec![
                    ("X-API-Key", key.as_str()),
                    ("Accept", "application/json, application/zip, */*"),
                ]
            } else {
                vec![("Accept", "*/*")]
            };
            let r = self.transport.get(&current, &headers, max_body)?;
            if !matches!(r.status, 301 | 302 | 303 | 307 | 308) {
                return Ok(r);
            }
            let Some(location) = r.header("location") else {
                return Ok(r);
            };
            current = if location.starts_with("https://") || location.starts_with("http://") {
                if location.starts_with("http://") && origin(location) != base_origin {
                    // Never downgrade to plain HTTP on another host.
                    return Ok(r);
                }
                location.to_owned()
            } else if location.starts_with('/') {
                format!("{}{location}", origin(&current))
            } else {
                return Ok(r);
            };
        }
        Err(TransportError::Connect("too many redirects".into()))
    }

    fn check_status(&self, r: HttpResponse) -> Result<HttpResponse, ApiError> {
        let message = || {
            error_message(&r.body)
                .map(|m| sanitize(&m, &self.key))
                .unwrap_or_default()
        };
        match r.status {
            200..=299 => Ok(r),
            401 | 403 => Err(ApiError::KeyRejected(message())),
            404 => Err(ApiError::NotFound),
            400 | 422 => Err(ApiError::BadRequest(message())),
            other => Err(ApiError::Status(other)),
        }
    }

    fn json(&mut self, url: &str) -> Result<Value, ApiError> {
        let r = self.get(url, MAX_JSON_BYTES)?;
        let content_type = r.header("content-type").unwrap_or("").to_ascii_lowercase();
        if !content_type.contains("json") {
            return Err(ApiError::BadResponse("expected JSON"));
        }
        let v: Value =
            serde_json::from_slice(&r.body).map_err(|_| ApiError::BadResponse("invalid JSON"))?;
        if v.get("success").and_then(Value::as_bool) == Some(false) {
            let m = v
                .get("message")
                .or_else(|| v.get("error"))
                .and_then(Value::as_str)
                .unwrap_or("");
            return Err(ApiError::Service(sanitize(m, &self.key)));
        }
        Ok(v)
    }

    /// Search titles by text. Results are cached per query.
    pub fn search(&mut self, query: &str) -> Result<Rc<Vec<TitleResult>>, ApiError> {
        let key = query.trim().to_lowercase();
        if let Some(hit) = self.searches.get(&key) {
            return Ok(Rc::clone(hit));
        }
        let url = format!(
            "{}/movies/search?searchType=text&q={}",
            self.base,
            encode(query.trim())
        );
        let v = self.json(&url)?;
        let items = models::data_array(&v).ok_or(ApiError::BadResponse("missing data array"))?;
        let parsed = Rc::new(
            items
                .iter()
                .filter_map(models::parse_title)
                .collect::<Vec<_>>(),
        );
        self.searches.insert(key, Rc::clone(&parsed));
        Ok(parsed)
    }

    fn subtitle_page(
        &mut self,
        movie_id: u64,
        language: &str,
        page: u32,
    ) -> Result<Page<SubtitleInfo>, ApiError> {
        let url = format!(
            "{}/subtitles?movieId={movie_id}&language={}&page={page}&limit={PAGE_SIZE}",
            self.base,
            encode(language)
        );
        let v = self.json(&url)?;
        let items = models::data_array(&v).ok_or(ApiError::BadResponse("missing data array"))?;
        Ok(Page {
            items: items.iter().filter_map(models::parse_subtitle).collect(),
            total_pages: models::total_pages(&v),
        })
    }

    /// All subtitles of a title in one language, across pages. Entries
    /// whose stated language differs from the request are dropped.
    pub fn subtitles(
        &mut self,
        movie_id: u64,
        language: &str,
    ) -> Result<Vec<SubtitleInfo>, ApiError> {
        let mut all = Vec::new();
        let normalize = |s: &str| s.to_ascii_lowercase().replace([' ', '_', '-'], "");
        for page in 1..=MAX_PAGES {
            let p = self.subtitle_page(movie_id, language, page)?;
            let count = p.items.len();
            all.extend(p.items.into_iter().filter(|s| {
                s.language
                    .as_deref()
                    .is_none_or(|l| normalize(l) == normalize(language))
            }));
            let last = match p.total_pages {
                Some(total) => page >= total,
                None => count < PAGE_SIZE as usize,
            };
            if last || count == 0 {
                break;
            }
        }
        let mut seen = std::collections::HashSet::new();
        all.retain(|s| seen.insert(s.id));
        Ok(all)
    }

    /// Download a subtitle archive. Each ID is fetched at most once per run.
    pub fn download(&mut self, subtitle_id: u64) -> Result<Rc<Vec<u8>>, ApiError> {
        if let Some(cached) = self.downloads.get(&subtitle_id) {
            return cached.clone();
        }
        let url = format!("{}/subtitles/{subtitle_id}/download", self.base);
        let result = self
            .get(&url, crate::archive::MAX_ARCHIVE_BYTES as u64)
            .and_then(|r| {
                let content_type = r.header("content-type").unwrap_or("").to_ascii_lowercase();
                if content_type.contains("json") {
                    let m = error_message(&r.body)
                        .map(|m| sanitize(&m, &self.key))
                        .unwrap_or_default();
                    Err(ApiError::Service(m))
                } else if content_type.contains("html") {
                    Err(ApiError::BadResponse("unexpected HTML instead of a file"))
                } else if r.body.is_empty() {
                    Err(ApiError::BadResponse("empty download"))
                } else {
                    Ok(Rc::new(r.body))
                }
            });
        if !matches!(result, Err(ref e) if e.is_fatal()) {
            self.downloads.insert(subtitle_id, result.clone());
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct Fake {
        responses: RefCell<Vec<Result<HttpResponse, TransportError>>>,
        seen: Seen,
    }

    impl Transport for Fake {
        fn get(
            &self,
            url: &str,
            headers: &[(&str, &str)],
            _: u64,
        ) -> Result<HttpResponse, TransportError> {
            let has_key = headers.iter().any(|(k, _)| *k == "X-API-Key");
            self.seen.borrow_mut().push((url.to_owned(), has_key));
            self.responses.borrow_mut().remove(0)
        }
    }

    fn json(
        status: u16,
        body: &str,
        extra: &[(&str, &str)],
    ) -> Result<HttpResponse, TransportError> {
        let mut headers = vec![("content-type".to_owned(), "application/json".to_owned())];
        headers.extend(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        Ok(HttpResponse {
            status,
            headers,
            body: body.as_bytes().to_vec(),
        })
    }

    type Waits = Rc<RefCell<Vec<Duration>>>;
    type Seen = Rc<RefCell<Vec<(String, bool)>>>;

    fn client(responses: Vec<Result<HttpResponse, TransportError>>) -> (Client<Fake>, Waits, Seen) {
        let seen = Rc::new(RefCell::new(Vec::new()));
        let fake = Fake {
            responses: RefCell::new(responses),
            seen: Rc::clone(&seen),
        };
        let waits = Rc::new(RefCell::new(Vec::new()));
        let w = Rc::clone(&waits);
        let key = crate::config::parse_key("secret-key-1").unwrap();
        let c = Client::new(fake, DEFAULT_BASE_URL, key)
            .unwrap()
            .with_sleeper(Box::new(move |d| w.borrow_mut().push(d)));
        (c, waits, seen)
    }

    #[test]
    fn search_encodes_and_caches() {
        let (mut c, _, seen) = client(vec![json(
            200,
            r#"{"success":true,"data":[{"movieId":1,"title":"A & B","type":"movie"}]}"#,
            &[],
        )]);
        assert_eq!(c.search("A & B [x]").unwrap().len(), 1);
        assert_eq!(c.search("a & b [x]").unwrap().len(), 1);
        assert_eq!(seen.borrow().len(), 1);
        assert!(seen.borrow()[0].0.ends_with("q=A%20%26%20B%20%5Bx%5D"));
    }

    #[test]
    fn rejected_key_is_fatal_and_redacted() {
        let (mut c, _, _) = client(vec![json(
            401,
            r#"{"error":"Invalid API key","message":"key secret-key-1 is invalid"}"#,
            &[],
        )]);
        let e = c.search("x").unwrap_err();
        assert_eq!(e, ApiError::KeyRejected("key <redacted> is invalid".into()));
        assert!(e.is_fatal());
    }

    #[test]
    fn honours_retry_after_then_succeeds() {
        let (mut c, waits, _) = client(vec![
            json(429, "{}", &[("retry-after", "7")]),
            json(200, r#"{"data":[]}"#, &[]),
        ]);
        assert!(c.search("x").unwrap().is_empty());
        assert!(
            waits.borrow().iter().any(|d| d.as_secs() >= 6),
            "{:?}",
            waits.borrow()
        );
    }

    #[test]
    fn gives_up_on_long_rate_limit() {
        let (mut c, _, _) = client(vec![json(429, "{}", &[("retry-after", "3600")])]);
        assert_eq!(
            c.search("x").unwrap_err(),
            ApiError::RateLimited {
                retry_after_secs: 3600
            }
        );
    }

    #[test]
    fn retries_interrupted_and_server_errors_boundedly() {
        let (mut c, _, seen) = client(vec![
            Err(TransportError::Interrupted("reset".into())),
            json(503, "", &[]),
            json(200, r#"{"data":[]}"#, &[]),
        ]);
        assert!(c.search("x").is_ok());
        assert_eq!(seen.borrow().len(), 3);
        let (mut c, _, _) = client(vec![
            Err(TransportError::Timeout),
            Err(TransportError::Timeout),
            Err(TransportError::Timeout),
            Err(TransportError::Timeout),
        ]);
        assert_eq!(c.search("x").unwrap_err(), ApiError::Timeout);
    }

    #[test]
    fn paginates_and_filters_language() {
        let page = |n: u32, total: u32, lang: &str| {
            json(
                200,
                &format!(
                    r#"{{"data":[{{"subtitleId":{n},"language":"{lang}"}}],"pagination":{{"pages":{total}}}}}"#
                ),
                &[],
            )
        };
        let (mut c, _, seen) = client(vec![
            page(1, 3, "indonesian"),
            page(2, 3, "english"),
            page(3, 3, "Indonesian"),
        ]);
        let subs = c.subtitles(5, "indonesian").unwrap();
        assert_eq!(subs.iter().map(|s| s.id).collect::<Vec<_>>(), [1, 3]);
        assert!(seen.borrow()[2].0.contains("page=3"));
    }

    #[test]
    fn download_rejects_html_and_caches() {
        let html = Ok(HttpResponse {
            status: 200,
            headers: vec![("content-type".into(), "text/html".into())],
            body: b"<html>".to_vec(),
        });
        let (mut c, _, seen) = client(vec![html]);
        assert!(matches!(c.download(9), Err(ApiError::BadResponse(_))));
        assert!(matches!(c.download(9), Err(ApiError::BadResponse(_))));
        assert_eq!(seen.borrow().len(), 1);
    }

    #[test]
    fn redirect_to_other_origin_drops_key() {
        let redirect = Ok(HttpResponse {
            status: 302,
            headers: vec![("location".into(), "https://cdn.example/file.zip".into())],
            body: vec![],
        });
        let file = Ok(HttpResponse {
            status: 200,
            headers: vec![("content-type".into(), "application/zip".into())],
            body: b"PK".to_vec(),
        });
        let (mut c, _, seen) = client(vec![redirect, file]);
        assert!(c.download(1).is_ok());
        let seen = seen.borrow();
        assert_eq!((seen[0].1, seen[1].1), (true, false));
    }

    #[test]
    fn base_url_validation() {
        assert!(validate_base_url("https://api.subsource.net/api/v1/").is_ok());
        assert!(validate_base_url("http://127.0.0.1:8080/api").is_ok());
        assert!(validate_base_url("http://evil.example/api").is_err());
        assert!(validate_base_url("ftp://x").is_err());
        assert!(validate_base_url("http://localhost:80@evil.example/api").is_err());
        assert!(validate_base_url("https://user@api.example").is_err());
    }

    #[test]
    fn spaces_requests() {
        let (mut c, waits, _) = client(vec![
            json(200, r#"{"data":[]}"#, &[]),
            json(200, r#"{"data":[]}"#, &[]),
        ]);
        c.search("a").unwrap();
        c.search("b").unwrap();
        assert!(waits.borrow().iter().any(|d| d.as_millis() > 900));
    }
}
