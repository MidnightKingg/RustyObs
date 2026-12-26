//! The user's keyring, which is the Secret Service, as GNOME and KDE have it:
//! <https://specifications.freedesktop.org/secret-service>

use std::collections::HashMap;

use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

use crate::secret::{Key, random};

/// Who seals secrets, for a sentence that begins with it.
pub const KEEPER: &str = "Your keyring";

const SERVICE: &str = "org.freedesktop.secrets";
const NOWHERE: &str = "/";

/// What the key is found by.
fn marks() -> HashMap<&'static str, &'static str> {
    HashMap::from([("xdg:schema", "io.github.midnightkingg.Umbercast"), ("application", "Umbercast"), ("what", "key of saved secrets")])
}

/// The key that is kept there or, if there is none yet, a new one. Nothing if the user does not open the keyring.
pub(crate) fn ring() -> zbus::Result<Option<Key>> {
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
    let key: Key = random().ok_or_else(|| zbus::Error::Failure("no random numbers".into()))?;
    let about = HashMap::from([("org.freedesktop.Secret.Item.Label", Value::from("Umbercast")), ("org.freedesktop.Secret.Item.Attributes", Value::from(marks()))]);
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
