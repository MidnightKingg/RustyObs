//! The user's keychain, which opens with their login. macOS gives the key in it to Umbercast only: any other program that asks
//! for it has to ask the user.

use security_framework::base::Error;
use security_framework::passwords::{get_generic_password, set_generic_password};

use crate::secret::{Key, random};

/// Who seals secrets, for a sentence that begins with it.
pub const KEEPER: &str = "Your keychain";

const NAMES: [&str; 2] = ["Umbercast", "key of saved secrets"];
/// `errSecItemNotFound`
const NONE: i32 = -25300;

/// The key that is kept there or, if there is none yet, a new one. An error if the user does not open the keychain.
pub(crate) fn ring() -> Result<Option<Key>, Error> {
    let [service, account] = NAMES;
    match get_generic_password(service, account) {
        Ok(key) => Ok(key.try_into().ok()),
        Err(e) if e.code() == NONE => {
            let Some(key): Option<Key> = random() else { return Ok(None) };
            set_generic_password(service, account, &key).map(|()| Some(key))
        }
        Err(e) => Err(e),
    }
}
