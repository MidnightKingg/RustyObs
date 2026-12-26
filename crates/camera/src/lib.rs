//! The virtual camera of RustyObs. On Windows, other programs, such as those for video calls, load this library to see
//! what RustyObs draws: it runs in them, so nothing here may panic, wait for long or trust what it is given.
//!
//! RustyObs itself uses `memory`, in which the pictures go from one program to the other. On Linux the kernel does that,
//! and only `fit` is needed.
// The linker would like the functions of the library to be private, which is only for those who link to them.
#![allow(linker_messages)]

#[cfg(windows)]
mod dll;
#[cfg(windows)]
mod filter;
pub mod fit;
#[cfg(windows)]
pub mod memory;

#[cfg(windows)]
pub use dll::{DllCanUnloadNow, DllGetClassObject, FILE, ID};

pub const NAME: &str = "RustyObs Virtual Camera";
