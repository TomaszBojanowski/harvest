// SPDX-License-Identifier: GPL-3.0-or-later

//! The requests to an Immich server. They block: a thread makes them.
//!
//! Only the certificates the system trusts are trusted (D52). A redirect is
//! never followed, as the key would go with it: another host gets nothing
//! (D53).

use std::fmt;
use std::time::{Duration, UNIX_EPOCH};

use gtk::glib;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use ureq::http::Response;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use ureq::typestate::WithBody;
use ureq::{Agent, Body, RequestBuilder};

use super::multipart::{Body as UploadBody, Broken, Watch};
use super::{Address, ApiKey};
use crate::config::VERSION;
use crate::db::Upload;

/// The oldest server whose API the app knows (D52).
const OLDEST: Version = Version { major: 3, minor: 0 };
/// How long a connection may take.
const CONNECT: Duration = Duration::from_secs(10);
/// How long a server may say or take nothing.
const SILENCE: Duration = Duration::from_secs(60);
/// The longest a question may take, the answer with it.
const QUESTION: Duration = Duration::from_secs(30);
/// How long a server may take to answer an upload: it sums the file first.
const ANSWER: Duration = Duration::from_secs(300);
/// The largest answer that is read.
const MAX_ANSWER: u64 = 4 << 20;
/// The header of the key.
const KEY_HEADER: &str = "x-api-key";
/// The permission an upload needs, and the one that stands for all.
const UPLOAD: &str = "asset.upload";
const ALL: &str = "all";
const READ_USER: &str = "user.read";
/// The permissions an album needs besides.
const FOR_ALBUM: [&str; 3] = ["album.read", "album.create", "albumAsset.create"];
/// The one a stack needs.
const FOR_STACK: [&str; 1] = ["stack.create"];

/// The version of a server.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
pub(crate) struct Version {
    pub(crate) major: u32,
    pub(crate) minor: u32,
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

/// What went wrong with a request. None of it has the key in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ImmichError {
    /// No answer: no network, no such host, a connection refused, broken
    /// off or too slow.
    Unreachable(String),
    /// The system does not trust the certificate of the server.
    Certificate(String),
    /// The server sends to another address, which is not asked.
    Redirected(String),
    /// What answers is no Immich server.
    NotImmich(String),
    /// The server is older than the app knows.
    TooOld(Version),
    /// 401.
    BadKey,
    /// 403: the permission the key does not have.
    MissingPermission(String),
    /// The server cannot answer now, and may say when it can.
    Busy {
        status: u16,
        retry_after: Option<Duration>,
    },
    /// The account or the server has no room.
    NoSpace,
    /// Any other refusal.
    Refused { status: u16, message: String },
}

impl fmt::Display for ImmichError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreachable(why) => write!(f, "no answer: {why}"),
            Self::Certificate(why) => write!(f, "the certificate is not trusted: {why}"),
            Self::Redirected(to) => write!(f, "redirected to {to}"),
            Self::NotImmich(why) => write!(f, "not an Immich server: {why}"),
            Self::TooOld(version) => write!(f, "Immich {version} is older than {OLDEST}"),
            Self::BadKey => f.write_str("the key is not accepted"),
            Self::MissingPermission(name) => write!(f, "the key lacks the permission {name}"),
            Self::Busy { status, .. } => write!(f, "the server is busy: {status}"),
            Self::NoSpace => f.write_str("there is no room on the server"),
            Self::Refused { status, message } => write!(f, "refused: {status} {message}"),
        }
    }
}

/// What a check of a connection found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Connection {
    /// “3.4.2”.
    pub(crate) version: String,
    /// The name of the account, when the key may read it.
    pub(crate) account: Option<String>,
}

#[derive(Deserialize)]
struct Ping {
    res: String,
}

#[derive(Deserialize)]
struct ServerVersion {
    #[serde(flatten)]
    version: Version,
    patch: u32,
}

#[derive(Deserialize)]
struct KeyFacts {
    permissions: Vec<String>,
}

#[derive(Deserialize)]
struct User {
    name: String,
}

/// What the server says of a file it is asked about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Known {
    /// It does not have it.
    New,
    /// It has it, as this asset, maybe in its trash.
    There { asset: String, trashed: bool },
    /// It takes no files of this kind.
    Unsupported,
}

/// What became of a file that was to be added to an album.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Added {
    /// It is in the album, maybe was before.
    Yes,
    /// The server does not have it any more, or not for this account.
    Gone,
    /// Why not.
    No(String),
}

/// A file the server took.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Sent {
    pub(crate) asset: String,
    /// It had it before.
    pub(crate) already: bool,
}

/// Why a file was not uploaded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum NotSent {
    /// The copy on disk, or a stop.
    Copy(Broken),
    Server(ImmichError),
}

#[derive(Serialize)]
struct Asked<'a> {
    assets: Vec<AskedFile<'a>>,
}

#[derive(Serialize)]
struct AskedFile<'a> {
    id: String,
    checksum: &'a str,
}

#[derive(Deserialize)]
struct Told {
    results: Vec<ToldFile>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ToldFile {
    id: String,
    action: String,
    reason: Option<String>,
    asset_id: Option<String>,
    #[serde(default)]
    is_trashed: Option<bool>,
}

#[derive(Deserialize)]
struct Taken {
    id: String,
    status: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Album {
    id: String,
    album_name: String,
    created_at: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NewAlbum<'a> {
    album_name: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NewStack<'a> {
    /// The first of them is on top.
    asset_ids: [&'a str; 2],
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stack {
    primary_asset_id: String,
}

#[derive(Serialize)]
struct Ids<'a> {
    ids: &'a [&'a str],
}

#[derive(Deserialize)]
struct AddedFile {
    id: String,
    success: bool,
    error: Option<String>,
}

/// What Immich says when it refuses.
#[derive(Deserialize)]
struct Refusal {
    message: serde_json::Value,
}

/// A server and the key of an account on it.
pub(crate) struct Client {
    agent: Agent,
    address: Address,
    key: ApiKey,
}

impl Client {
    pub(crate) fn new(address: Address, key: ApiKey) -> Self {
        Self::with_silence(address, key, SILENCE)
    }

    /// A client that waits so long for a server that says nothing, except
    /// for its answer to an upload.
    fn with_silence(address: Address, key: ApiKey, silence: Duration) -> Self {
        let agent = Agent::config_builder()
            .tls_config(
                TlsConfig::builder()
                    .provider(TlsProvider::NativeTls)
                    .root_certs(RootCerts::PlatformVerifier)
                    .build(),
            )
            .https_only(address.is_encrypted())
            // The addresses of the settings are asked, nothing in between.
            .proxy(None)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .http_status_as_error(false)
            .user_agent(format!("Harvest/{VERSION}"))
            .timeout_connect(Some(CONNECT))
            .timeout_per_read(Some(silence))
            .timeout_per_write(Some(silence))
            .build()
            .into();
        Self {
            agent,
            address,
            key,
        }
    }

    /// Whether the server is there, is an Immich the app knows, and takes
    /// uploads with the key, into an `album` and with `stacks` too when
    /// they are set.
    pub(crate) fn check(&self, album: bool, stacks: bool) -> Result<Connection, ImmichError> {
        let ping: Ping = self.get("/server/ping", false)?;
        if ping.res != "pong" {
            return Err(ImmichError::NotImmich(ping.res));
        }
        let version = self.version()?;
        let facts: KeyFacts = self.get("/api-keys/me", true)?;
        let may = |permission: &str| {
            facts
                .permissions
                .iter()
                .any(|p| p == ALL || p == permission)
        };
        let for_album = if album { &FOR_ALBUM[..] } else { &[] };
        let for_stack = if stacks { &FOR_STACK[..] } else { &[] };
        let missing = std::iter::once(&UPLOAD)
            .chain(for_album)
            .chain(for_stack)
            .find(|p| !may(p));
        if let Some(permission) = missing {
            return Err(ImmichError::MissingPermission((*permission).to_owned()));
        }
        let account = if may(READ_USER) {
            Some(self.get::<User>("/users/me", true)?.name)
        } else {
            None
        };
        Ok(Connection { version, account })
    }

    /// The version of the server, when the app knows its API.
    pub(crate) fn version(&self) -> Result<String, ImmichError> {
        let server: ServerVersion = self.get("/server/version", false)?;
        if server.version < OLDEST {
            return Err(ImmichError::TooOld(server.version));
        }
        Ok(format!("{}.{}", server.version, server.patch))
    }

    /// What the server knows of the files with these sums, in their order.
    pub(crate) fn known(&self, sums: &[&str]) -> Result<Vec<Known>, ImmichError> {
        let asked = Asked {
            assets: sums
                .iter()
                .enumerate()
                .map(|(i, checksum)| AskedFile {
                    id: i.to_string(),
                    checksum,
                })
                .collect(),
        };
        let path = self.address.api("/assets/bulk-upload-check");
        let told: Told = self.send(self.agent.post(path), &asked)?;
        let mut known: Vec<Option<Known>> = vec![None; sums.len()];
        for file in told.results {
            let place = file.id.parse().ok().and_then(|i: usize| known.get_mut(i));
            if let Some(place) = place {
                *place = known_of(file);
            }
        }
        known
            .into_iter()
            .collect::<Option<_>>()
            .ok_or_else(|| ImmichError::NotImmich("a file is missing in the answer".to_owned()))
    }

    /// The album of the account with this name, the oldest of several; made
    /// when there is none.
    pub(crate) fn album(&self, name: &str) -> Result<String, ImmichError> {
        let asked = glib::Uri::escape_string(name, None, false);
        let albums: Vec<Album> = self.get(&format!("/albums?isOwned=true&name={asked}"), true)?;
        let oldest = albums
            .into_iter()
            .filter(|album| album.album_name == name)
            .min_by(|a, b| (&a.created_at, &a.id).cmp(&(&b.created_at, &b.id)));
        if let Some(album) = oldest {
            return Ok(album.id);
        }
        let made: Album = self.send(
            self.agent.post(self.address.api("/albums")),
            &NewAlbum { album_name: name },
        )?;
        Ok(made.id)
    }

    /// Adds files of the server to an album, what became of each in their
    /// order.
    pub(crate) fn add_to_album(
        &self,
        album: &str,
        assets: &[&str],
    ) -> Result<Vec<Added>, ImmichError> {
        let path = self.address.api(&format!("/albums/{album}/assets"));
        let added: Vec<AddedFile> = self.send(self.agent.put(path), &Ids { ids: assets })?;
        let of = |asset: &&str| {
            let file = added.iter().find(|file| file.id == **asset)?;
            Some(match file.error.as_deref() {
                _ if file.success => Added::Yes,
                Some("duplicate") => Added::Yes,
                Some("not_found" | "no_permission") => Added::Gone,
                error => Added::No(error.unwrap_or("unknown").to_owned()),
            })
        };
        assets
            .iter()
            .map(of)
            .collect::<Option<_>>()
            .ok_or_else(|| ImmichError::NotImmich("a file is missing in the answer".to_owned()))
    }

    /// Makes a stack of two files of the server, `top` on top. Files that
    /// are in a stack already are not refused: that stack changes.
    pub(crate) fn stack(&self, top: &str, other: &str) -> Result<(), ImmichError> {
        let asset_ids = [top, other];
        let path = self.address.api("/stacks");
        let made: Stack = self.send(self.agent.post(path), &NewStack { asset_ids })?;
        if made.primary_asset_id == top {
            Ok(())
        } else {
            Err(ImmichError::NotImmich(
                "another file is on top of the stack".to_owned(),
            ))
        }
    }

    /// Uploads a copy, byte for byte, unless `watch` stops it.
    pub(crate) fn upload(&self, upload: &Upload, watch: &dyn Watch) -> Result<Sent, NotSent> {
        let name = upload
            .copy
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let modified = modified(upload).ok_or(NotSent::Copy(Broken::Missing))?;
        let fields = [
            ("fileCreatedAt", modified.as_str()),
            ("fileModifiedAt", modified.as_str()),
            ("filename", name.as_str()),
        ];
        let mut body = UploadBody::new(
            &fields,
            &name,
            &upload.copy,
            upload.size,
            &upload.sha1,
            watch,
        )
        .map_err(NotSent::Copy)?;
        let response = self
            .agent
            .post(self.address.api("/assets"))
            .header(KEY_HEADER, self.key.secret())
            .header("content-length", body.length())
            .content_type(body.content_type())
            // A server that will not take it says so before a film is sent.
            .header("expect", "100-continue")
            .config()
            .timeout_recv_response(Some(ANSWER))
            // The shorter of the two counts.
            .timeout_per_read(Some(ANSWER))
            .build()
            .send(ureq::SendBody::from_reader(&mut body));
        match (response, body.broken()) {
            (_, Some(broken)) => Err(NotSent::Copy(broken)),
            (Err(e), None) => Err(NotSent::Server(failed(&e))),
            (Ok(response), None) => {
                let taken: Taken = answer(response).map_err(NotSent::Server)?;
                Ok(Sent {
                    asset: taken.id,
                    already: taken.status == "duplicate",
                })
            }
        }
    }

    /// Sends `body` with the key.
    fn send<T: DeserializeOwned>(
        &self,
        request: RequestBuilder<WithBody>,
        body: &impl Serialize,
    ) -> Result<T, ImmichError> {
        let body = serde_json::to_string(body).expect("strings and numbers");
        let response = request
            .header(KEY_HEADER, self.key.secret())
            .content_type("application/json")
            .config()
            .timeout_global(Some(QUESTION))
            .build()
            .send(body)
            .map_err(|e| failed(&e))?;
        answer(response)
    }

    /// Asks `path` of the API, with the key only where it needs one.
    fn get<T: DeserializeOwned>(&self, path: &str, with_key: bool) -> Result<T, ImmichError> {
        let mut request = self.agent.get(self.address.api(path));
        if with_key {
            request = request.header(KEY_HEADER, self.key.secret());
        }
        let response = request
            .config()
            .timeout_global(Some(QUESTION))
            .build()
            .call()
            .map_err(|e| failed(&e))?;
        answer(response)
    }
}

/// What the server says of a file.
fn known_of(told: ToldFile) -> Option<Known> {
    match (told.action.as_str(), told.reason.as_deref(), told.asset_id) {
        ("accept", _, _) => Some(Known::New),
        ("reject", Some("duplicate"), Some(asset)) => Some(Known::There {
            asset,
            trashed: told.is_trashed.unwrap_or(false),
        }),
        ("reject", Some("unsupported-format"), _) => Some(Known::Unsupported),
        _ => None,
    }
}

/// When the copy was modified, in UTC, as the server wants it.
fn modified(upload: &Upload) -> Option<String> {
    let time = std::fs::metadata(&upload.copy).ok()?.modified().ok()?;
    let since = time.duration_since(UNIX_EPOCH).ok()?;
    let seconds = i64::try_from(since.as_secs()).ok()?;
    let utc = glib::DateTime::from_unix_utc(seconds).ok()?;
    let text = utc.format("%Y-%m-%dT%H:%M:%S").ok()?;
    Some(format!("{text}.{:03}Z", since.subsec_millis()))
}

/// What a request that got no answer says.
fn failed(error: &ureq::Error) -> ImmichError {
    match error {
        ureq::Error::NativeTls(e) if e.to_string().contains("certificate") => {
            ImmichError::Certificate(e.to_string())
        }
        e => ImmichError::Unreachable(e.to_string()),
    }
}

/// The answer of a server, or why it refused.
fn answer<T: DeserializeOwned>(mut response: Response<Body>) -> Result<T, ImmichError> {
    let status = response.status();
    if status.is_redirection() {
        let to = response
            .headers()
            .get("location")
            .and_then(|to| to.to_str().ok())
            .unwrap_or_default();
        return Err(ImmichError::Redirected(to.to_owned()));
    }
    let retry_after = response
        .headers()
        .get("retry-after")
        .and_then(|after| after.to_str().ok())
        .and_then(|after| after.parse().ok())
        .map(Duration::from_secs);
    let body = response
        .body_mut()
        .with_config()
        .limit(MAX_ANSWER)
        .read_to_string()
        .map_err(|e| failed(&e))?;
    if status.is_success() {
        return serde_json::from_str(&body).map_err(|e| ImmichError::NotImmich(e.to_string()));
    }
    Err(refusal(status.as_u16(), retry_after, &body))
}

/// Why a server refused with `status` and `body`.
fn refusal(status: u16, retry_after: Option<Duration>, body: &str) -> ImmichError {
    let message = serde_json::from_str::<Refusal>(body)
        .map(|r| match r.message {
            serde_json::Value::String(text) => text,
            other => other.to_string(),
        })
        .unwrap_or_default();
    match status {
        401 => ImmichError::BadKey,
        403 => {
            let name = message.rsplit(": ").next().unwrap_or_default();
            ImmichError::MissingPermission(name.to_owned())
        }
        // A proxy or another program answers with a page of its own.
        404 | 405 => ImmichError::NotImmich(status.to_string()),
        507 => ImmichError::NoSpace,
        400 if message.to_lowercase().contains("quota") => ImmichError::NoSpace,
        408 | 425 | 429 | 500..=599 => ImmichError::Busy {
            status,
            retry_after,
        },
        _ => ImmichError::Refused { status, message },
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};

    use sha1::{Digest, Sha1};

    use super::*;
    use crate::copy::hex;
    use crate::immich::fake::{FakeImmich, Fault, KEY};
    use crate::test_env;
    use crate::testutil::TestDir;

    struct Unwatched;

    impl Watch for Unwatched {
        fn stops(&self) -> bool {
            false
        }

        fn sent(&self, _: u64) {}
    }

    fn client(server: &FakeImmich) -> Client {
        Client::new(server.address(), ApiKey::new(KEY).unwrap())
    }

    #[test]
    fn a_connection_tells_the_version_and_the_account() {
        let server = FakeImmich::start();
        assert_eq!(
            client(&server).check(false, false),
            Ok(Connection {
                version: "3.4.2".to_owned(),
                account: Some("Anna".to_owned())
            })
        );
        // The key only where it is needed.
        let asked: Vec<(String, bool)> = server
            .requests()
            .iter()
            .map(|r| (r.path.clone(), r.header("x-api-key") == Some(KEY)))
            .collect();
        assert_eq!(
            asked,
            [
                ("/api/server/ping".to_owned(), false),
                ("/api/server/version".to_owned(), false),
                ("/api/api-keys/me".to_owned(), true),
                ("/api/users/me".to_owned(), true),
            ]
        );
    }

    #[test]
    fn a_key_without_the_name_of_the_account_is_enough() {
        let server = FakeImmich::start();
        server.set_permissions(&["asset.upload"]);
        let connection = client(&server).check(false, false).unwrap();
        assert_eq!(connection.account, None);
        server.set_permissions(&["all"]);
        let connection = client(&server).check(false, false).unwrap();
        assert_eq!(connection.account.as_deref(), Some("Anna"));
    }

    #[test]
    fn an_album_needs_its_permissions() {
        let server = FakeImmich::start();
        let mut has = vec!["asset.upload"];
        for missing in FOR_ALBUM {
            server.set_permissions(&has);
            let error = ImmichError::MissingPermission(missing.to_owned());
            assert_eq!(client(&server).check(true, false), Err(error));
            assert!(client(&server).check(false, false).is_ok());
            has.push(missing);
        }
        server.set_permissions(&has);
        assert!(client(&server).check(true, false).is_ok());
    }

    #[test]
    fn a_stack_needs_its_permission() {
        let server = FakeImmich::start();
        server.set_permissions(&["asset.upload"]);
        let missing = ImmichError::MissingPermission("stack.create".to_owned());
        assert_eq!(client(&server).check(false, true), Err(missing.clone()));
        assert!(client(&server).check(false, false).is_ok());
        assert_eq!(client(&server).stack("asset-1", "asset-2"), Err(missing));
        server.set_permissions(&["asset.upload", "stack.create"]);
        assert!(client(&server).check(false, true).is_ok());
    }

    #[test]
    fn a_connection_that_cannot_work_says_why() {
        let server = FakeImmich::start();
        let wrong = Client::new(server.address(), ApiKey::new("wrong").unwrap());
        assert_eq!(wrong.check(false, false), Err(ImmichError::BadKey));
        server.set_permissions(&["user.read"]);
        let missing = ImmichError::MissingPermission("asset.upload".to_owned());
        assert_eq!(client(&server).check(false, false), Err(missing.clone()));
        server.set_permissions(&["all"]);

        let check = |fault: Fault| {
            server.fail_next(fault);
            client(&server).check(false, false).unwrap_err()
        };
        let body = r#"{"message":"Missing required permission: asset.upload","statusCode":403}"#;
        assert_eq!(check(Fault::Status(403, body)), missing);
        assert!(matches!(
            check(Fault::Status(404, "<html>")),
            ImmichError::NotImmich(_)
        ));
        assert!(matches!(
            check(Fault::Status(200, "<html>a page</html>")),
            ImmichError::NotImmich(_)
        ));
        assert!(matches!(
            check(Fault::Status(200, r#"{"res":"hello"}"#)),
            ImmichError::NotImmich(_)
        ));
        for status in [408, 429, 500, 502, 503] {
            let busy = ImmichError::Busy {
                status,
                retry_after: None,
            };
            assert_eq!(check(Fault::Status(status, "")), busy);
        }
        assert!(matches!(
            check(Fault::Cut),
            ImmichError::Unreachable(_) | ImmichError::NotImmich(_)
        ));
        server.set_version(2, 7);
        assert_eq!(
            client(&server).check(false, false),
            Err(ImmichError::TooOld(Version { major: 2, minor: 7 }))
        );
        let gone = server.address();
        drop(server);
        let client = Client::new(gone, ApiKey::new(KEY).unwrap());
        assert!(matches!(
            client.check(false, false),
            Err(ImmichError::Unreachable(_))
        ));
    }

    /// The server sums a file before it answers, for longer than it may be
    /// silent otherwise.
    #[test]
    fn a_slow_answer_to_an_upload_is_waited_for() {
        let dir = TestDir::new();
        let server = FakeImmich::start();
        let silence = Duration::from_millis(500);
        let client = Client::with_silence(server.address(), ApiKey::new(KEY).unwrap(), silence);
        let upload = Upload {
            file: 1,
            import: 1,
            destination: dir.path().to_owned(),
            copy: dir.write("a.JPG", b"photo"),
            size: 5,
            sha1: hex(&Sha1::digest(b"photo")),
            tries: 0,
            tried_at: None,
        };
        server.fail_at("/api/assets", Fault::Slow(silence * 3));
        let sent = client.upload(&upload, &Unwatched);
        assert!(sent.is_ok(), "{sent:?}");
        server.fail_at("/api/server/version", Fault::Slow(silence * 3));
        assert!(matches!(client.version(), Err(ImmichError::Unreachable(_))));
    }

    /// The key goes to the address of the settings only (D53).
    #[test]
    fn a_redirect_is_not_followed_and_another_host_gets_nothing() {
        let server = FakeImmich::start();
        let other = FakeImmich::start();
        // The last one on the same host: the key would go along as well.
        let targets = [
            format!("{}/api/api-keys/me", other.address().as_str()),
            "https://evil.example.org/api/api-keys/me".to_owned(),
            format!("{}/api/users/me", server.address().as_str()),
        ];
        for status in [301, 302, 303, 307, 308] {
            for target in &targets {
                server.fail_at("/api/api-keys/me", Fault::Redirect(status, target.clone()));
                assert_eq!(
                    client(&server).check(false, false),
                    Err(ImmichError::Redirected(target.clone())),
                    "{status}"
                );
            }
        }
        assert!(other.requests().is_empty(), "{:?}", other.requests());
        assert!(server.requests().iter().all(|r| r.path != "/api/users/me"));
    }

    /// Only the certificates the system trusts (D52): one it does not know
    /// is an error, and nothing is sent over the connection.
    #[test]
    fn a_certificate_the_system_does_not_trust_is_refused() {
        let dir = TestDir::new();
        let (key, cert) = (dir.path().join("key.pem"), dir.path().join("cert.pem"));
        let made = Command::new("openssl")
            .args([
                "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2",
            ])
            .args(["-subj", "/CN=localhost"])
            .args(["-addext", "subjectAltName=DNS:localhost"])
            .arg("-keyout")
            .arg(&key)
            .arg("-out")
            .arg(&cert)
            .stderr(Stdio::null())
            .status();
        if !made.is_ok_and(|status| status.success()) {
            let test = "a_certificate_the_system_does_not_trust_is_refused";
            test_env::skip(test, "openssl cannot make a certificate");
            return;
        }
        let mut server = Command::new("openssl")
            .args(["s_server", "-www", "-accept", "127.0.0.1:0"])
            .arg("-key")
            .arg(&key)
            .arg("-cert")
            .arg(&cert)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        // The system picks a free port, and the server says which once it
        // listens: "ACCEPT 127.0.0.1:41234".
        let mut said = BufReader::new(server.stdout.take().unwrap()).lines();
        let port = said
            .find_map(|line| {
                let accept = line.unwrap();
                let port = accept.strip_prefix("ACCEPT ")?.rsplit(':').next()?;
                port.parse::<u16>().ok()
            })
            .expect("openssl says where it listens");
        let address = Address::parse(&format!("https://localhost:{port}")).unwrap();
        let client = Client::new(address, ApiKey::new(KEY).unwrap());
        let checked = client.check(false, false);
        let _ = server.kill();
        let _ = server.wait();
        assert!(
            matches!(checked, Err(ImmichError::Certificate(_))),
            "{checked:?}"
        );
    }

    /// Whatever goes wrong, the key is in no message (D53).
    #[test]
    fn no_error_says_the_key() {
        let server = FakeImmich::start();
        let secret = "key-that-must-not-show";
        let client = Client::new(server.address(), ApiKey::new(secret).unwrap());
        let mut said = vec![format!("{:?}", client.check(false, false))];
        server.set_key(secret);
        let faults = [
            Fault::Status(400, r#"{"message":"bad"}"#),
            Fault::Status(403, r#"{"message":"no"}"#),
            Fault::Status(500, ""),
            Fault::Status(200, "nonsense"),
            Fault::Redirect(302, "https://evil.example.org/".to_owned()),
            Fault::Cut,
        ];
        for fault in faults {
            server.fail_at("/api/api-keys/me", fault);
            let error = client.check(false, false).unwrap_err();
            said.push(format!("{error:?} {error}"));
        }
        said.push(format!("{:?}", ApiKey::new(secret)));
        assert!(!said.iter().any(|s| s.contains(secret)), "{said:?}");
    }
}
