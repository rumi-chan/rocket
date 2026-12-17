//! Start with Windows: the HKCU Run key holds the quoted path of this exe under "Rocket".

use std::io;

use winreg::RegKey;
use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const NAME: &str = "Rocket";

fn command() -> io::Result<String> {
    Ok(format!("\"{}\"", std::env::current_exe()?.display()))
}

pub fn set(enabled: bool) -> io::Result<()> {
    let run = RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(RUN, KEY_SET_VALUE)?;
    if enabled {
        run.set_value(NAME, &command()?)
    } else {
        match run.delete_value(NAME) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            r => r,
        }
    }
}

/// True only when the entry starts this exe: an entry left by a moved copy does not count.
pub fn is_enabled() -> bool {
    let value = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(RUN, KEY_READ)
        .and_then(|run| run.get_value::<String, _>(NAME));
    matches!((value, command()), (Ok(v), Ok(c)) if v == c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_then_query_roundtrip() {
        let before = is_enabled();
        set(true).unwrap();
        assert!(is_enabled());
        set(false).unwrap();
        assert!(!is_enabled());
        set(before).unwrap();
    }
}
