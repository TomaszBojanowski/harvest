// SPDX-License-Identifier: GPL-3.0-or-later

//! An Immich server for the tests: what the app asks of one, in memory, on
//! a port of this computer, with a request made to fail when a test asks. It
//! answers several at once, as a server does.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;

use sha1::{Digest, Sha1};

use super::Address;

/// The key the server takes.
pub(super) const KEY: &str = "good-key";

/// The path of an upload.
const UPLOAD: &str = "/api/assets";
/// How long an upload waits for the other one of its pair.
const PAIR: Duration = Duration::from_secs(2);

/// What happens to a request instead of its answer.
#[derive(Clone, Debug)]
pub(super) enum Fault {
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
    /// The answer comes once this is set, or after ten seconds.
    Waits(Arc<AtomicBool>),
    /// Sets this once so many bytes of the body came, and goes on.
    Stops(Arc<AtomicBool>, u64),
}

/// A file the server has.
#[derive(Clone, Debug)]
pub(super) struct Asset {
    pub(crate) id: String,
    pub(crate) sha1: String,
    pub(crate) bytes: Vec<u8>,
    /// The fields of its upload.
    pub(crate) fields: Vec<(String, String)>,
    pub(crate) trashed: bool,
}

impl Asset {
    pub(super) fn field(&self, name: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, value)| value.as_str())
    }
}

/// An album of the account, or shared with it by another.
#[derive(Clone, Debug)]
pub(super) struct Album {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) created: String,
    pub(crate) owned: bool,
    pub(crate) assets: Vec<String>,
}

/// A request as it came.
#[derive(Clone, Debug)]
pub(super) struct Request {
    pub(crate) method: String,
    pub(crate) path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Request {
    /// The bytes of its body that came.
    pub(super) fn length(&self) -> usize {
        self.body.len()
    }

    pub(super) fn header(&self, name: &str) -> Option<&str> {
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
    /// A fault for the next request, or for the next one of a path, or for
    /// the next upload of the file with a sum.
    faults: VecDeque<(For, Fault)>,
    requests: Vec<Request>,
    assets: Vec<Asset>,
    albums: Vec<Album>,
    /// The files of each stack, the one on top first.
    stacks: Vec<Vec<String>>,
    /// The name of a file the server always fails on, and how often it did.
    stumbling: Option<String>,
    stumbled: usize,
    /// The sums of the uploads under way, the most of them at once, and
    /// whether two of the same file ever were.
    under_way: Vec<String>,
    most: usize,
    same: bool,
    /// The uploads wait for each other, two by two, before any of their
    /// bytes is taken; so many came.
    pairs: bool,
    came: usize,
}

/// Which request a fault is for.
#[derive(Debug)]
enum For {
    Any,
    Path(String),
    Upload(String),
}

/// The state, and what tells that another upload came.
#[derive(Clone)]
struct Shared {
    state: Arc<Mutex<State>>,
    came: Arc<Condvar>,
}

pub(super) struct FakeImmich {
    port: u16,
    shared: Shared,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl FakeImmich {
    pub(super) fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = State {
            key: KEY.to_owned(),
            permissions: vec!["all".to_owned()],
            version: (3, 4),
            faults: VecDeque::new(),
            requests: Vec::new(),
            assets: Vec::new(),
            albums: Vec::new(),
            stacks: Vec::new(),
            stumbling: None,
            stumbled: 0,
            under_way: Vec::new(),
            most: 0,
            same: false,
            pairs: false,
            came: 0,
        };
        let shared = Shared {
            state: Arc::new(Mutex::new(state)),
            came: Arc::default(),
        };
        let stop = Arc::new(AtomicBool::new(false));
        let thread = std::thread::spawn({
            let (shared, stop) = (shared.clone(), stop.clone());
            move || {
                std::thread::scope(|scope| {
                    for stream in listener.incoming() {
                        if stop.load(Ordering::Relaxed) {
                            break;
                        }
                        if let Ok(stream) = stream {
                            // A client that breaks off is no failure here.
                            scope.spawn(|| drop(serve(&shared, stream)));
                        }
                    }
                });
            }
        });
        Self {
            port,
            shared,
            stop,
            thread: Some(thread),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.shared.state.lock().unwrap()
    }

    pub(super) fn address(&self) -> Address {
        Address::parse(&format!("http://127.0.0.1:{}", self.port)).unwrap()
    }

    pub(super) fn set_key(&self, key: &str) {
        key.clone_into(&mut self.state().key);
    }

    pub(super) fn set_permissions(&self, permissions: &[&str]) {
        self.state().permissions = permissions.iter().map(|p| (*p).to_owned()).collect();
    }

    pub(super) fn set_version(&self, major: u32, minor: u32) {
        self.state().version = (major, minor);
    }

    /// The next request fails.
    pub(super) fn fail_next(&self, fault: Fault) {
        self.state().faults.push_back((For::Any, fault));
    }

    /// The next request for `path` fails.
    pub(super) fn fail_at(&self, path: &str, fault: Fault) {
        let entry = (For::Path(path.to_owned()), fault);
        self.state().faults.push_back(entry);
    }

    /// The next upload of the file with the sum `sha1` fails.
    pub(super) fn fail_upload(&self, sha1: &str, fault: Fault) {
        let entry = (For::Upload(sha1.to_owned()), fault);
        self.state().faults.push_back(entry);
    }

    /// From now on an upload is taken only once another one came, two by
    /// two; one left alone for a while is taken then.
    pub(super) fn pair_uploads(&self) {
        self.state().pairs = true;
    }

    /// The most uploads that were under way at once.
    pub(super) fn most_at_once(&self) -> usize {
        self.state().most
    }

    /// Two uploads of the same file were under way at once.
    pub(super) fn had_the_same_twice(&self) -> bool {
        self.state().same
    }

    /// The server answers 500 to every upload of the file `name`.
    pub(super) fn stumble_over(&self, name: &str) {
        self.state().stumbling = Some(name.to_owned());
    }

    /// How often it did.
    pub(super) fn stumbled(&self) -> usize {
        self.state().stumbled
    }

    /// The files the server has.
    pub(super) fn assets(&self) -> Vec<Asset> {
        self.state().assets.clone()
    }

    pub(super) fn albums(&self) -> Vec<Album> {
        self.state().albums.clone()
    }

    /// The files of each stack, the one on top first.
    pub(super) fn stacks(&self) -> Vec<Vec<String>> {
        self.state().stacks.clone()
    }

    /// The person takes every stack apart.
    pub(super) fn unstack(&self) {
        self.state().stacks.clear();
    }

    /// The server has an album made on this day.
    pub(super) fn has_album(&self, name: &str, created: &str, owned: bool) {
        let mut state = self.state();
        let id = format!("album-{}", state.albums.len() + 1);
        state.albums.push(Album {
            id,
            name: name.to_owned(),
            created: created.to_owned(),
            owned,
            assets: Vec::new(),
        });
    }

    /// The file is not on the server any more.
    pub(super) fn loses(&self, asset: &str) {
        self.state().assets.retain(|a| a.id != asset);
    }

    /// The server has a file with this sum, maybe in its trash.
    pub(super) fn has(&self, sha1: &str, trashed: bool) {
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

    /// The files with this sum are restored from the trash.
    pub(super) fn restore(&self, sha1: &str) {
        let mut state = self.state();
        for asset in state.assets.iter_mut().filter(|asset| asset.sha1 == sha1) {
            asset.trashed = false;
        }
    }

    /// The requests so far.
    pub(super) fn requests(&self) -> Vec<Request> {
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

/// An upload under way, from its head to its answer.
struct UnderWay<'a> {
    shared: &'a Shared,
    sha1: String,
}

impl<'a> UnderWay<'a> {
    /// Waits for the other one of its pair when uploads go in pairs.
    fn new(shared: &'a Shared, sha1: String) -> Self {
        let mut state = shared.state.lock().unwrap();
        state.same |= state.under_way.contains(&sha1);
        state.under_way.push(sha1.clone());
        state.most = state.most.max(state.under_way.len());
        state.came += 1;
        if state.pairs {
            let pair = state.came.next_multiple_of(2);
            shared.came.notify_all();
            drop(
                (shared.came)
                    .wait_timeout_while(state, PAIR, |state| state.came < pair)
                    .unwrap(),
            );
        }
        Self { shared, sha1 }
    }
}

impl Drop for UnderWay<'_> {
    fn drop(&mut self) {
        let mut state = self.shared.state.lock().unwrap();
        if let Some(at) = state.under_way.iter().position(|s| *s == self.sha1) {
            state.under_way.remove(at);
        }
    }
}

/// The sum in the boundary of an upload, known before its body.
fn sum_of(request: &Request) -> Option<String> {
    let (_, sha1) = request.header("content-type")?.split_once("harvest-")?;
    (request.path == UPLOAD).then(|| sha1.to_owned())
}

fn serve(shared: &Shared, mut stream: TcpStream) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let mut words = line.split(' ').map(str::to_owned);
    let (Some(method), Some(path)) = (words.next(), words.next()) else {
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
        method,
        path,
        headers,
        body: Vec::new(),
    };
    let length: u64 = request
        .header("content-length")
        .and_then(|n| n.parse().ok())
        .unwrap_or(0);
    let sha1 = sum_of(&request);
    let fault = {
        let mut state = shared.state.lock().unwrap();
        (state.faults.iter())
            .position(|(to, _)| match to {
                For::Any => true,
                For::Path(path) => *path == request.path,
                For::Upload(of) => sha1.as_ref() == Some(of),
            })
            .and_then(|i| state.faults.remove(i))
            .map(|(_, fault)| fault)
    };
    let under_way = sha1.map(|sha1| UnderWay::new(shared, sha1));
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

    let (status, extra, answer) = {
        let mut state = shared.state.lock().unwrap();
        state.requests.push(request.clone());
        match fault {
            Some(Fault::Cut | Fault::CutAfter(_)) => return Ok(()),
            Some(Fault::Status(status, body)) => (status, String::new(), body.to_owned()),
            Some(Fault::RetryAfter(status, seconds)) => {
                (status, format!("retry-after: {seconds}\r\n"), String::new())
            }
            Some(Fault::Redirect(status, to)) => {
                (status, format!("location: {to}\r\n"), String::new())
            }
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
            Some(Fault::Waits(set)) => {
                let (status, body) = answer(&mut state, &request);
                drop(state);
                for _ in 0..2_000 {
                    if set.load(Ordering::Relaxed) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                (status, String::new(), body)
            }
            Some(Fault::Stops(..)) | None => {
                let (status, body) = answer(&mut state, &request);
                (status, String::new(), body)
            }
        }
    };
    // Before the app knows: its next upload may come at once.
    drop(under_way);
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
        "/api/stacks" if !may("stack.create") => refused("stack.create"),
        "/api/stacks" => stack(state, &request.body),
        path if path.starts_with("/api/albums") => {
            let permission = match request.method.as_str() {
                "GET" => "album.read",
                "POST" => "album.create",
                _ => "albumAsset.create",
            };
            if !may(permission) {
                return refused(permission);
            }
            match path
                .strip_prefix("/api/albums/")
                .and_then(|p| p.strip_suffix("/assets"))
            {
                Some(id) => add(state, id, &request.body),
                None if request.method == "POST" => make_album(state, &request.body),
                None => (200, albums(state, path)),
            }
        }
        _ => (404, r#"{"message":"Not Found"}"#.to_owned()),
    }
}

/// The albums that a question asks for, by their owner and their name.
fn albums(state: &State, path: &str) -> String {
    let query = path.split_once('?').map_or("", |(_, query)| query);
    let asked = |name: &str| {
        query
            .split('&')
            .find_map(|part| part.strip_prefix(name)?.strip_prefix('='))
            .map(|value| {
                gtk::glib::Uri::unescape_string(value, None)
                    .unwrap()
                    .to_string()
            })
    };
    let owned = asked("isOwned").map(|value| value == "true");
    let name = asked("name");
    let found: Vec<serde_json::Value> = state
        .albums
        .iter()
        .filter(|a| owned.is_none_or(|owned| a.owned == owned))
        // As a server that does not tell the case of letters apart.
        .filter(|a| {
            name.as_ref()
                .is_none_or(|n| n.to_lowercase() == a.name.to_lowercase())
        })
        .map(album_json)
        .collect();
    serde_json::Value::Array(found).to_string()
}

fn album_json(album: &Album) -> serde_json::Value {
    serde_json::json!({
        "id": album.id, "albumName": album.name, "createdAt": album.created, "assetCount": 0
    })
}

fn make_album(state: &mut State, body: &[u8]) -> (u16, String) {
    let asked: serde_json::Value = serde_json::from_slice(body).unwrap();
    let album = Album {
        id: format!("album-{}", state.albums.len() + 1),
        name: asked["albumName"].as_str().unwrap().to_owned(),
        created: "2026-11-30T12:00:00.000Z".to_owned(),
        owned: true,
        assets: Vec::new(),
    };
    let told = album_json(&album).to_string();
    state.albums.push(album);
    (201, told)
}

/// Makes a stack, the first file on top. As Immich does, it takes the files
/// of a stack that has one of them along, and refuses none.
fn stack(state: &mut State, body: &[u8]) -> (u16, String) {
    let asked: serde_json::Value = serde_json::from_slice(body).unwrap();
    let mut files: Vec<String> = (asked["assetIds"].as_array().unwrap().iter())
        .map(|id| id.as_str().unwrap().to_owned())
        .collect();
    let there = |id: &String| state.assets.iter().any(|a| a.id == *id);
    if files.len() < 2 || !files.iter().all(there) {
        return (
            400,
            r#"{"message":"Not found or no asset.update access","statusCode":400}"#.to_owned(),
        );
    }
    let (changed, rest) = (state.stacks.drain(..))
        .partition::<Vec<_>, _>(|stack| stack.iter().any(|id| files.contains(id)));
    state.stacks = rest;
    for id in changed.into_iter().flatten() {
        if !files.contains(&id) {
            files.push(id);
        }
    }
    let told = serde_json::json!({ "id": "stack-1", "primaryAssetId": files[0], "assets": [] });
    state.stacks.push(files);
    (201, told.to_string())
}

/// Adds files to an album, and says what became of each.
fn add(state: &mut State, id: &str, body: &[u8]) -> (u16, String) {
    let asked: serde_json::Value = serde_json::from_slice(body).unwrap();
    let there: Vec<String> = state.assets.iter().map(|a| a.id.clone()).collect();
    let Some(album) = state.albums.iter_mut().find(|a| a.id == id && a.owned) else {
        return (400, r#"{"message":"Not found or no access"}"#.to_owned());
    };
    let added: Vec<serde_json::Value> = asked["ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|asset| {
            let asset = asset.as_str().unwrap();
            let error = if album.assets.iter().any(|a| a == asset) {
                Some("duplicate")
            } else if there.iter().any(|a| a == asset) {
                album.assets.push(asset.to_owned());
                None
            } else {
                Some("no_permission")
            };
            match error {
                Some(error) => serde_json::json!({ "id": asset, "success": false, "error": error }),
                None => serde_json::json!({ "id": asset, "success": true }),
            }
        })
        .collect();
    (200, serde_json::Value::Array(added).to_string())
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
        } else if name == "sidecarData" && fields.iter().any(|(n, _)| n == "filename") {
            // It takes the name of the photo for that of the sidecar.
            return (
                400,
                r#"{"message":"Unsupported file type a.JPG"}"#.to_owned(),
            );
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
