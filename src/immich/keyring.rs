// SPDX-License-Identifier: GPL-3.0-or-later

//! The keys of Immich servers in the keyring of the system: the Secret
//! Service, or the portal of a sandbox (D53). The calls run on the loop of
//! GLib and wait for the person when the keyring is locked.

use std::fmt;
use std::time::Duration;

use gettextrs::gettext;
use gtk::glib;
use oo7::{Keyring, XDG_SCHEMA_ATTRIBUTE};

use super::{Address, ApiKey};
use crate::config::BASE_ID;

/// How long the person has to unlock the keyring (D112): the system may show
/// no question at all, and the call would wait for ever.
const UNLOCKING: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 60 });

/// What the keyring says when it fails: the service is not there, the
/// person did not unlock it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum KeyringError {
    NotUnlocked,
    Failed(String),
}

impl fmt::Display for KeyringError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotUnlocked => f.write_str(&gettext("The keyring was not unlocked")),
            Self::Failed(why) => f.write_str(why),
        }
    }
}

impl From<oo7::Error> for KeyringError {
    fn from(e: oo7::Error) -> Self {
        match e {
            oo7::Error::DBus(oo7::dbus::Error::Dismissed) => Self::NotUnlocked,
            e => Self::Failed(e.to_string()),
        }
    }
}

/// What tells the key of `address` apart from the other items.
fn attributes(address: &Address) -> [(&'static str, &str); 2] {
    [
        (XDG_SCHEMA_ATTRIBUTE, BASE_ID),
        ("server", address.as_str()),
    ]
}

async fn unlocked() -> Result<Keyring, KeyringError> {
    let unlocked = async {
        // In a sandbox the system asks here already.
        let keyring = Keyring::new().await?;
        keyring.unlock().await?;
        Ok(keyring)
    };
    glib::future_with_timeout(UNLOCKING, unlocked)
        .await
        .unwrap_or(Err(KeyringError::NotUnlocked))
}

/// `HARVEST_DEBUG_KEYRING=memory`: the keys are kept in memory alone, by
/// address, so that a trial in the session of a person leaves their keyring
/// as it is (`build-aux/proba-iphone.sh`).
#[cfg(debug_assertions)]
mod memory {
    use std::collections::HashMap;
    use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

    use super::ApiKey;

    static KEYS: LazyLock<Option<Mutex<HashMap<String, ApiKey>>>> = LazyLock::new(|| {
        let asked = crate::application::debug::var("HARVEST_DEBUG_KEYRING");
        (asked.as_deref() == Some("memory")).then(Mutex::default)
    });

    /// The keys kept in memory, when that was asked for.
    pub(super) fn keys() -> Option<MutexGuard<'static, HashMap<String, ApiKey>>> {
        let keys = KEYS.as_ref()?;
        Some(keys.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// The key stored for `address`.
pub(crate) async fn load(address: &Address) -> Result<Option<ApiKey>, KeyringError> {
    #[cfg(debug_assertions)]
    if let Some(keys) = memory::keys() {
        return Ok(keys.get(address.as_str()).cloned());
    }
    let items = unlocked().await?.search_items(&attributes(address)).await?;
    let Some(item) = items.first() else {
        return Ok(None);
    };
    let secret = item.secret().await?;
    Ok(std::str::from_utf8(&secret).ok().and_then(ApiKey::new))
}

/// Stores `key` for `address`, in place of another one.
pub(crate) async fn store(address: &Address, key: &ApiKey) -> Result<(), KeyringError> {
    #[cfg(debug_assertions)]
    if let Some(mut keys) = memory::keys() {
        keys.insert(address.as_str().to_owned(), key.clone());
        return Ok(());
    }
    // As the programs that show the keyring list it.
    let label = format!("Harvest: {}", address.as_str());
    unlocked()
        .await?
        .create_item(&label, &attributes(address), key.secret(), true)
        .await?;
    Ok(())
}

/// Takes the key of `address` out of the keyring.
pub(crate) async fn forget(address: &Address) -> Result<(), KeyringError> {
    #[cfg(debug_assertions)]
    if let Some(mut keys) = memory::keys() {
        keys.remove(address.as_str());
        return Ok(());
    }
    unlocked().await?.delete(&attributes(address)).await?;
    Ok(())
}

/// Each on a private bus with a Secret Service of its own
/// (`tests/keyring.sh`), never with that of the person who runs them.
#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "key-that-must-not-show";

    fn on_private_bus<T>(test: impl Future<Output = T>) -> T {
        assert_eq!(
            std::env::var("HARVEST_TEST_KEYRING").as_deref(),
            Ok("private"),
            "only tests/keyring.sh runs it: here it would ask your keyring"
        );
        // A call that never ends fails the test, not the whole run.
        let ends = glib::future_with_timeout(Duration::from_secs(20), test);
        let ended = glib::MainContext::new().block_on(ends);
        ended.expect("the keyring answers, or is given up")
    }

    fn address(text: &str) -> Address {
        Address::parse(text).unwrap()
    }

    #[test]
    #[ignore = "needs a private bus: tests/keyring.sh"]
    fn a_key_is_kept_for_its_server_until_it_is_forgotten() {
        on_private_bus(async {
            let home = address("https://photos.example.org");
            let other = address("http://192.168.1.2:2283");
            let key = |text: &str| ApiKey::new(text).unwrap();
            assert_eq!(load(&home).await.unwrap(), None);
            store(&home, &key("first")).await.unwrap();
            store(&other, &key("second")).await.unwrap();
            assert_eq!(load(&home).await.unwrap(), Some(key("first")));
            assert_eq!(load(&other).await.unwrap(), Some(key("second")));
            // Another key takes the place of the first.
            store(&home, &key("third")).await.unwrap();
            assert_eq!(load(&home).await.unwrap(), Some(key("third")));
            forget(&home).await.unwrap();
            assert_eq!(load(&home).await.unwrap(), None);
            assert_eq!(load(&other).await.unwrap(), Some(key("second")));
            // Nothing to forget is no error.
            forget(&home).await.unwrap();
        });
    }

    fn all_fail() -> Vec<String> {
        on_private_bus(async {
            let home = address("https://photos.example.org");
            let key = ApiKey::new(SECRET).unwrap();
            vec![
                load(&home).await.unwrap_err().to_string(),
                store(&home, &key).await.unwrap_err().to_string(),
                forget(&home).await.unwrap_err().to_string(),
            ]
        })
    }

    #[test]
    #[ignore = "needs a private bus: tests/keyring.sh"]
    fn a_keyring_that_is_not_unlocked_says_so() {
        assert_eq!(all_fail(), ["The keyring was not unlocked"; 3]);
    }

    #[test]
    #[ignore = "needs a private bus: tests/keyring.sh"]
    fn a_question_that_never_ends_is_given_up() {
        assert_eq!(all_fail(), ["The keyring was not unlocked"; 3]);
    }

    #[test]
    #[ignore = "needs a private bus: tests/keyring.sh"]
    fn without_a_keyring_the_error_says_so() {
        let said = all_fail();
        assert!(said.iter().all(|s| s.contains("secrets")), "{said:?}");
        assert!(!said.iter().any(|s| s.contains(SECRET)), "{said:?}");
    }
}
