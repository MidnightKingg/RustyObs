//! Secrets, sealed by Windows: only this user of this computer can open them.

use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData};

pub use crate::known::{hide, remember};

/// A sealed secret is of no use to another program that asks Windows to open it without this.
/// It keeps the first name of the program: with another, the keys and log-ins of before could not be opened any more.
const SALT: &[u8] = b"RustyObs stream key";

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

/// Who seals them, for a sentence that begins with it.
pub const KEEPER: &str = "Windows";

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

/// Windows opens them whenever the user is there.
pub fn locked() -> bool {
    false
}

pub fn ask_again() {}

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
}
