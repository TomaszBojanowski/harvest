// SPDX-License-Identifier: GPL-3.0-or-later

//! The address of an Immich server as a person types it. Over `http://`
//! only on the local network, where the key is not read by others (D53).

use std::net::{Ipv4Addr, Ipv6Addr};

use gtk::glib;

/// The address of a server, without `/api` and a slash at its end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Address(String);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AddressError {
    Empty,
    /// Not `http://` or `https://` with a host, or with a user, a query or
    /// a fragment.
    NotAnAddress,
    /// `http://` to a host that is not on the local network.
    NotEncrypted,
}

impl Address {
    pub(crate) fn parse(text: &str) -> Result<Self, AddressError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(AddressError::Empty);
        }
        let text = if text.contains("://") {
            text.to_owned()
        } else {
            format!("https://{text}")
        };
        let uri = glib::Uri::parse(&text, glib::UriFlags::NONE)
            .map_err(|_| AddressError::NotAnAddress)?;
        let scheme = uri.scheme().to_lowercase();
        let host = uri
            .host()
            .map(|h| h.to_lowercase())
            .filter(|h| !h.is_empty() && !h.contains(char::is_whitespace))
            .ok_or(AddressError::NotAnAddress)?;
        // A name or a password in an address would be sent with each
        // request and shown in messages.
        if !matches!(scheme.as_str(), "http" | "https")
            || uri.userinfo().is_some()
            || uri.query().is_some()
            || uri.fragment().is_some()
        {
            return Err(AddressError::NotAnAddress);
        }
        if scheme == "http" && !is_local(&host) {
            return Err(AddressError::NotEncrypted);
        }
        let mut address = format!("{scheme}://");
        if host.contains(':') {
            address.push_str(&format!("[{host}]"));
        } else {
            address.push_str(&host);
        }
        if uri.port() > 0 {
            address.push_str(&format!(":{}", uri.port()));
        }
        let path = uri.path();
        let path = path.trim_end_matches('/');
        let path = path.strip_suffix("/api").unwrap_or(path);
        address.push_str(path.trim_end_matches('/'));
        Ok(Self(address))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    /// The host, with its port and path: what a person calls the server.
    pub(crate) fn host(&self) -> &str {
        self.0.split_once("://").map_or("", |(_, host)| host)
    }

    pub(crate) fn is_encrypted(&self) -> bool {
        self.0.starts_with("https://")
    }

    /// The URL of `path` of the API, `/server/ping` for instance.
    pub(crate) fn api(&self, path: &str) -> String {
        format!("{}/api{path}", self.0)
    }
}

/// On the local network: this computer, a name of mDNS or of a home
/// network (`.home.arpa`), an address that is never routed on the
/// Internet, or one that Tailscale gives (100.64.0.0/10, D76).
fn is_local(host: &str) -> bool {
    if host == "localhost" || host.ends_with(".local") || host.ends_with(".home.arpa") {
        return true;
    }
    if let Ok(ip) = host.parse::<Ipv4Addr>() {
        let [first, second, ..] = ip.octets();
        let shared = first == 100 && (64..128).contains(&second);
        return ip.is_private() || ip.is_loopback() || shared;
    }
    host.parse::<Ipv6Addr>()
        .is_ok_and(|ip| ip.is_unique_local() || ip.is_loopback())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(text: &str) -> Result<String, AddressError> {
        Address::parse(text).map(|a| a.as_str().to_owned())
    }

    #[test]
    fn an_address_is_the_same_however_it_is_typed() {
        for text in [
            "https://photos.example.org",
            " https://photos.example.org/ ",
            "https://photos.example.org/api",
            "https://photos.example.org/api/",
            "HTTPS://Photos.Example.org",
            "photos.example.org",
        ] {
            assert_eq!(
                parsed(text).as_deref(),
                Ok("https://photos.example.org"),
                "{text}"
            );
        }
        assert_eq!(
            parsed("https://example.org:8443/photos/api").as_deref(),
            Ok("https://example.org:8443/photos")
        );
        let address = Address::parse("https://example.org/photos/").unwrap();
        assert_eq!(
            address.api("/server/ping"),
            "https://example.org/photos/api/server/ping"
        );
        assert!(address.is_encrypted());
        assert_eq!(address.host(), "example.org/photos");
    }

    #[test]
    fn what_is_no_address_is_refused() {
        assert_eq!(parsed("  "), Err(AddressError::Empty));
        for text in [
            "ftp://example.org",
            "https://",
            "https:///photos",
            "https://anna:secret@example.org",
            "https://example.org/?key=1",
            "https://example.org/#top",
            "https://exa mple.org",
        ] {
            assert_eq!(parsed(text), Err(AddressError::NotAnAddress), "{text}");
        }
    }

    /// The key must not go through the Internet in plain text (D53).
    #[test]
    fn plain_http_is_for_the_local_network_only() {
        for text in [
            "http://localhost:2283",
            "http://nas.local:2283",
            "http://192.168.1.10:2283",
            "http://10.0.0.2",
            "http://172.16.4.4",
            "http://127.0.0.1:2283",
            "http://[fd12:3456::1]:2283",
            "http://[::1]:2283",
        ] {
            let address = Address::parse(text).unwrap();
            assert_eq!(address.as_str(), text);
            assert!(!address.is_encrypted());
        }
        for text in [
            "http://photos.example.org",
            "http://8.8.8.8",
            "http://172.32.0.1",
            "http://192.169.0.1",
            "http://[2001:db8::1]",
            "http://local",
            "http://nas.local.example.org",
        ] {
            assert_eq!(parsed(text), Err(AddressError::NotEncrypted), "{text}");
        }
    }

    #[test]
    fn an_address_of_tailscale_and_a_name_of_a_home_network_take_http() {
        for text in [
            "http://100.64.0.0",
            "http://100.64.0.1:2283",
            "http://100.100.100.100",
            "http://100.127.255.255",
            "http://nas.home.arpa:2283",
            "http://photos.nas.home.arpa",
        ] {
            assert_eq!(parsed(text).as_deref(), Ok(text), "{text}");
        }
        // Only that range, and only names under home.arpa.
        for text in [
            "http://100.63.255.255",
            "http://100.128.0.0",
            "http://home.arpa",
            "http://nashome.arpa",
            "http://home.arpa.example.com",
            "http://nas.home.arpa.example.org",
            "http://nas",
        ] {
            assert_eq!(parsed(text), Err(AddressError::NotEncrypted), "{text}");
        }
    }
}
