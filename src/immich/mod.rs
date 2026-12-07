// SPDX-License-Identifier: GPL-3.0-or-later

//! An Immich server (PLAN.md 4.9, D52–D54): its address, the key in the
//! keyring and the requests. It knows nothing of windows.

mod address;
mod client;
#[cfg(test)]
mod fake;
pub(crate) mod keyring;
mod multipart;
pub(crate) mod queue;

use std::fmt;

pub(crate) use address::{Address, AddressError};
#[cfg(debug_assertions)]
pub(crate) use client::Known;
#[cfg(test)]
pub(crate) use client::Version;
pub(crate) use client::{Client, Connection, ImmichError};

/// The key of an account. It is only ever sent in the header of a request
/// and kept in the keyring: printed, it says nothing (D53).
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ApiKey(String);

impl ApiKey {
    /// The key as it was typed or stored; nothing but spaces is none.
    pub(crate) fn new(text: &str) -> Option<Self> {
        let text = text.trim();
        (!text.is_empty()).then(|| Self(text.to_owned()))
    }

    /// The key itself, for a request and the keyring only.
    pub(crate) fn secret(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApiKey")
    }
}
