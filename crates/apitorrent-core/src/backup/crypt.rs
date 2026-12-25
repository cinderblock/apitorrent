//! Encrypting a backup with a passphrase, as an age file (<https://age-encryption.org/v1>): the
//! `age` program opens one, too.

use apitorrent_text::{Text, text};
use std::io::{self, BufReader, Read, Seek as _, Write};

use age::secrecy::SecretString;
use age::{DecryptError, Decryptor, Encryptor, scrypt};
use apitorrent_types::backup::{MAX_PASSPHRASE, MIN_PASSPHRASE};

/// How every age file starts.
const START: &[u8] = b"age-encryption.org/v1\n";
/// What it takes to try a passphrase: 2^18 rounds, a quarter of a gigabyte, and about a second.
/// It is what the `age` program uses.
const WORK: u8 = 18;
/// The most that is spent on a file from elsewhere: four times as much.
const MAX_WORK: u8 = 20;

/// Why a file can't be decrypted.
#[derive(Debug)]
pub(super) enum Locked {
    /// With this passphrase.
    WrongPassphrase,
    Broken(String),
}

pub(super) fn check(passphrase: &str) -> Result<(), Text> {
    if passphrase.chars().count() < MIN_PASSPHRASE {
        return Err(text!(
            "a backup's passphrase needs at least {least} characters",
            least = MIN_PASSPHRASE
        ));
    }
    if passphrase.len() > MAX_PASSPHRASE {
        return Err(text!(
            "a backup's passphrase can be at most {most} bytes",
            most = MAX_PASSPHRASE
        ));
    }
    Ok(())
}

/// Whether `file` is encrypted. It is then at its start.
pub(super) fn is_encrypted(mut file: &std::fs::File) -> io::Result<bool> {
    let mut start = Vec::new();
    file.rewind()?;
    file.take(START.len() as u64).read_to_end(&mut start)?;
    file.rewind()?;
    Ok(start == START)
}

pub(super) fn encrypt(
    mut from: impl Read,
    to: impl Write,
    passphrase: &SecretString,
) -> io::Result<()> {
    let mut recipient = scrypt::Recipient::new(passphrase.clone());
    recipient.set_work_factor(WORK);
    let to_all = std::iter::once(&recipient as &dyn age::Recipient);
    let encryptor = Encryptor::with_recipients(to_all).map_err(io::Error::other)?;
    let mut to = encryptor.wrap_output(to)?;
    io::copy(&mut from, &mut to)?;
    to.finish()?.flush()
}

pub(super) fn decrypt(
    from: impl Read,
    mut to: impl Write,
    passphrase: &SecretString,
) -> Result<(), Locked> {
    let failed = |e: DecryptError| match e {
        DecryptError::DecryptionFailed
        | DecryptError::KeyDecryptionFailed
        | DecryptError::NoMatchingKeys => Locked::WrongPassphrase,
        other => Locked::Broken(other.to_string()),
    };
    let from = Decryptor::new_buffered(BufReader::new(from)).map_err(failed)?;
    if !from.is_scrypt() {
        return Err(Locked::Broken(
            "it is encrypted with a key, not with a passphrase".into(),
        ));
    }
    let mut identity = scrypt::Identity::new(passphrase.clone());
    identity.set_max_work_factor(MAX_WORK);
    let mut from = from
        .decrypt(std::iter::once(&identity as &dyn age::Identity))
        .map_err(failed)?;
    // Every piece is checked, and so is the end.
    io::copy(&mut from, &mut to)
        .and_then(|_| to.flush())
        .map_err(|e| Locked::Broken(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secret(s: &str) -> SecretString {
        SecretString::from(s.to_owned())
    }

    #[test]
    fn only_the_passphrase_opens_it() {
        let right = secret("correct horse battery");
        let plain: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let mut locked = Vec::new();
        encrypt(&plain[..], &mut locked, &right).unwrap();
        assert!(locked.starts_with(START));
        assert!(!locked.windows(16).any(|w| w == &plain[..16]));
        let open = |bytes: &[u8], with: &SecretString| {
            let mut out = Vec::new();
            decrypt(bytes, &mut out, with).map(|()| out)
        };
        assert_eq!(open(&locked, &right).unwrap(), plain);
        assert!(matches!(
            open(&locked, &secret("correct horse batterz")),
            Err(Locked::WrongPassphrase)
        ));
        // Changed or cut short.
        let mut changed = locked.clone();
        let at = locked.len() - 1000;
        changed[at] ^= 1;
        for bad in [&changed[..], &locked[..70_000], &locked[..START.len()]] {
            assert!(matches!(open(bad, &right), Err(Locked::Broken(_))));
        }
    }

    #[test]
    fn passphrases() {
        assert!(check("1234567").is_err());
        assert!(check("12345678").is_ok());
        assert!(check(&"x".repeat(MAX_PASSPHRASE + 1)).is_err());
    }
}
