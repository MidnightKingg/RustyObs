//! The desktop portal: what a program asks the desktop for, and the desktop asks the user.
//! <https://flatpak.github.io/xdg-desktop-portal/docs/>

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};

use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{DynamicType, OwnedValue, Value};

pub const SERVICE: &str = "org.freedesktop.portal.Desktop";
pub const PLACE: &str = "/org/freedesktop/portal/desktop";

/// What is asked for, by names.
pub type Wishes<'a> = HashMap<&'a str, Value<'a>>;

/// Names that nobody else has used here.
fn token() -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    format!("umbercast_{}_{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed))
}

/// A part of the portal.
pub fn part<'a>(to: &Connection, name: &'a str) -> zbus::Result<Proxy<'a>> {
    Proxy::new(to, SERVICE, PLACE, format!("org.freedesktop.portal.{name}"))
}

/// Adds the name under which a session is known.
pub fn session(wishes: &mut Wishes<'_>) {
    wishes.insert("session_handle_token", token().into());
}

/// Asks, and waits for the answer: as long as it takes the user. Nothing if they do not want it.
pub fn ask<'a, B: serde::Serialize + DynamicType>(to: &Connection, part: &Proxy<'_>, what: &str, mut wishes: Wishes<'a>, body: impl FnOnce(Wishes<'a>) -> B) -> zbus::Result<Option<HashMap<String, OwnedValue>>> {
    let token = token();
    let me = to.unique_name().map(|n| n.trim_start_matches(':').replace('.', "_")).unwrap_or_default();
    // Listened to before it is asked: the answer may come at once.
    let place = format!("{PLACE}/request/{me}/{token}");
    let request = Proxy::new(to, SERVICE, place.as_str(), "org.freedesktop.portal.Request")?;
    let mut answers = request.receive_signal("Response")?;
    wishes.insert("handle_token", token.into());
    part.call_method(what, &body(wishes))?;
    let Some(answer) = answers.next() else { return Ok(None) };
    let (code, results): (u32, HashMap<String, OwnedValue>) = answer.body().deserialize()?;
    Ok((code == 0).then_some(results))
}

/// A window of Umbercast, as the portal is told of it.
pub fn parent(window: isize) -> String {
    if window == 0 { String::new() } else { format!("x11:{window:x}") }
}
