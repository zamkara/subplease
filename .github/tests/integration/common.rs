//! Shared helpers for integration tests: temporary directories, fixture
//! builders, a mock SubSource HTTP server, and a binary runner.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

pub use subplease::archive::testing::zip;
pub use subplease::media::mkv::testing::{Track, mkv};
pub use subplease::subtitle::Cue;

/// A fresh, empty directory whose path contains spaces, brackets and
/// non-ASCII characters.
pub fn tempdir(tag: &str) -> PathBuf {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir =
        std::env::temp_dir().join(format!("subplease it [{tag}] ü {}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Deterministic PRNG (SplitMix64) for fixtures.
pub struct Rng(pub u64);

impl Rng {
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub fn range(&mut self, lo: i64, hi: i64) -> i64 {
        lo + (self.next_u64() % (hi - lo + 1) as u64) as i64
    }
}

/// Dialogue timing of one episode (the "video's" own track).
pub fn dialogue(seed: u64, length_ms: i64) -> Vec<Cue> {
    let mut rng = Rng(seed);
    let mut t = rng.range(2_000, 20_000);
    let mut cues = Vec::new();
    while t < length_ms - 5_000 {
        let d = rng.range(900, 5_000);
        cues.push(Cue {
            start: t,
            end: t + d,
        });
        t += d + if rng.next_u64() % 100 < 8 {
            rng.range(8_000, 40_000)
        } else {
            rng.range(100, 3_000)
        };
    }
    cues
}

/// An independent translation of the same dialogue (jittered timing).
pub fn translated(cues: &[Cue], seed: u64, offset_ms: i64) -> Vec<Cue> {
    let mut rng = Rng(seed);
    let mut out = Vec::new();
    for c in cues {
        if rng.next_u64() % 100 < 4 {
            continue;
        }
        let start = c.start + offset_ms + rng.range(-150, 150);
        out.push(Cue {
            start,
            end: c.end + offset_ms + rng.range(-150, 150),
        });
    }
    out
}

pub fn srt(cues: &[Cue], text: &str) -> String {
    let clock = |ms: i64| {
        format!(
            "{:02}:{:02}:{:02},{:03}",
            ms / 3_600_000,
            ms / 60_000 % 60,
            ms / 1000 % 60,
            ms % 1000
        )
    };
    let mut s = String::new();
    for (i, c) in cues.iter().enumerate() {
        s.push_str(&format!(
            "{}\n{} --> {}\n{text} {i}\n\n",
            i + 1,
            clock(c.start),
            clock(c.end)
        ));
    }
    s
}

/// A Matroska file with an embedded English ASS track holding `cues`.
pub fn video_with_track(cues: &[Cue], length_ms: i64) -> Vec<u8> {
    let blocks = cues
        .iter()
        .enumerate()
        .map(|(i, c)| {
            (
                c.start,
                c.end - c.start,
                format!("{i},0,Default,,0,0,0,,Line {i}").into_bytes(),
            )
        })
        .collect();
    mkv(
        length_ms as f64,
        &[Track {
            number: 2,
            codec: "S_TEXT/ASS",
            language: "eng",
            name: Some("English"),
            blocks,
        }],
    )
}

/// A Matroska file without subtitle tracks.
pub fn plain_video(length_ms: i64) -> Vec<u8> {
    mkv(length_ms as f64, &[])
}

#[derive(Clone)]
pub struct Response {
    pub status: u16,
    pub content_type: &'static str,
    pub headers: Vec<(String, String)>,
    /// Send half the body, then drop the connection.
    pub truncate: bool,
    pub body: Vec<u8>,
}

impl Response {
    pub fn json(body: &str) -> Self {
        Self {
            status: 200,
            content_type: "application/json",
            headers: vec![],
            truncate: false,
            body: body.as_bytes().to_vec(),
        }
    }

    pub fn zip(body: Vec<u8>) -> Self {
        Self {
            status: 200,
            content_type: "application/zip",
            headers: vec![],
            truncate: false,
            body,
        }
    }

    pub fn status(status: u16, body: &str) -> Self {
        Self {
            status,
            content_type: "application/json",
            headers: vec![],
            truncate: false,
            body: body.as_bytes().to_vec(),
        }
    }

    pub fn with_header(mut self, k: &str, v: &str) -> Self {
        self.headers.push((k.into(), v.into()));
        self
    }
}

/// A recorded request.
#[derive(Debug, Clone)]
pub struct Request {
    pub path: String,
    pub api_key: Option<String>,
}

type Routes = Arc<Mutex<HashMap<String, Vec<Response>>>>;

/// Minimal HTTP/1.1 server. Routes map a path-with-query prefix to a queue
/// of responses; the last response repeats.
pub struct MockApi {
    pub base: String,
    routes: Routes,
    pub log: Arc<Mutex<Vec<Request>>>,
}

impl MockApi {
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!(
            "http://127.0.0.1:{}/api/v1",
            listener.local_addr().unwrap().port()
        );
        let routes: Routes = Arc::new(Mutex::new(HashMap::new()));
        let log = Arc::new(Mutex::new(Vec::new()));
        let (r, l) = (Arc::clone(&routes), Arc::clone(&log));
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (r, l) = (Arc::clone(&r), Arc::clone(&l));
                thread::spawn(move || serve(stream, &r, &l));
            }
        });
        Self { base, routes, log }
    }

    pub fn route(&self, prefix: &str, responses: Vec<Response>) {
        self.routes
            .lock()
            .unwrap()
            .insert(prefix.to_owned(), responses);
    }

    pub fn requests(&self) -> Vec<Request> {
        self.log.lock().unwrap().clone()
    }
}

fn serve(stream: TcpStream, routes: &Routes, log: &Arc<Mutex<Vec<Request>>>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut writer = stream;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        let path = line.split_whitespace().nth(1).unwrap_or("").to_owned();
        let mut api_key = None;
        loop {
            let mut h = String::new();
            if reader.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                break;
            }
            if let Some((k, v)) = h.split_once(':')
                && k.eq_ignore_ascii_case("x-api-key")
            {
                api_key = Some(v.trim().to_owned());
            }
        }
        let path = path.strip_prefix("/api/v1").unwrap_or(&path).to_owned();
        log.lock().unwrap().push(Request {
            path: path.clone(),
            api_key,
        });
        let response = {
            let mut routes = routes.lock().unwrap();
            let key = routes
                .keys()
                .filter(|k| path.starts_with(k.as_str()))
                .max_by_key(|k| k.len())
                .cloned();
            match key.and_then(|k| routes.get_mut(&k)) {
                Some(queue) if queue.len() > 1 => queue.remove(0),
                Some(queue) => queue[0].clone(),
                None => Response::status(404, r#"{"message":"no route"}"#),
            }
        };
        let mut head = format!(
            "HTTP/1.1 {} X\r\ncontent-type: {}\r\ncontent-length: {}\r\n",
            response.status,
            response.content_type,
            response.body.len()
        );
        for (k, v) in &response.headers {
            head.push_str(&format!("{k}: {v}\r\n"));
        }
        head.push_str("\r\n");
        if response.truncate {
            let half = response.body.len() / 2;
            let _ = writer.write_all(head.as_bytes());
            let _ = writer.write_all(response.body.get(..half).unwrap_or(&[]));
            return;
        }
        if writer.write_all(head.as_bytes()).is_err() || writer.write_all(&response.body).is_err() {
            return;
        }
    }
}

/// Runs the built binary with an isolated environment.
pub struct Runner {
    pub config_home: PathBuf,
    pub env: Vec<(String, String)>,
}

impl Runner {
    pub fn new(tag: &str) -> Self {
        Self {
            config_home: tempdir(&format!("cfg-{tag}")),
            env: vec![("LANG".into(), "en_US.UTF-8".into())],
        }
    }

    pub fn env(mut self, k: &str, v: &str) -> Self {
        self.env.retain(|(x, _)| x != k);
        self.env.push((k.into(), v.into()));
        self
    }

    pub fn api(self, api: &MockApi) -> Self {
        self.env("SUBPLEASE_API_URL", &api.base)
            .env("SUBPLEASE_API_KEY", "test-key-123")
    }

    pub fn command(&self, args: &[&str]) -> Command {
        self.command_for(Path::new(env!("CARGO_BIN_EXE_subplease")), args)
    }

    /// Like `command`, but runs another copy of the executable.
    pub fn command_for(&self, exe: &Path, args: &[&str]) -> Command {
        let mut c = Command::new(exe);
        c.args(args)
            .env_clear()
            .env("HOME", &self.config_home)
            .env("XDG_CONFIG_HOME", self.config_home.join("xdg"))
            .env("PATH", std::env::var_os("PATH").unwrap_or_default());
        for (k, v) in &self.env {
            c.env(k, v);
        }
        c
    }

    pub fn run(&self, args: &[&str]) -> Output {
        self.command(args).stdin(Stdio::null()).output().unwrap()
    }

    pub fn run_with_stdin(&self, args: &[&str], input: &str) -> Output {
        let mut child = self
            .command(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }

    pub fn config_path(&self) -> PathBuf {
        self.config_home
            .join("xdg")
            .join("subplease")
            .join("config.toml")
    }
}

pub fn text(o: &Output) -> (String, String) {
    (
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

pub fn read(path: &Path) -> String {
    let mut s = String::new();
    std::fs::File::open(path)
        .unwrap()
        .read_to_string(&mut s)
        .unwrap();
    s
}
