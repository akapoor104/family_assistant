//! The recovery sheet: the two keys that are never stored with a backup,
//! printed at setup for the admin to keep offline (ARCHITECTURE section 11).
//!
//! - The master key, as 16 groups of four hex digits and a check code, so
//!   it can be typed back in by hand with `fa-cli key restore`.
//! - The backup secret key (an age hybrid post-quantum identity), printed in
//!   groups; spaces are ignored when it is typed back in.

use std::fmt::Write as _;
use std::io::BufRead;

use age::secrecy::ExposeSecret;
use anyhow::{Result, bail};
use fa_store::{MASTER_KEY_LEN, MasterKey};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

const HEX_DIGITS: usize = MASTER_KEY_LEN * 2;
/// Length of a backup secret key: `AGE-SECRET-KEY-PQ-1`, 32 bytes in Bech32
/// and a six-character checksum.
const IDENTITY_LEN: usize = 19 + 52 + 6;

/// Check code of a master key: the start of its SHA-256, as `xxxx-xxxx`.
/// Short enough to compare by eye, and says nothing useful about the key.
#[must_use]
pub fn check_code(key: &MasterKey) -> String {
    let digest = Sha256::new()
        .chain_update(b"fa master key check v1\0")
        .chain_update(key.as_bytes())
        .finalize();
    format!(
        "{:02x}{:02x}-{:02x}{:02x}",
        digest[0], digest[1], digest[2], digest[3]
    )
}

/// The master key as four lines of four groups of four hex digits.
fn master_key_lines(key: &MasterKey) -> Zeroizing<String> {
    let mut out = Zeroizing::new(String::with_capacity(100));
    for (i, byte) in key.as_bytes().iter().enumerate() {
        if i > 0 && i % 8 == 0 {
            out.push('\n');
        } else if i > 0 && i % 2 == 0 {
            out.push(' ');
        }
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// The backup secret key split into groups of eight characters.
fn grouped(secret: &str) -> Zeroizing<String> {
    let mut out = Zeroizing::new(String::with_capacity(secret.len() * 2));
    for (i, c) in secret.chars().enumerate() {
        if i > 0 && i % 40 == 0 {
            out.push('\n');
        } else if i > 0 && i % 8 == 0 {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

fn indent(text: &str) -> String {
    text.lines().map(|l| format!("    {l}\n")).collect()
}

/// Section 1 of the sheet alone: the master key and its check code. Printed
/// after a rotation so the admin can replace that section.
#[must_use]
pub fn master_key_section(key: &MasterKey) -> Zeroizing<String> {
    let mut s = Zeroizing::new(String::new());
    s.push_str("1. MASTER KEY  (typed back in with: fa-cli key restore)\n\n");
    s.push_str(&indent(&master_key_lines(key)));
    let _ = writeln!(s, "    check {}\n", check_code(key));
    s
}

/// The whole sheet, ready to print.
#[must_use]
pub fn render(key: &MasterKey, identity: &age::pq::Identity, date: &str) -> Zeroizing<String> {
    let secret = identity.to_string();
    let mut s = Zeroizing::new(String::new());
    s.push_str("==================================================================\n");
    s.push_str("  FAMILY ASSISTANT - RECOVERY SHEET\n");
    let _ = writeln!(s, "  Created {date}");
    s.push_str("==================================================================\n\n");
    s.push_str("Keep this sheet on paper, offline and safe, for example with the\n");
    s.push_str("house papers. Anyone holding it and a backup can read the family's\n");
    s.push_str("data. Without it, backups cannot be opened and a new server cannot\n");
    s.push_str("read the old data. Do not keep a copy on the server.\n\n");
    s.push_str(&master_key_section(key));
    s.push_str("2. BACKUP SECRET KEY  (typed in when running: fa-cli restore)\n\n");
    s.push_str(&indent(&grouped(secret.expose_secret())));
    s.push_str("\nTo restore, follow \"Restore\" in deploy/README.md.\n");
    s
}

/// Reads a master key typed from the sheet: lines of hex digits (spaces
/// ignored), then a line holding the check code, optionally after the word
/// `check`. Fails without returning a key if anything does not match.
pub fn read_master_key(
    input: &mut impl BufRead,
    mut prompt: impl FnMut(&str),
) -> Result<MasterKey> {
    let mut hex = Zeroizing::new(String::with_capacity(HEX_DIGITS));
    prompt("Master key from the recovery sheet (four lines):");
    while hex.len() < HEX_DIGITS {
        let line = read_line(input)?;
        for c in line.chars().filter(|c| !c.is_whitespace()) {
            if !c.is_ascii_hexdigit() {
                bail!("the master key holds only the digits 0-9 and letters a-f; found {c:?}");
            }
            hex.push(c.to_ascii_lowercase());
        }
    }
    if hex.len() != HEX_DIGITS {
        bail!(
            "the master key has {HEX_DIGITS} digits; {} were typed",
            hex.len()
        );
    }
    let mut bytes = Zeroizing::new([0u8; MASTER_KEY_LEN]);
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).expect("checked hex digits");
    }
    let key = MasterKey::from_bytes(*bytes);

    prompt("Check code from the sheet (xxxx-xxxx):");
    let line = read_line(input)?;
    let typed = line.trim();
    let typed = typed.strip_prefix("check").unwrap_or(typed).trim();
    if !typed.eq_ignore_ascii_case(&check_code(&key)) {
        bail!("the check code does not match: the master key was mistyped");
    }
    Ok(key)
}

/// Reads a backup secret key typed from the sheet; spaces and line breaks
/// are ignored, so it can span several lines. Reads until it parses.
pub fn read_identity(
    input: &mut impl BufRead,
    mut prompt: impl FnMut(&str),
) -> Result<age::pq::Identity> {
    prompt("Backup secret key from the recovery sheet (AGE-SECRET-KEY-PQ-1...):");
    let mut text = Zeroizing::new(String::new());
    loop {
        let line = read_line(input)?;
        text.extend(line.chars().filter(|c| !c.is_whitespace()));
        if text.is_empty() {
            continue;
        }
        match text.to_ascii_uppercase().parse::<age::pq::Identity>() {
            Ok(identity) => return Ok(identity),
            // Keep reading while it could still be the start of a key.
            Err(_) if text.len() < IDENTITY_LEN => {}
            Err(e) => bail!("not a backup secret key: {e}"),
        }
    }
}

fn read_line(input: &mut impl BufRead) -> Result<Zeroizing<String>> {
    let mut line = Zeroizing::new(String::new());
    if input.read_line(&mut line)? == 0 {
        bail!("input ended early");
    }
    Ok(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_key() -> MasterKey {
        let mut bytes = [0u8; 32];
        for (i, b) in bytes.iter_mut().enumerate() {
            *b = u8::try_from(i * 7 + 3).unwrap();
        }
        MasterKey::from_bytes(bytes)
    }

    /// Lines of the sheet's numbered section `n`.
    fn section(sheet: &str, n: &str) -> String {
        sheet
            .split_once(&format!("{n}. "))
            .unwrap()
            .1
            .lines()
            .skip(2)
            .take_while(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn sheet_round_trips_both_keys() {
        let key = sample_key();
        let identity = age::pq::Identity::generate();
        let sheet = render(&key, &identity, "2026-12-06");
        assert!(sheet.contains("Created 2026-12-06"));

        let typed = format!("{}\n", section(&sheet, "1"));
        let back = read_master_key(&mut typed.as_bytes(), |_| {}).unwrap();
        assert_eq!(back.as_bytes(), key.as_bytes());

        // Typed in lower case and with the sheet's grouping.
        let typed = format!("{}\n", section(&sheet, "2").to_lowercase());
        let back = read_identity(&mut typed.as_bytes(), |_| {}).unwrap();
        assert_eq!(
            back.to_string().expose_secret(),
            identity.to_string().expose_secret()
        );
    }

    #[test]
    fn master_key_layout_and_check_code() {
        let key = sample_key();
        let lines = master_key_lines(&key);
        let lines: Vec<_> = lines.lines().collect();
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[0], "030a 1118 1f26 2d34");
        let code = check_code(&key);
        assert_eq!(code.len(), 9);
        assert_ne!(code, check_code(&MasterKey::from_bytes([0; 32])));
    }

    #[test]
    fn mistyped_master_key_is_refused() {
        let key = sample_key();
        let good = format!(
            "{}\ncheck {}\n",
            master_key_lines(&key).as_str(),
            check_code(&key)
        );
        assert!(read_master_key(&mut good.as_bytes(), |_| {}).is_ok());

        let swapped = good.replacen("030a", "0a03", 1);
        let err = read_master_key(&mut swapped.as_bytes(), |_| {}).unwrap_err();
        assert!(err.to_string().contains("check code"));

        let letter = good.replacen("030a", "030g", 1);
        assert!(read_master_key(&mut letter.as_bytes(), |_| {}).is_err());

        let long = format!(
            "{}ab\n{}\n",
            master_key_lines(&key).as_str(),
            check_code(&key)
        );
        assert!(read_master_key(&mut long.as_bytes(), |_| {}).is_err());

        let short = "030a 1118\n";
        assert!(read_master_key(&mut short.as_bytes(), |_| {}).is_err());
    }

    #[test]
    fn mistyped_identity_is_refused() {
        let identity = age::pq::Identity::generate();
        let text = identity.to_string().expose_secret().to_owned();
        let mut bad = text.clone().into_bytes();
        let last = bad.len() - 1;
        bad[last] = if bad[last] == b'Q' { b'P' } else { b'Q' };
        bad.push(b'\n');
        assert!(read_identity(&mut bad.as_slice(), |_| {}).is_err());
        assert!(read_identity(&mut "nonsense\n".as_bytes(), |_| {}).is_err());
    }
}
