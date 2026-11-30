// SPDX-License-Identifier: GPL-3.0-or-later

//! The requests to an Immich server. They block: a thread makes them.
//!
//! Only the certificates the system trusts are trusted (D52). A redirect is
//! never followed, as the key would go with it: another host gets nothing
//! (D53).

use std::fmt;
use std::time::Duration;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use ureq::http::Response;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use ureq::{Agent, Body};

use super::{Address, ApiKey};
use crate::config::VERSION;

/// The oldest server whose API the app knows (D52).
const OLDEST: Version = Version { major: 3, minor: 0 };
/// How long a connection may take.
const CONNECT: Duration = Duration::from_secs(10);
/// How long a server may say or take nothing.
const SILENCE: Duration = Duration::from_secs(60);
/// The longest a question may take, the answer with it.
const QUESTION: Duration = Duration::from_secs(30);
/// The largest answer that is read.
const MAX_ANSWER: u64 = 4 << 20;
/// The header of the key.
const KEY_HEADER: &str = "x-api-key";
/// The permission an upload needs, and the one that stands for all.
const UPLOAD: &str = "asset.upload";
const ALL: &str = "all";
const READ_USER: &str = "user.read";

/// The version of a server.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

/// What went wrong with a request. None of it has the key in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImmichError {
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
    /// The server cannot answer now.
    Busy(u16),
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
            Self::Busy(status) => write!(f, "the server is busy: {status}"),
            Self::Refused { status, message } => write!(f, "refused: {status} {message}"),
        }
    }
}

/// What a check of a connection found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Connection {
    /// “3.4.2”.
    pub version: String,
    /// The name of the account, when the key may read it.
    pub account: Option<String>,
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

/// What Immich says when it refuses.
#[derive(Deserialize)]
struct Refusal {
    message: serde_json::Value,
}

/// A server and the key of an account on it.
pub struct Client {
    agent: Agent,
    address: Address,
    key: ApiKey,
}

impl Client {
    pub fn new(address: Address, key: ApiKey) -> Self {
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
            .timeout_per_read(Some(SILENCE))
            .timeout_per_write(Some(SILENCE))
            .build()
            .into();
        Self {
            agent,
            address,
            key,
        }
    }

    /// Whether the server is there, is an Immich the app knows, and takes
    /// uploads with the key.
    pub fn check(&self) -> Result<Connection, ImmichError> {
        let ping: Ping = self.get("/server/ping", false)?;
        if ping.res != "pong" {
            return Err(ImmichError::NotImmich(ping.res));
        }
        let server: ServerVersion = self.get("/server/version", false)?;
        if server.version < OLDEST {
            return Err(ImmichError::TooOld(server.version));
        }
        let facts: KeyFacts = self.get("/api-keys/me", true)?;
        let may = |permission: &str| {
            facts
                .permissions
                .iter()
                .any(|p| p == ALL || p == permission)
        };
        if !may(UPLOAD) {
            return Err(ImmichError::MissingPermission(UPLOAD.to_owned()));
        }
        let account = if may(READ_USER) {
            Some(self.get::<User>("/users/me", true)?.name)
        } else {
            None
        };
        Ok(Connection {
            version: format!("{}.{}", server.version, server.patch),
            account,
        })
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
    let body = response
        .body_mut()
        .with_config()
        .limit(MAX_ANSWER)
        .read_to_string()
        .map_err(|e| failed(&e))?;
    if status.is_success() {
        return serde_json::from_str(&body).map_err(|e| ImmichError::NotImmich(e.to_string()));
    }
    Err(refusal(status.as_u16(), &body))
}

/// Why a server refused with `status` and `body`.
fn refusal(status: u16, body: &str) -> ImmichError {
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
        408 | 425 | 429 | 500..=599 => ImmichError::Busy(status),
        _ => ImmichError::Refused { status, message },
    }
}

#[cfg(test)]
mod tests {
    use std::process::{Command, Stdio};
    use std::time::Instant;

    use super::*;
    use crate::immich::fake::{FakeImmich, Fault, KEY};
    use crate::test_env;
    use crate::testutil::TestDir;

    fn client(server: &FakeImmich) -> Client {
        Client::new(server.address(), ApiKey::new(KEY).unwrap())
    }

    #[test]
    fn a_connection_tells_the_version_and_the_account() {
        let server = FakeImmich::start();
        assert_eq!(
            client(&server).check(),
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
        let connection = client(&server).check().unwrap();
        assert_eq!(connection.account, None);
        server.set_permissions(&["all"]);
        let connection = client(&server).check().unwrap();
        assert_eq!(connection.account.as_deref(), Some("Anna"));
    }

    #[test]
    fn a_connection_that_cannot_work_says_why() {
        let server = FakeImmich::start();
        let wrong = Client::new(server.address(), ApiKey::new("wrong").unwrap());
        assert_eq!(wrong.check(), Err(ImmichError::BadKey));
        server.set_permissions(&["user.read"]);
        let missing = ImmichError::MissingPermission("asset.upload".to_owned());
        assert_eq!(client(&server).check(), Err(missing.clone()));
        server.set_permissions(&["all"]);

        let check = |fault: Fault| {
            server.fail_next(fault);
            client(&server).check().unwrap_err()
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
            assert_eq!(check(Fault::Status(status, "")), ImmichError::Busy(status));
        }
        assert!(matches!(
            check(Fault::Cut),
            ImmichError::Unreachable(_) | ImmichError::NotImmich(_)
        ));
        server.set_version(2, 7);
        assert_eq!(
            client(&server).check(),
            Err(ImmichError::TooOld(Version { major: 2, minor: 7 }))
        );
        let gone = server.address();
        drop(server);
        let client = Client::new(gone, ApiKey::new(KEY).unwrap());
        assert!(matches!(client.check(), Err(ImmichError::Unreachable(_))));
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
                    client(&server).check(),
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
        // A port that is free now.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|listener| listener.local_addr())
            .unwrap()
            .port();
        let mut server = Command::new("openssl")
            .args(["s_server", "-quiet", "-www", "-accept", &port.to_string()])
            .arg("-key")
            .arg(&key)
            .arg("-cert")
            .arg(&cert)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let address = Address::parse(&format!("https://localhost:{port}")).unwrap();
        let client = Client::new(address, ApiKey::new(KEY).unwrap());
        let started = Instant::now();
        // Until the server listens.
        let checked = loop {
            let checked = client.check();
            let waiting = matches!(checked, Err(ImmichError::Unreachable(_)));
            if !waiting || started.elapsed() > Duration::from_secs(10) {
                break checked;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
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
        let mut said = vec![format!("{:?}", client.check())];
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
            let error = client.check().unwrap_err();
            said.push(format!("{error:?} {error}"));
        }
        said.push(format!("{:?}", ApiKey::new(secret)));
        assert!(!said.iter().any(|s| s.contains(secret)), "{said:?}");
    }
}
