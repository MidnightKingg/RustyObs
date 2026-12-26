//! What is kept in the user's own part of Windows' registry. Nothing here needs an administrator.

use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_DWORD, REG_SZ, RRF_RT_REG_SZ, RegDeleteTreeW, RegGetValueW, RegSetKeyValueW};
use windows::core::{PCWSTR, Result};

use crate::{narrow, wide};

pub fn set(key: &str, name: &str, value: &str) -> Result<()> {
    let value = wide(value);
    unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, PCWSTR(wide(key).as_ptr()), PCWSTR(wide(name).as_ptr()), REG_SZ.0, Some(value.as_ptr().cast()), value.len() as u32 * 2) }.ok()
}

pub fn set_number(key: &str, name: &str, value: u32) -> Result<()> {
    unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, PCWSTR(wide(key).as_ptr()), PCWSTR(wide(name).as_ptr()), REG_DWORD.0, Some((&raw const value).cast()), 4) }.ok()
}

pub fn get(key: &str, name: &str) -> Option<String> {
    let mut value = [0u16; 1024];
    let mut long = size_of_val(&value) as u32;
    let done = unsafe { RegGetValueW(HKEY_CURRENT_USER, PCWSTR(wide(key).as_ptr()), PCWSTR(wide(name).as_ptr()), RRF_RT_REG_SZ, None, Some(value.as_mut_ptr().cast()), Some(&mut long)) };
    done.is_ok().then(|| narrow(&value))
}

/// Removes a key with all that is in it. One that is not there is as good.
pub fn remove(key: &str) -> Result<()> {
    match unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(wide(key).as_ptr())) } {
        ERROR_FILE_NOT_FOUND => Ok(()),
        error => error.ok(),
    }
}
