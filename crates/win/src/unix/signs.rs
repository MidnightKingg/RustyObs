//! What is printed on keys, by the numbers that Windows gives them.

/// Signs on keys, with their numbers.
pub(crate) const SIGNS: [(char, u16); 11] = [(';', 0xBA), ('=', 0xBB), (',', 0xBC), ('-', 0xBD), ('.', 0xBE), ('/', 0xBF), ('`', 0xC0), ('[', 0xDB), ('\\', 0xDC), (']', 0xDD), ('\'', 0xDE)];

/// What is printed on a key.
pub fn printed(key: u16) -> Option<char> {
    match key {
        0x30..=0x39 | 0x41..=0x5A => char::from_u32(key.into()),
        _ => SIGNS.iter().find(|(_, number)| *number == key).map(|(c, _)| *c),
    }
}
