//! Secret storage via the OS keychain.
//!
//! API keys (today only LLM providers) live in libsecret / kwallet on
//! Linux, the macOS Keychain on macOS, and the Credential Manager on
//! Windows — never as plaintext in `config.toml`. Linux uses persistent
//! Secret Service storage, not the volatile kernel keyring.
//!
//! Entries are keyed by `(service = "hyprcorrect", account = name)`.
//! `name` is something descriptive like `"llm.anthropic"`.

/// An error talking to the OS keychain.
#[derive(Debug, thiserror::Error)]
pub enum SecretError {
    /// The OS keychain rejected the request — typically a missing
    /// daemon (libsecret service not running) or a user lock.
    #[error("keychain: {0}")]
    Keychain(String),
}

const SERVICE: &str = "hyprcorrect";

/// Fetch a stored secret. `Ok(None)` means "no entry" (not an error).
///
/// # Errors
///
/// Returns [`SecretError`] if the OS keychain is unreachable.
pub fn get(name: &str) -> Result<Option<String>, SecretError> {
    let primary = entry(name)?;
    let value = read(&primary)?;
    if value.is_some() {
        return Ok(value);
    }
    #[cfg(target_os = "linux")]
    {
        // Upgrade any still-live pre-fix credential before returning it. A
        // failed durable write must not pretend the old volatile key is saved.
        migrate(&primary, &legacy_entry(name)?)
    }
    #[cfg(not(target_os = "linux"))]
    Ok(None)
}

/// Store (or overwrite) a secret.
///
/// # Errors
///
/// Returns [`SecretError`] if the OS keychain is unreachable.
pub fn set(name: &str, value: &str) -> Result<(), SecretError> {
    write_verified(&entry(name)?, value)
}

/// Remove a stored secret. Removing a non-existent entry is not an
/// error.
///
/// # Errors
///
/// Returns [`SecretError`] if the OS keychain is unreachable.
pub fn delete(name: &str) -> Result<(), SecretError> {
    let primary = entry(name)?;
    // Otherwise clearing the durable credential could resurrect an old key
    // through migration on the next read. Keep the durable copy if this fails.
    #[cfg(target_os = "linux")]
    remove(&legacy_entry(name)?)?;
    remove(&primary)
}

fn read(entry: &keyring::Entry) -> Result<Option<String>, SecretError> {
    match entry.get_password() {
        Ok(value) => Ok(Some(value)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(SecretError::Keychain(e.to_string())),
    }
}

fn write_verified(entry: &keyring::Entry, value: &str) -> Result<(), SecretError> {
    entry
        .set_password(value)
        .map_err(|e| SecretError::Keychain(e.to_string()))?;
    if read(entry)?.as_deref() != Some(value) {
        return Err(SecretError::Keychain(
            "saved credential could not be read back".into(),
        ));
    }
    Ok(())
}

fn remove(entry: &keyring::Entry) -> Result<(), SecretError> {
    match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(SecretError::Keychain(e.to_string())),
    }
}

fn entry(name: &str) -> Result<keyring::Entry, SecretError> {
    #[cfg(target_os = "linux")]
    {
        // Select explicitly: feature unification must never switch us back to
        // an in-memory store or a cache that masks a locked desktop keychain.
        let credential =
            keyring::secret_service::SsCredential::new_with_target(None, SERVICE, name)
                .map_err(|e| SecretError::Keychain(e.to_string()))?;
        Ok(keyring::Entry::new_with_credential(Box::new(credential)))
    }
    #[cfg(not(target_os = "linux"))]
    keyring::Entry::new(SERVICE, name).map_err(|e| SecretError::Keychain(e.to_string()))
}

#[cfg(target_os = "linux")]
fn legacy_entry(name: &str) -> Result<keyring::Entry, SecretError> {
    let credential = keyring::keyutils::KeyutilsCredential::new_with_target(None, SERVICE, name)
        .map_err(|e| SecretError::Keychain(e.to_string()))?;
    Ok(keyring::Entry::new_with_credential(Box::new(credential)))
}

#[cfg(any(target_os = "linux", test))]
fn migrate(
    primary: &keyring::Entry,
    legacy: &keyring::Entry,
) -> Result<Option<String>, SecretError> {
    let value = read(legacy)?;
    if let Some(value) = &value {
        write_verified(primary, value)?;
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mock() -> keyring::Entry {
        keyring::Entry::new_with_credential(Box::<keyring::mock::MockCredential>::default())
    }

    #[test]
    fn migration_persists_legacy_secret_and_keeps_it_if_storage_fails() {
        let primary = mock();
        let legacy = mock();
        assert!(migrate(&primary, &legacy).unwrap().is_none());
        legacy.set_password("test-only-credential").unwrap();
        let credential: &keyring::mock::MockCredential =
            primary.get_credential().downcast_ref().unwrap();
        credential.set_error(keyring::Error::NoStorageAccess(Box::new(
            std::io::Error::other("locked"),
        )));
        assert!(migrate(&primary, &legacy).is_err());
        assert!(read(&primary).unwrap().is_none());
        assert_eq!(
            read(&legacy).unwrap().as_deref(),
            Some("test-only-credential")
        );
        assert_eq!(migrate(&primary, &legacy).unwrap(), read(&primary).unwrap());
    }

    #[test]
    fn missing_and_inaccessible_credentials_are_distinct() {
        let primary = mock();
        assert!(read(&primary).unwrap().is_none());
        let credential: &keyring::mock::MockCredential =
            primary.get_credential().downcast_ref().unwrap();
        credential.set_error(keyring::Error::NoStorageAccess(Box::new(
            std::io::Error::other("locked"),
        )));
        assert!(read(&primary).is_err());
        write_verified(&primary, "test-only-credential").unwrap();
        remove(&primary).unwrap();
        remove(&primary).unwrap();
        assert!(read(&primary).unwrap().is_none());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_explicitly_selects_durable_secret_service() {
        // Constructing a credential does not contact the real keychain.
        assert!(
            entry("test.backend")
                .unwrap()
                .get_credential()
                .is::<keyring::secret_service::SsCredential>()
        );
    }
}
