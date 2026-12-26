//! The library that Windows loads into other programs.

use std::ffi::c_void;

use windows::Win32::Foundation::{CLASS_E_CLASSNOTAVAILABLE, E_POINTER, S_FALSE};
use windows::core::{GUID, HRESULT, Interface};

use crate::filter;

/// The number that Windows knows the camera by.
pub const ID: GUID = GUID::from_u128(0x7d2c8f4a_61b3_4e0e_9a57_c3f08e2d416b);
/// The library, which is beside the program.
pub const FILE: &str = "umbercast_camera.dll";

/// Windows asks for the maker of the camera here.
///
/// # Safety
///
/// Only for Windows: `class` and `wanted` have to point to numbers, and `out` to where a pointer fits.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllGetClassObject(class: *const GUID, wanted: *const GUID, out: *mut *mut c_void) -> HRESULT {
    if class.is_null() || wanted.is_null() || out.is_null() {
        return E_POINTER;
    }
    unsafe {
        *out = std::ptr::null_mut();
        if *class != ID {
            return CLASS_E_CLASSNOTAVAILABLE;
        }
        filter::maker().query(wanted, out)
    }
}

/// It stays loaded: a thread of it may be at its last lines when its last object is gone.
#[unsafe(no_mangle)]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    S_FALSE
}
