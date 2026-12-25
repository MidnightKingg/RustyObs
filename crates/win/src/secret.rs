//! Secrets, sealed by Windows: only this user of this computer can open them.

use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData};
use windows::core::Result;

/// A sealed secret is of no use to another program that asks Windows to open it without this.
const SALT: &[u8] = b"RustyObs stream key";

fn blob(bytes: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB { cbData: bytes.len() as u32, pbData: bytes.as_ptr().cast_mut() }
}

fn run(bytes: &[u8], work: impl FnOnce(&CRYPT_INTEGER_BLOB, &CRYPT_INTEGER_BLOB, *mut CRYPT_INTEGER_BLOB) -> Result<()>) -> Option<Vec<u8>> {
    let mut out = CRYPT_INTEGER_BLOB::default();
    work(&blob(bytes), &blob(SALT), &mut out).ok()?;
    let copy = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize) }.to_vec();
    unsafe { LocalFree(Some(HLOCAL(out.pbData.cast()))) };
    Some(copy)
}

/// `text` sealed, as letters and digits.
pub fn seal(text: &str) -> Option<String> {
    let sealed = run(text.as_bytes(), |data, salt, out| unsafe { CryptProtectData(data, None, Some(salt), None, None, CRYPTPROTECT_UI_FORBIDDEN, out) })?;
    Some(sealed.iter().map(|b| format!("{b:02x}")).collect())
}

/// What was sealed. Nothing if it was by another user, on another computer, or is damaged.
pub fn open(sealed: &str) -> Option<String> {
    let bytes: Option<Vec<u8>> = sealed.as_bytes().chunks(2).map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()).collect();
    let text = run(&bytes?, |data, salt, out| unsafe { CryptUnprotectData(data, None, Some(salt), None, None, CRYPTPROTECT_UI_FORBIDDEN, out) })?;
    String::from_utf8(text).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_is_sealed_and_opened() {
        let sealed = seal("live_123_ñ").unwrap();
        assert!(!sealed.contains("123") && sealed.len() > 100);
        assert_eq!(open(&sealed).as_deref(), Some("live_123_ñ"));
        assert_eq!((open(&sealed[2..]), open("zz"), open("")), (None, None, None));
    }
}
