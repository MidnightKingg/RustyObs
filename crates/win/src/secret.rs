//! Secrets, sealed by Windows: only this user of this computer can open them.

use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData};

/// A sealed secret is of no use to another program that asks Windows to open it without this.
/// It keeps the first name of the program: with another, the keys and log-ins of before could not be opened any more.
const SALT: &[u8] = b"RustyObs stream key";

/// What was sealed or opened since the start, for `hide`.
static KNOWN: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// Remembers a secret that is not sealed here, so that `hide` knows it.
pub fn remember(text: &str) {
    // A login is sealed with others, and the address of a page has its secret in the middle: its parts are secret too.
    let parts = text.split(|c: char| !c.is_alphanumeric() && c != '-' && c != '_');
    let parts = parts.filter(|part| part.len() >= 12 || part.len() >= 8 && part.contains(|c: char| c.is_ascii_digit()));
    // While an address is typed it is sealed with each letter, and "stream" is not secret.
    let whole = Some(text.trim()).filter(|text| text.len() >= 12 || text.len() >= 6 && !text.chars().all(char::is_alphabetic));
    KNOWN.lock().unwrap().extend(parts.chain(whole).map(str::to_owned));
}

/// `text` without any secret that was sealed, opened or remembered here. Nothing if they cannot be looked at, as after a
/// crash in the middle of `remember`: so it does not wait for ever.
pub fn hide(text: &str) -> Option<String> {
    let known = (0..50).find_map(|_| KNOWN.try_lock().map_err(|_| thread::sleep(Duration::from_millis(2))).ok())?;
    let mut found: Vec<&String> = known.iter().filter(|secret| text.contains(secret.as_str())).collect();
    // One can be a part of another.
    found.sort_by_key(|secret| Reverse(secret.len()));
    Some(found.into_iter().fold(text.to_owned(), |text, secret| text.replace(secret.as_str(), "•••")))
}

/// Bytes that Windows made and wants back.
#[derive(Default)]
struct Made(CRYPT_INTEGER_BLOB);

impl Made {
    fn bytes(&self) -> &[u8] {
        if self.0.pbData.is_null() { &[] } else { unsafe { std::slice::from_raw_parts(self.0.pbData, self.0.cbData as usize) } }
    }
}

impl Drop for Made {
    fn drop(&mut self) {
        unsafe { LocalFree(Some(HLOCAL(self.0.pbData.cast()))) };
    }
}

/// `bytes`, as Windows wants to be told about them. It only reads them.
fn ours(bytes: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB { cbData: bytes.len() as u32, pbData: bytes.as_ptr().cast_mut() }
}

/// `text` sealed, as letters and digits.
pub fn seal(text: &str) -> Option<String> {
    remember(text);
    let mut sealed = Made::default();
    unsafe { CryptProtectData(&ours(text.as_bytes()), None, Some(&ours(SALT)), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut sealed.0) }.ok()?;
    let mut letters = String::new();
    for byte in sealed.bytes() {
        letters += &format!("{byte:02x}");
    }
    Some(letters)
}

/// What was sealed. Nothing if it was by another user, on another computer, or is damaged.
pub fn open(sealed: &str) -> Option<String> {
    let (pairs, []) = sealed.as_bytes().as_chunks::<2>() else { return None };
    let digit = |letter: u8| char::from(letter).to_digit(16).map(|d| d as u8);
    let mut bytes = Vec::with_capacity(pairs.len());
    for [high, low] in pairs {
        bytes.push(digit(*high)? << 4 | digit(*low)?);
    }
    let mut text = Made::default();
    unsafe { CryptUnprotectData(&ours(&bytes), None, Some(&ours(SALT)), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut text.0) }.ok()?;
    let text = std::str::from_utf8(text.bytes()).ok()?;
    remember(text);
    Some(text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_is_sealed_and_opened() {
        let sealed = seal("live_123_ñ").unwrap();
        // Not there as it is, in the same letters and digits.
        let plain: String = b"live_123".iter().map(|b| format!("{b:02x}")).collect();
        assert!(!sealed.contains(&plain) && sealed.len() > 100);
        assert_eq!(open(&sealed).as_deref(), Some("live_123_ñ"));
        assert_eq!((open(&sealed[2..]), open("zz"), open("")), (None, None, None));
    }

    #[test]
    fn what_was_sealed_or_opened_is_hidden_in_any_text() {
        assert_eq!(hide("nothing in it").unwrap(), "nothing in it");
        // As a whole and in parts: a key with options, a token among others, the address of an overlay.
        seal("live_77_aBcD?bandwidthtest=true").unwrap();
        seal(r#"{"accounts":{"twitch":{"access":"q9w8e7r6t5y4u3","refresh":"1//0zAbCdEfGhIjKl-mN"}}}"#).unwrap();
        seal("https://alerts.example/overlay/5f0c9a77/widget?token=zyxwvutsrqpo").unwrap();
        remember("sk_fetched_4711");
        let all = "to live_77_aBcD?bandwidthtest=true, live_77_aBcD, q9w8e7r6t5y4u3, 0zAbCdEfGhIjKl-mN, https://alerts.example/overlay/5f0c9a77/widget?token=zyxwvutsrqpo, /5f0c9a77/, zyxwvutsrqpo, sk_fetched_4711.";
        assert_eq!(hide(all).unwrap(), "to •••, •••, •••, •••, •••, /•••/, •••, •••.");
        // What is too short to be one is no secret, and would only make holes.
        remember("on");
        assert_eq!(hide("Umbercast is on air").unwrap(), "Umbercast is on air");
        // An address is sealed with each letter that is typed. Its first letters can be a word of ours.
        ["stream", "streamlabs"].into_iter().for_each(remember);
        assert_eq!(hide("the stream key is missing").unwrap(), "the stream key is missing");
        // Another one looks at them right now: nothing gets lost.
        let known = KNOWN.lock().unwrap();
        let other = std::thread::spawn(|| hide("sk_fetched_4711"));
        std::thread::sleep(std::time::Duration::from_millis(10));
        drop(known);
        assert_eq!(other.join().unwrap().as_deref(), Some("•••"));
    }
}
