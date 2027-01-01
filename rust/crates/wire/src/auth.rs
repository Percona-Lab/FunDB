//! How clients prove that they know a password, and how passwords are stored.

use crate::codec::Reader;
use aws_lc_rs::constant_time::verify_slices_are_equal;
use aws_lc_rs::digest::{Context, SHA1_FOR_LEGACY_USE_ONLY, SHA256, digest};
use aws_lc_rs::encoding::AsDer;
use aws_lc_rs::rsa::{KeySize, OAEP_SHA1_MGF1SHA1, OaepPrivateDecryptingKey, PrivateDecryptingKey};
use zeroize::{Zeroize, Zeroizing};

/// A way to log in.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Plugin {
    CachingSha2,
    Native,
}

impl Plugin {
    pub fn name(self) -> &'static str {
        match self {
            Plugin::CachingSha2 => "caching_sha2_password",
            Plugin::Native => "mysql_native_password",
        }
    }

    pub fn from_name(name: &str) -> Option<Plugin> {
        [Plugin::CachingSha2, Plugin::Native]
            .into_iter()
            .find(|p| p.name() == name)
    }
}

/// SHA256(SHA256(password)). With it a login with `caching_sha2_password` is checked quickly and
/// without the password. It is as secret as what is stored for the account.
#[derive(Clone)]
pub struct Digest(pub(crate) [u8; 32]);

impl Drop for Digest {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

/// The random bytes that make each login different.
pub type Salt = [u8; 20];

/// Random bytes as MySQL has them: of 7 bits, and no zero or `$`.
pub fn salt() -> Salt {
    let mut salt = [0; 20];
    // This fails only if the system has no random numbers, where nobody should log in.
    aws_lc_rs::rand::fill(&mut salt).expect("random numbers");
    salt.map(|b| match b & 0x7f {
        0 | b'$' => b'%',
        b => b,
    })
}

/// SHA-256 of all parts together.
fn sha256(parts: &[&[u8]]) -> Zeroizing<[u8; 32]> {
    let mut c = Context::new(&SHA256);
    parts.iter().for_each(|p| c.update(p));
    let mut out = Zeroizing::new([0; 32]);
    out.copy_from_slice(c.finish().as_ref());
    out
}

fn sha1(parts: &[&[u8]]) -> [u8; 20] {
    let mut c = Context::new(&SHA1_FOR_LEGACY_USE_ONLY);
    parts.iter().for_each(|p| c.update(p));
    let mut out = [0; 20];
    out.copy_from_slice(c.finish().as_ref());
    out
}

fn same(a: &[u8], b: &[u8]) -> bool {
    verify_slices_are_equal(a, b).is_ok()
}

fn mix(a: &mut [u8], b: &[u8]) {
    a.iter_mut().zip(b).for_each(|(a, b)| *a ^= b);
}

/// Checks the answer SHA256(password) XOR SHA256(digest + salt).
pub fn answers_digest(d: &Digest, salt: &Salt, answer: &[u8]) -> bool {
    let Ok(mut first) = <[u8; 32]>::try_from(answer).map(Zeroizing::new) else {
        return false;
    };
    mix(&mut *first, &*sha256(&[&d.0, salt]));
    same(&*sha256(&[&*first]), &d.0)
}

pub fn digest_of(password: &[u8]) -> Digest {
    Digest(*sha256(&[&*sha256(&[password])]))
}

/// Checks the answer SHA1(password) XOR SHA1(salt + SHA1(SHA1(password))). `stored` is a star and
/// the hexadecimal digits of the last part.
pub fn answers_native(stored: &[u8], salt: &Salt, answer: &[u8]) -> bool {
    let (Some(stored), Ok(mut first)) = (from_hex(stored), <[u8; 20]>::try_from(answer)) else {
        return false;
    };
    mix(&mut first, &sha1(&[salt, &stored]));
    let valid = same(&sha1(&[&first]), &stored);
    first.zeroize();
    valid
}

/// Proves to a client of MariaDB, which has the same password, that `certificate` belongs to this
/// server. Nobody has to sign it then.
pub fn vouch(stored: &[u8], salt: &Salt, certificate: &[u8; 32]) -> Option<String> {
    let all = sha256(&[&from_hex(stored)?, salt, certificate]);
    let digits: String = all.iter().map(|b| format!("{b:02X}")).collect();
    Some(format!("\x01{digits}"))
}

pub fn fingerprint(certificate: &[u8]) -> [u8; 32] {
    *sha256(&[certificate])
}

fn from_hex(s: &[u8]) -> Option<[u8; 20]> {
    let s: &[u8; 40] = s.strip_prefix(b"*")?.try_into().ok()?;
    let digit = |c: u8| (c as char).to_digit(16);
    let mut out = [0; 20];
    for (o, pair) in out.iter_mut().zip(s.as_chunks::<2>().0) {
        *o = (digit(pair[0])? << 4 | digit(pair[1])?) as u8;
    }
    Some(out)
}

/// What is stored for an account with this password: nothing if it is empty. Returns None if the
/// password is too long.
pub fn hash_password(plugin: Plugin, password: &[u8]) -> Option<Vec<u8>> {
    if password.is_empty() {
        return Some(vec![]);
    }
    match plugin {
        Plugin::Native => {
            let twice = sha1(&[&sha1(&[password])]);
            let digits: String = twice.iter().map(|b| format!("{b:02X}")).collect();
            Some(format!("*{digits}").into_bytes())
        }
        Plugin::CachingSha2 => crypt(password, &salt(), 5),
    }
}

/// Whether `stored` is what `hash_password` has made of this password. This takes a while with
/// `CachingSha2`.
pub fn matches_password(plugin: Plugin, stored: &[u8], password: &[u8]) -> bool {
    if stored.is_empty() || password.is_empty() {
        return stored.is_empty() && password.is_empty();
    }
    match plugin {
        Plugin::Native => hash_password(plugin, password).is_some_and(|h| same(&h, stored)),
        Plugin::CachingSha2 => {
            let Some((salt, thousands)) = parse_crypt(stored) else {
                return false;
            };
            crypt(password, salt, thousands).is_some_and(|h| same(&h, stored))
        }
    }
}

/// The longest password that MySQL takes. The time for a longer one would grow with it.
const LONGEST: usize = 256;

/// `$A$005$`, a salt of 20 bytes and 43 characters of the hash.
fn parse_crypt(stored: &[u8]) -> Option<(&[u8], u32)> {
    let mut r = Reader(stored);
    if r.take(3)? != b"$A$" {
        return None;
    }
    let thousands = u32::from_str_radix(std::str::from_utf8(r.take(3)?).ok()?, 16).ok()?;
    if r.u8()? != b'$' || thousands == 0 {
        return None;
    }
    let salt = r.take(20)?;
    (r.0.len() == 43).then_some((salt, thousands))
}

/// SHA-crypt as Ulrich Drepper has specified it, with a salt of 20 bytes and MySQL's prefix.
fn crypt(password: &[u8], salt: &[u8], thousands: u32) -> Option<Vec<u8>> {
    let n = password.len();
    if n > LONGEST {
        return None;
    }
    // `n` bytes of a digest that is repeated.
    let repeated = |d: &[u8; 32], n: usize| {
        Zeroizing::new(d.iter().copied().cycle().take(n).collect::<Vec<u8>>())
    };

    let b = sha256(&[password, salt, password]);
    let mut c = Context::new(&SHA256);
    c.update(password);
    c.update(salt);
    c.update(&repeated(&b, n));
    let mut bits = n;
    while bits > 0 {
        c.update(if bits & 1 == 1 { &*b } else { password });
        bits >>= 1;
    }
    let mut a = Zeroizing::new([0; 32]);
    a.copy_from_slice(c.finish().as_ref());

    let mut c = Context::new(&SHA256);
    (0..n).for_each(|_| c.update(password));
    let mut p = Zeroizing::new([0; 32]);
    p.copy_from_slice(c.finish().as_ref());
    let p = repeated(&p, n);
    let mut c = Context::new(&SHA256);
    (0..16 + a[0] as usize).for_each(|_| c.update(salt));
    let mut s = [0; 32];
    s.copy_from_slice(c.finish().as_ref());
    let s = repeated(&s, salt.len());

    // All of a round together, which is faster than to hand over the parts.
    let mut text = Zeroizing::new(Vec::with_capacity(32 + 2 * n + salt.len()));
    for i in 0..thousands * 1000 {
        text.clear();
        text.extend_from_slice(if i % 2 == 1 { &p } else { &*a });
        if i % 3 != 0 {
            text.extend_from_slice(&s);
        }
        if i % 7 != 0 {
            text.extend_from_slice(&p);
        }
        text.extend_from_slice(if i % 2 == 1 { &*a } else { &p });
        a.copy_from_slice(digest(&SHA256, &text).as_ref());
    }

    let mut out = format!("$A${thousands:03X}$").into_bytes();
    out.extend_from_slice(salt);
    let mut put = |bytes: [u8; 3], characters: usize| {
        const ALPHABET: &[u8; 64] =
            b"./0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
        let mut n = u32::from_be_bytes([0, bytes[0], bytes[1], bytes[2]]);
        for _ in 0..characters {
            out.push(ALPHABET[(n & 63) as usize]);
            n >>= 6;
        }
    };
    let (mut x, mut y, mut z) = (0, 10, 20);
    for _ in 0..10 {
        put([a[x], a[y], a[z]], 4);
        (x, y, z) = (z + 1, x + 1, y + 1);
    }
    put([0, a[31], a[30]], 3);
    Some(out)
}

/// A key that protects passwords on connections without TLS. It takes a while to make.
pub struct LoginKey {
    key: OaepPrivateDecryptingKey,
    /// The public part as clients get it.
    pub(crate) public: String,
}

impl LoginKey {
    pub fn generate() -> Result<LoginKey, aws_lc_rs::error::Unspecified> {
        let key = PrivateDecryptingKey::generate(KeySize::Rsa2048)?;
        let der = key.public_key().as_der()?;
        let text = pem::Pem::new("PUBLIC KEY", der.as_ref());
        let lines = pem::EncodeConfig::new().set_line_ending(pem::LineEnding::LF);
        Ok(LoginKey {
            key: OaepPrivateDecryptingKey::new(key)?,
            public: pem::encode_config(&text, lines),
        })
    }

    /// Decrypts a password that was mixed with the salt and then encrypted.
    pub(crate) fn open(&self, encrypted: &[u8], salt: &Salt) -> Option<Zeroizing<Vec<u8>>> {
        let mut out = Zeroizing::new(vec![0; self.key.min_output_size()]);
        let n = self
            .key
            .decrypt(&OAEP_SHA1_MGF1SHA1, encrypted, &mut out, None)
            .ok()?
            .len();
        out.truncate(n);
        out.iter_mut()
            .zip(salt.iter().cycle())
            .for_each(|(b, s)| *b ^= s);
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha_crypt() {
        // Made by the Go version, whose hashes MySQL takes, see reference/wire.
        for line in include_str!("../testdata/passwords.txt").lines() {
            let f: Vec<_> = line.split(' ').collect();
            let (plugin, password) = (Plugin::from_name(f[0]).unwrap(), unhex(f[1]));
            let stored = unhex(f[2]);
            assert!(matches_password(plugin, &stored, &password), "{line}");
            assert!(!matches_password(plugin, &stored, b"other"));
            let again = hash_password(plugin, &password).unwrap();
            assert!(matches_password(plugin, &again, &password));
        }
        assert!(!matches_password(
            Plugin::CachingSha2,
            b"$A$005$short",
            b"x"
        ));
        assert!(!matches_password(Plugin::CachingSha2, b"", b"x"));
        assert!(matches_password(Plugin::CachingSha2, b"", b""));
    }

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len() / 2)
            .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn vouching() {
        // Recorded from MariaDB 12.3.4, for the password `secret`.
        let salt = unhex("5a4d5236562d7b4a3d32225258442a455e284875");
        let certificate = "b2a3b29abc5a28c431d1efedaa7695e702d8828ec996b2febada0d0210d126aa";
        let proof = vouch(
            b"*14E65567ABDB5135D0CFD9A70B3032C179A49EE7",
            &salt.try_into().unwrap(),
            &unhex(certificate).try_into().unwrap(),
        );
        let recorded = "\x01FDB46E6EA5C3CBE986C235A552EF21F47E8D5BD555841AD3501612936F485205";
        assert_eq!(proof.unwrap(), recorded);
    }

    #[test]
    fn answers() {
        let salt = salt();
        let digest = digest_of(b"secret");
        let mut answer = *sha256(&[b"secret"]);
        mix(&mut answer, &*sha256(&[&digest.0, &salt]));
        assert!(answers_digest(&digest, &salt, &answer));
        answer[0] ^= 1;
        assert!(!answers_digest(&digest, &salt, &answer));
        assert!(!answers_digest(&digest, &salt, &answer[1..]));

        let stored = hash_password(Plugin::Native, b"secret").unwrap();
        assert_eq!(stored, b"*14E65567ABDB5135D0CFD9A70B3032C179A49EE7");
        let mut answer = sha1(&[b"secret"]);
        mix(&mut answer, &sha1(&[&salt, &sha1(&[&sha1(&[b"secret"])])]));
        assert!(answers_native(&stored, &salt, &answer));
        answer[19] ^= 1;
        assert!(!answers_native(&stored, &salt, &answer));
        assert!(!answers_native(b"*14", &salt, &answer));
    }
}
