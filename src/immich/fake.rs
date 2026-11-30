// SPDX-License-Identifier: GPL-3.0-or-later

//! An Immich server for the tests: what the app asks of one, in memory, on
//! a port of this computer, with a request made to fail when a test asks.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;

use sha1::{Digest, Sha1};

use super::Address;

/// The key the server takes.
pub const KEY: &str = "good-key";

/// What happens to a request instead of its answer.
#[derive(Clone, Debug)]
pub enum Fault {
    /// This status, with this body; a server that will not take an upload
    /// says so before it is sent.
    Status(u16, &'static str),
    /// This status, and when to come again, in seconds.
    RetryAfter(u16, u64),
    /// A redirect with this status to this address.
    Redirect(u16, String),
    /// The connection closes before any answer.
    Cut,
    /// The connection closes once this many bytes of the body came.
    CutAfter(u64),
    /// The upload is taken, and the connection closes without an answer.
    TakeThenCut,
    /// The answer comes after this time.
    Slow(Duration),
    /// Sets this once so many bytes of the body came, and goes on.
    Stops(Arc<AtomicBool>, u64),
}

/// A file the server has.
#[derive(Clone, Debug)]
pub struct Asset {
    pub id: String,
    pub sha1: String,
    pub bytes: Vec<u8>,
    /// The fields of its upload.
    pub fields: Vec<(String, String)>,
    pub trashed: bool,
}

impl Asset {
    pub fn field(&self, name: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, value)| value.as_str())
    }
}

/// A request as it came.
#[derive(Clone, Debug)]
pub struct Request {
    pub path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Request {
    /// The bytes of its body that came.
    pub fn length(&self) -> usize {
        self.body.len()
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

struct State {
    key: String,
    permissions: Vec<String>,
    version: (u32, u32),
    /// A fault for the next request, or for the next one of a path.
    faults: VecDeque<(Option<String>, Fault)>,
    requests: Vec<Request>,
    assets: Vec<Asset>,
    /// The name of a file the server always fails on, and how often it did.
    stumbling: Option<String>,
    stumbled: usize,
}

pub struct FakeImmich {
    port: u16,
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl FakeImmich {
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = Arc::new(Mutex::new(State {
            key: KEY.to_owned(),
            permissions: vec!["all".to_owned()],
            version: (3, 4),
            faults: VecDeque::new(),
            requests: Vec::new(),
            assets: Vec::new(),
            stumbling: None,
            stumbled: 0,
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = std::thread::spawn({
            let (state, stop) = (state.clone(), stop.clone());
            move || {
                for stream in listener.incoming() {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    if let Ok(stream) = stream {
                        // A client that breaks off is no failure here.
                        let _ = serve(&state, stream);
                    }
                }
            }
        });
        Self {
            port,
            state,
            stop,
            thread: Some(thread),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    pub fn address(&self) -> Address {
        Address::parse(&format!("http://127.0.0.1:{}", self.port)).unwrap()
    }

    pub fn set_key(&self, key: &str) {
        key.clone_into(&mut self.state().key);
    }

    pub fn set_permissions(&self, permissions: &[&str]) {
        self.state().permissions = permissions.iter().map(|p| (*p).to_owned()).collect();
    }

    pub fn set_version(&self, major: u32, minor: u32) {
        self.state().version = (major, minor);
    }

    /// The next request fails.
    pub fn fail_next(&self, fault: Fault) {
        self.state().faults.push_back((None, fault));
    }

    /// The next request for `path` fails.
    pub fn fail_at(&self, path: &str, fault: Fault) {
        let entry = (Some(path.to_owned()), fault);
        self.state().faults.push_back(entry);
    }

    /// The server answers 500 to every upload of the file `name`.
    pub fn stumble_over(&self, name: &str) {
        self.state().stumbling = Some(name.to_owned());
    }

    /// How often it did.
    pub fn stumbled(&self) -> usize {
        self.state().stumbled
    }

    /// The files the server has.
    pub fn assets(&self) -> Vec<Asset> {
        self.state().assets.clone()
    }

    /// The server has a file with this sum, maybe in its trash.
    pub fn has(&self, sha1: &str, trashed: bool) {
        let mut state = self.state();
        let id = format!("asset-{}", state.assets.len() + 1);
        state.assets.push(Asset {
            id,
            sha1: sha1.to_owned(),
            bytes: Vec::new(),
            fields: Vec::new(),
            trashed,
        });
    }

    /// The requests so far.
    pub fn requests(&self) -> Vec<Request> {
        self.state().requests.clone()
    }
}

impl Drop for FakeImmich {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // The thread waits for a connection.
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn serve(state: &Mutex<State>, mut stream: TcpStream) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let Some(path) = line.split(' ').nth(1).map(str::to_owned) else {
        return Ok(());
    };
    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line)?;
        let Some((name, value)) = line.trim_end().split_once(": ") else {
            break;
        };
        headers.push((name.to_owned(), value.to_owned()));
    }
    let mut request = Request {
        path,
        headers,
        body: Vec::new(),
    };
    let length: u64 = request
        .header("content-length")
        .and_then(|n| n.parse().ok())
        .unwrap_or(0);
    let fault = {
        let mut state = state.lock().unwrap();
        state
            .faults
            .iter()
            .position(|(path, _)| path.as_ref().is_none_or(|p| *p == request.path))
            .and_then(|i| state.faults.remove(i))
            .map(|(_, fault)| fault)
    };
    let waits = request.header("expect").is_some();
    let refuses = matches!(
        fault,
        Some(Fault::Status(..) | Fault::RetryAfter(..) | Fault::Redirect(..))
    );
    if !(waits && refuses) {
        if waits {
            stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
        }
        let first = match &fault {
            Some(Fault::CutAfter(bytes) | Fault::Stops(_, bytes)) => length.min(*bytes),
            _ => length,
        };
        reader.by_ref().take(first).read_to_end(&mut request.body)?;
        if let Some(Fault::Stops(stop, _)) = &fault {
            stop.store(true, Ordering::Relaxed);
            reader.take(length - first).read_to_end(&mut request.body)?;
        }
    }
    let whole = request.body.len() as u64 == length;

    let mut state = state.lock().unwrap();
    state.requests.push(request.clone());
    let (status, extra, answer) = match fault {
        Some(Fault::Cut | Fault::CutAfter(_)) => return Ok(()),
        Some(Fault::Status(status, body)) => (status, String::new(), body.to_owned()),
        Some(Fault::RetryAfter(status, seconds)) => {
            (status, format!("retry-after: {seconds}\r\n"), String::new())
        }
        Some(Fault::Redirect(status, to)) => (status, format!("location: {to}\r\n"), String::new()),
        // A request broken off by the client has no answer.
        _ if !whole => return Ok(()),
        Some(Fault::TakeThenCut) => {
            answer(&mut state, &request);
            return Ok(());
        }
        Some(Fault::Slow(time)) => {
            let (status, body) = answer(&mut state, &request);
            drop(state);
            std::thread::sleep(time);
            (status, String::new(), body)
        }
        Some(Fault::Stops(..)) | None => {
            let (status, body) = answer(&mut state, &request);
            (status, String::new(), body)
        }
    };
    write!(
        stream,
        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\
         connection: close\r\n{extra}\r\n{answer}",
        answer.len()
    )
}

/// The answer of a working server.
fn answer(state: &mut State, request: &Request) -> (u16, String) {
    let (major, minor) = state.version;
    match request.path.as_str() {
        "/api/server/ping" => return (200, r#"{"res":"pong"}"#.to_owned()),
        "/api/server/version" => {
            let version = format!(
                r#"{{"major":{major},"minor":{minor},"patch":2,"prerelease":null,"featureLevel":2}}"#
            );
            return (200, version);
        }
        _ => {}
    }
    if request.header("x-api-key") != Some(state.key.as_str()) {
        return (
            401,
            r#"{"message":"Invalid API key","statusCode":401}"#.to_owned(),
        );
    }
    let may = |permission: &str| {
        state
            .permissions
            .iter()
            .any(|p| p == "all" || p == permission)
    };
    let refused = |permission: &str| {
        let message = format!(
            r#"{{"message":"Missing required permission: {permission}","statusCode":403}}"#
        );
        (403, message)
    };
    match request.path.as_str() {
        "/api/api-keys/me" => {
            let permissions = serde_json::to_string(&state.permissions).unwrap();
            (200, format!(r#"{{"id":"1","permissions":{permissions}}}"#))
        }
        "/api/users/me" if !may("user.read") => refused("user.read"),
        "/api/users/me" => (200, r#"{"id":"1","name":"Anna"}"#.to_owned()),
        path if path.starts_with("/api/assets") && !may("asset.upload") => refused("asset.upload"),
        "/api/assets/bulk-upload-check" => (200, checked(state, &request.body)),
        "/api/assets" => take(state, request),
        _ => (404, r#"{"message":"Not Found"}"#.to_owned()),
    }
}

/// What the server says of the files it is asked about, as it has them.
fn checked(state: &State, body: &[u8]) -> String {
    let asked: serde_json::Value = serde_json::from_slice(body).unwrap();
    let results: Vec<serde_json::Value> = asked["assets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| {
            let sha1 = file["checksum"].as_str().unwrap();
            match state.assets.iter().find(|a| a.sha1 == sha1) {
                Some(asset) => serde_json::json!({
                    "id": file["id"], "action": "reject", "reason": "duplicate",
                    "assetId": asset.id, "isTrashed": asset.trashed
                }),
                None => serde_json::json!({ "id": file["id"], "action": "accept" }),
            }
        })
        .collect();
    serde_json::json!({ "results": results }).to_string()
}

/// Takes the upload `request`, whole: its fields and its file.
fn take(state: &mut State, request: &Request) -> (u16, String) {
    let boundary = request
        .header("content-type")
        .and_then(|t| t.split_once("boundary="))
        .map(|(_, boundary)| format!("--{boundary}"))
        .unwrap();
    let find = |bytes: &[u8], text: &str| {
        bytes
            .windows(text.len())
            .position(|window| window == text.as_bytes())
    };
    let mut fields = Vec::new();
    let mut file = None;
    let mut rest = &request.body[..];
    while let Some(start) = find(rest, &boundary) {
        rest = &rest[start + boundary.len()..];
        let Some(end) = find(rest, &format!("\r\n{boundary}")) else {
            break;
        };
        let part = &rest[..end];
        let split = find(part, "\r\n\r\n").unwrap();
        let head = String::from_utf8(part[..split].to_vec()).unwrap();
        let value = part[split + 4..].to_vec();
        let name = head.split("name=\"").nth(1).unwrap();
        let name = name.split('"').next().unwrap().to_owned();
        if name == "assetData" {
            file = Some(value);
        } else {
            fields.push((name, String::from_utf8(value).unwrap()));
        }
    }
    let stumbles = fields
        .iter()
        .any(|(name, value)| name == "filename" && state.stumbling.as_ref() == Some(value));
    if stumbles {
        state.stumbled += 1;
        return (500, r#"{"message":"Internal server error"}"#.to_owned());
    }
    let bytes = file.unwrap();
    let sha1: String = Sha1::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if let Some(asset) = state.assets.iter().find(|a| a.sha1 == sha1) {
        let id = &asset.id;
        return (200, format!(r#"{{"id":"{id}","status":"duplicate"}}"#));
    }
    let id = format!("asset-{}", state.assets.len() + 1);
    let told = format!(r#"{{"id":"{id}","status":"created"}}"#);
    state.assets.push(Asset {
        id,
        sha1,
        bytes,
        fields,
        trashed: false,
    });
    (201, told)
}
