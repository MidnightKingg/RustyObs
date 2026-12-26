//! Which secrets there are, so that none of them gets into a log.

use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secret::seal;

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
