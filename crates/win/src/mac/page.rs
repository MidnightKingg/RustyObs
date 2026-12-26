//! Web pages. shortcut: none are shown here yet; a source or a dock with one says so.

use std::path::PathBuf;

use crate::gpu::{Gpu, Picture};
pub use crate::site::{At, Place, Seen, Site, Touch, is_open_to_others};

#[derive(Clone)]
pub struct Pages;

/// A page, open until this is dropped.
pub struct Page;

impl Pages {
    pub fn start(_: PathBuf) -> Self {
        Self
    }

    pub fn open(&self, _: &Gpu, _: Site) -> Page {
        Page
    }

    pub fn dock(&self, _: isize, _: Site) -> Page {
        Page
    }
}

impl Page {
    pub fn picture(&self) -> Option<Picture> {
        None
    }

    pub fn trouble(&self) -> Option<String> {
        Some("Umbercast for the Mac shows no web pages yet.".into())
    }

    pub fn seen(&self, _: Seen) {}

    pub fn place(&self, _: &Place) {}

    pub fn refresh(&self) {}

    pub fn touch(&self, _: Touch) {}
}
