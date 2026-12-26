//! Secrets, sealed with a key that only the user's keyring has, and that opens with their login: another user, or
//! somebody with the disk alone, cannot read them.
//!
//! The keyring is the Secret Service, as GNOME and KDE have it: <https://specifications.freedesktop.org/secret-service>

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::mpsc::channel;
use std::thread;
use std::time::Duration;

use openssl::symm::{Cipher, decrypt_aead, encrypt_aead};
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

pub use crate::known::{hide, remember};

/// A sealed secret is of no use where something else is expected.
const SALT: &[u8] = b"RustyObs stream key";
const NONCE: usize = 12;
const SUM: usize = 16;

type Key = [u8; 32];

fn seal_with(key: &Key, text: &str) -> Option<String> {
    let mut nonce = [0; NONCE];
    openssl::rand::rand_bytes(&mut nonce).ok()?;
    let mut sum = [0; SUM];
    let sealed = encrypt_aead(Cipher::aes_256_gcm(), key, Some(&nonce), SALT, text.as_bytes(), &mut sum).ok()?;
    let mut letters = String::new();
    // What it is written with comes first, should there ever be another.
    for byte in [1].iter().chain(&nonce).chain(&sum).chain(&sealed) {
        letters += &format!("{byte:02x}");
    }
    Some(letters)
}

fn open_with(key: &Key, sealed: &str) -> Option<String> {
    let (pairs, []) = sealed.as_bytes().as_chunks::<2>() else { return None };
    let digit = |letter: u8| char::from(letter).to_digit(16).map(|d| d as u8);
    let bytes = pairs.iter().map(|[high, low]| Some(digit(*high)? << 4 | digit(*low)?)).collect::<Option<Vec<u8>>>()?;
    let (nonce, rest) = bytes.strip_prefix(&[1])?.split_at_checked(NONCE)?;
    let (sum, sealed) = rest.split_at_checked(SUM)?;
    String::from_utf8(decrypt_aead(Cipher::aes_256_gcm(), key, Some(nonce), SALT, sealed, sum).ok()?).ok()
}

/// Who seals them, for a sentence that begins with it.
pub const KEEPER: &str = "Your keyring";

/// `text` sealed, as letters and digits. Nothing without a keyring: it is never kept in a way that others can read.
pub fn seal(text: &str) -> Option<String> {
    remember(text);
    seal_with(&key(true)?, text)
}

/// What was sealed. Nothing if it was by another user, on another computer, or is damaged.
pub fn open(sealed: &str) -> Option<String> {
    // Whoever has nothing sealed is not asked for the password of their keyring.
    let text = if sealed.is_empty() { None } else { open_with(&key(false)?, sealed) }?;
    remember(&text);
    Some(text)
}

/// As `seal`, for what is too long to be looked for in every text of a log. It never asks the user for anything, and so only
/// does it with a key that is known already. Whoever has opened something that was sealed knows it.
pub(crate) fn seal_long(text: &str) -> Option<String> {
    let known = *KEY.lock().unwrap();
    seal_with(&known.flatten()?, text)
}

pub(crate) fn open_long(sealed: &str) -> Option<String> {
    if sealed.is_empty() { None } else { open_with(&key(false)?, sealed) }
}

/// Whether the keyring did not give the key when it was asked: what is sealed may be good and only cannot be read now.
pub fn locked() -> bool {
    matches!(*KEY.lock().unwrap(), Some(None))
}

/// The user has just asked for something that needs the key: if the keyring did not give it before, it is asked again.
pub fn ask_again() {
    key(true);
}

/// Nothing before it was asked for the first time, and then what it said.
static KEY: Mutex<Option<Option<Key>>> = Mutex::new(None);

/// How long the user has to open their keyring. RustyObs waits for that, and not for ever for one that hangs.
const PATIENCE: Duration = Duration::from_secs(60);

/// The key, from the keyring or, if it has none yet, a new one. `wanted`: as in `ask_again`.
fn key(wanted: bool) -> Option<Key> {
    let mut known = KEY.lock().unwrap();
    match *known {
        Some(Some(key)) => Some(key),
        Some(None) if !wanted => None,
        _ => {
            let (tell, told) = channel();
            thread::spawn(move || tell.send(ring().ok().flatten()));
            *known.insert(told.recv_timeout(PATIENCE).ok().flatten())
        }
    }
}

const SERVICE: &str = "org.freedesktop.secrets";
const NOWHERE: &str = "/";

/// What the key is found by.
fn marks() -> HashMap<&'static str, &'static str> {
    HashMap::from([("xdg:schema", "io.github.midnightkingg.RustyObs"), ("application", "RustyObs"), ("what", "key of saved secrets")])
}

fn ring() -> zbus::Result<Option<Key>> {
    let to = Connection::session()?;
    let service = Proxy::new(&to, SERVICE, "/org/freedesktop/secrets", "org.freedesktop.Secret.Service")?;
    // Plain: it does not leave this computer, and whoever could listen in on the user's own bus could as well ask.
    let (_, session): (OwnedValue, OwnedObjectPath) = service.call("OpenSession", &("plain", Value::from("")))?;
    let (open, locked): (Vec<OwnedObjectPath>, Vec<OwnedObjectPath>) = service.call("SearchItems", &(marks(),))?;
    if let Some(item) = open.first().or(locked.first()) {
        if open.is_empty() && !unlock(&to, &service, item)? {
            return Ok(None);
        }
        let item = Proxy::new(&to, SERVICE, item, "org.freedesktop.Secret.Item")?;
        let ((_, _, value, _),): ((OwnedObjectPath, Vec<u8>, Vec<u8>, String),) = item.call("GetSecret", &(&session,))?;
        return Ok(value.try_into().ok());
    }
    let mut place: OwnedObjectPath = service.call("ReadAlias", &("default",))?;
    if place.as_str() == NOWHERE {
        let about = HashMap::from([("org.freedesktop.Secret.Collection.Label", Value::from("Login"))]);
        let (made, prompt): (OwnedObjectPath, OwnedObjectPath) = service.call("CreateCollection", &(about, "default"))?;
        place = match prompted(&to, &prompt)? {
            Some(made) => made.try_into()?,
            None if made.as_str() != NOWHERE => made,
            None => return Ok(None),
        };
    }
    if !unlock(&to, &service, &place)? {
        return Ok(None);
    }
    let mut key = Key::default();
    openssl::rand::rand_bytes(&mut key).map_err(|e| zbus::Error::Failure(e.to_string()))?;
    let about = HashMap::from([("org.freedesktop.Secret.Item.Label", Value::from("RustyObs")), ("org.freedesktop.Secret.Item.Attributes", Value::from(marks()))]);
    let ring = Proxy::new(&to, SERVICE, &place, "org.freedesktop.Secret.Collection")?;
    let (made, prompt): (OwnedObjectPath, OwnedObjectPath) = ring.call("CreateItem", &(about, (&session, Vec::<u8>::new(), key.to_vec(), "application/octet-stream"), true))?;
    let there = made.as_str() != NOWHERE || prompted(&to, &prompt)?.is_some();
    Ok(there.then_some(key))
}

/// Whether it could be opened: the desktop may ask for its password.
fn unlock(to: &Connection, service: &Proxy<'_>, what: &ObjectPath<'_>) -> zbus::Result<bool> {
    let (open, prompt): (Vec<OwnedObjectPath>, OwnedObjectPath) = service.call("Unlock", &(vec![what],))?;
    Ok(!open.is_empty() || prompted(to, &prompt)?.is_some())
}

/// Has the desktop ask the user, and waits. Nothing if there is nothing to ask, or if they do not want to.
fn prompted(to: &Connection, prompt: &ObjectPath<'_>) -> zbus::Result<Option<OwnedValue>> {
    if prompt.as_str() == NOWHERE {
        return Ok(None);
    }
    let prompt = Proxy::new(to, SERVICE, prompt, "org.freedesktop.Secret.Prompt")?;
    let mut answers = prompt.receive_signal("Completed")?;
    prompt.call_method("Prompt", &("",))?;
    let Some(answer) = answers.next() else { return Ok(None) };
    let (dismissed, result): (bool, OwnedValue) = answer.body().deserialize()?;
    Ok((!dismissed).then_some(result))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_is_sealed_and_opened() {
        let (key, other) = ([7; 32], [8; 32]);
        let sealed = seal_with(&key, "live_123_ñ").unwrap();
        // Not there as it is, in the same letters and digits.
        let plain: String = b"live_123".iter().map(|b| format!("{b:02x}")).collect();
        assert!(!sealed.contains(&plain) && sealed != seal_with(&key, "live_123_ñ").unwrap());
        assert_eq!(open_with(&key, &sealed).as_deref(), Some("live_123_ñ"));
        assert_eq!(open_with(&other, &sealed), None, "another key");
        let changed = format!("{}{}", &sealed[..sealed.len() - 1], if sealed.ends_with('0') { '1' } else { '0' });
        for damaged in [&changed, &sealed[2..], &sealed[..20], "zz", ""] {
            assert_eq!(open_with(&key, damaged), None, "{damaged}");
        }
    }

    #[test]
    #[ignore = "needs a keyring of its own"]
    fn the_key_stays_in_the_keyring() {
        let key = ring().unwrap().expect("a keyring that is open");
        assert_eq!(ring().unwrap(), Some(key));
        assert_eq!(open(&seal("live_123").unwrap()).as_deref(), Some("live_123"));
    }
}
