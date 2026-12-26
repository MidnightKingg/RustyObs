//! Secrets, sealed with a key that only the user's keyring has, and that opens with their login: another user, or
//! somebody with the disk alone, cannot read them.

use std::sync::Mutex;
use std::sync::mpsc::channel;
use std::thread;
use std::time::Duration;

use aes_gcm::aead::AeadInOut;
use aes_gcm::{Aes256Gcm, KeyInit};

pub use crate::known::{hide, remember};
pub use crate::ring::KEEPER;
use crate::ring::ring;

/// A sealed secret is of no use where something else is expected.
const SALT: &[u8] = b"Umbercast stream key";
const NONCE: usize = 12;
const SUM: usize = 16;

pub(crate) type Key = [u8; 32];

/// Bytes that nobody can foresee.
pub(crate) fn random<const N: usize>() -> Option<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).ok()?;
    Some(bytes)
}

fn seal_with(key: &Key, text: &str) -> Option<String> {
    let nonce: [u8; NONCE] = random()?;
    let mut sealed = text.as_bytes().to_vec();
    let sum = Aes256Gcm::new(key.into()).encrypt_inout_detached(&nonce.into(), SALT, sealed.as_mut_slice().into()).ok()?;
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
    let mut text = sealed.to_vec();
    Aes256Gcm::new(key.into()).decrypt_inout_detached(nonce.try_into().ok()?, SALT, text.as_mut_slice().into(), sum.try_into().ok()?).ok()?;
    String::from_utf8(text).ok()
}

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
#[cfg_attr(target_os = "macos", allow(dead_code, reason = "for web pages, which the Mac does not have yet"))]
pub(crate) fn seal_long(text: &str) -> Option<String> {
    let known = *KEY.lock().unwrap();
    seal_with(&known.flatten()?, text)
}

#[cfg_attr(target_os = "macos", allow(dead_code, reason = "for web pages, which the Mac does not have yet"))]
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

/// How long the user has to open their keyring. Umbercast waits for that, and not for ever for one that hangs.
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
        // As any other program that knows AES writes it.
        assert_eq!(open_with(&key, "010102030405060708090a0b0ce9f79e58b2d15915fb47fea4964111a8d7159efb35dbd01fbafdb3").as_deref(), Some("live_123_ñ"));
        let changed = format!("{}{}", &sealed[..sealed.len() - 1], if sealed.ends_with('0') { '1' } else { '0' });
        for damaged in [&changed, &sealed[2..], &sealed[..20], "zz", ""] {
            assert_eq!(open_with(&key, damaged), None, "{damaged}");
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    #[ignore = "needs a keyring of its own"]
    fn the_key_stays_in_the_keyring() {
        let key = ring().unwrap().expect("a keyring that is open");
        assert_eq!(ring().unwrap(), Some(key));
        assert_eq!(open(&seal("live_123").unwrap()).as_deref(), Some("live_123"));
    }
}
