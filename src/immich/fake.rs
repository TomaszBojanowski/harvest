// SPDX-License-Identifier: GPL-3.0-or-later

//! An Immich server for the tests: what the app asks of one, in memory, on
//! a port of this computer, with a request made to fail when a test asks.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;

use super::Address;

/// The key the server takes.
pub const KEY: &str = "good-key";

/// What happens to a request instead of its answer.
#[derive(Clone, Debug)]
pub enum Fault {
    /// This status, with this body.
    Status(u16, &'static str),
    /// A redirect with this status to this address.
    Redirect(u16, String),
    /// The connection closes before any answer.
    Cut,
}

/// A request as it came.
#[derive(Clone, Debug)]
pub struct Request {
    pub path: String,
    headers: Vec<(String, String)>,
}

impl Request {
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
    let request = Request { path, headers };
    let length = request
        .header("content-length")
        .and_then(|n| n.parse().ok())
        .unwrap_or(0);
    let mut body = Vec::new();
    reader.take(length).read_to_end(&mut body)?;

    let mut state = state.lock().unwrap();
    state.requests.push(request.clone());
    let fault = state
        .faults
        .iter()
        .position(|(path, _)| path.as_ref().is_none_or(|p| *p == request.path))
        .and_then(|i| state.faults.remove(i))
        .map(|(_, fault)| fault);
    let (status, extra, answer) = match fault {
        Some(Fault::Cut) => return Ok(()),
        Some(Fault::Status(status, body)) => (status, String::new(), body.to_owned()),
        Some(Fault::Redirect(status, to)) => (status, format!("location: {to}\r\n"), String::new()),
        None => {
            let (status, body) = answer(&state, &request);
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
fn answer(state: &State, request: &Request) -> (u16, String) {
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
        _ => (404, r#"{"message":"Not Found"}"#.to_owned()),
    }
}
