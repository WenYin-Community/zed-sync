use keyring::Entry;

use crate::error::{Error, Result};

const SERVICE: &str = "zed-settings-sync";

fn entry(account: &str) -> Result<Entry> {
    Entry::new(SERVICE, account)
        .map_err(|error| Error::CredentialStore(format!("cannot open keyring entry: {error}")))
}

/// Loads a credential from the operating-system keyring.
///
/// # Errors
///
/// Returns an error if the keyring is unavailable. A missing entry is `Ok(None)`.
pub fn load_credential(account: &str) -> Result<Option<String>> {
    match entry(account)?.get_password() {
        Ok(secret) => Ok(Some(secret)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(Error::CredentialStore(error.to_string())),
    }
}

/// Stores a credential in the operating-system keyring.
///
/// # Errors
///
/// Returns an error if the keyring rejects the write.
pub fn save_credential(account: &str, secret: &str) -> Result<()> {
    entry(account)?
        .set_password(secret)
        .map_err(|error| Error::CredentialStore(error.to_string()))
}

/// Deletes a credential if it exists.
///
/// # Errors
///
/// Returns an error if the keyring is unavailable for a reason other than a
/// missing entry.
pub fn delete_credential(account: &str) -> Result<()> {
    match entry(account)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(error) => Err(Error::CredentialStore(error.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_keyring_is_reported_as_environment_error_or_none() {
        // CI and headless environments may have no secret service. This test
        // only verifies that a missing entry is distinguishable from an
        // unavailable backend at the API boundary.
        match load_credential("test-account-that-does-not-exist") {
            Ok(None) | Err(Error::CredentialStore(_)) => {}
            Ok(Some(_)) => panic!("unexpected credential for test account"),
            Err(error) => panic!("unexpected error: {error}"),
        }
    }
}
