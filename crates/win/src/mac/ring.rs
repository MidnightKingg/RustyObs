//! The user's keychain, which opens with their login. macOS gives the key in it to Umbercast only: any other program that asks
//! for it has to ask the user.

use std::env;

use security_framework::base::Error;
use security_framework::passwords::{get_generic_password, set_generic_password};

use crate::secret::{Key, random};

/// Who seals secrets, for a sentence that begins with it.
pub const KEEPER: &str = "Your keychain";

const ACCOUNT: &str = "key of saved secrets";
/// `errSecItemNotFound`
const NONE: i32 = -25300;

/// The key that is kept there or, if there is none yet, a new one. An error if the user does not open the keychain.
pub(crate) fn ring() -> Result<Option<Key>, Error> {
    // The tests are other programs, after each change anew, and macOS would ask for each of them. Cargo has them in this folder.
    let tested = cfg!(debug_assertions) && env::current_exe().is_ok_and(|me| me.parent().is_some_and(|folder| folder.ends_with("deps")));
    if tested { Ok(random()) } else { kept("Umbercast") }
}

fn kept(service: &str) -> Result<Option<Key>, Error> {
    match get_generic_password(service, ACCOUNT) {
        Ok(key) => Ok(key.try_into().ok()),
        Err(e) if e.code() == NONE => {
            let Some(key): Option<Key> = random() else { return Ok(None) };
            set_generic_password(service, ACCOUNT, &key).map(|()| Some(key))
        }
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use security_framework::passwords::delete_generic_password;

    use super::*;

    #[test]
    #[ignore = "uses the keychain: run it on a Mac of its own"]
    fn the_key_stays_in_the_keychain() {
        let service = format!("Umbercast test {}", std::process::id());
        let key = kept(&service).unwrap().expect("a new one");
        assert_eq!(kept(&service).unwrap(), Some(key));
        delete_generic_password(&service, ACCOUNT).unwrap();
        assert_ne!(kept(&service).unwrap(), Some(key));
        delete_generic_password(&service, ACCOUNT).unwrap();
    }
}
