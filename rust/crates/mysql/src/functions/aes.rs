//! AES_ENCRYPT and AES_DECRYPT.

use super::{Entry, special};
use crate::error::error;
use crate::expr::{Build, Expr};
use crate::front::{Cx, Front};
use crate::types::Type;
use aes::cipher::{BlockDecrypt, BlockEncrypt, KeyInit};
use aes::{Aes128, Aes192, Aes256, Block};
use fundb_engine::Result;
use fundb_store::{Arena, Kind, Value};
use sha2::Sha512;

pub const TABLE: &[Entry] = &[
    special("aes_encrypt", 2, 6, |b, args| {
        let length = args[0].t.chars().saturating_mul(4).saturating_add(16);
        Ok(function(b, args, length, |cx, arena, a| {
            run(cx, arena, a, true)
        }))
    }),
    special("aes_decrypt", 2, 6, |b, args| {
        let length = args[0].t.chars().max(1);
        Ok(function(b, args, length, |cx, arena, a| {
            run(cx, arena, a, false)
        }))
    }),
];

/// The values of `block_encryption_mode` in the order of their numbers.
pub const BLOCK_MODES: [&str; 18] = [
    "aes-128-ecb",
    "aes-192-ecb",
    "aes-256-ecb",
    "aes-128-cbc",
    "aes-192-cbc",
    "aes-256-cbc",
    "aes-128-cfb1",
    "aes-192-cfb1",
    "aes-256-cfb1",
    "aes-128-cfb8",
    "aes-192-cfb8",
    "aes-256-cfb8",
    "aes-128-cfb128",
    "aes-192-cfb128",
    "aes-256-cfb128",
    "aes-128-ofb",
    "aes-192-ofb",
    "aes-256-ofb",
];

fn function(b: &Build, args: Vec<Expr>, length: u32, f: fundb_engine::Function) -> Expr {
    b.session(Type::of(Kind::Bytes).length(length), f, args, 0)
}

const SIZE: usize = 16;

/// How the blocks depend on those before them.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Ecb,
    Cbc,
    Cfb1,
    Cfb8,
    Cfb128,
    Ofb,
}

enum Key {
    Short(Aes128),
    Middle(Aes192),
    Long(Aes256),
}

impl Key {
    fn new(key: &[u8]) -> Result<Key> {
        let wrong = |_| error(1105, "The size of the key is wrong");
        Ok(match key.len() {
            16 => Key::Short(Aes128::new_from_slice(key).map_err(wrong)?),
            24 => Key::Middle(Aes192::new_from_slice(key).map_err(wrong)?),
            _ => Key::Long(Aes256::new_from_slice(key).map_err(wrong)?),
        })
    }

    fn encrypt(&self, b: &mut [u8]) {
        let b = Block::from_mut_slice(b);
        match self {
            Key::Short(k) => k.encrypt_block(b),
            Key::Middle(k) => k.encrypt_block(b),
            Key::Long(k) => k.encrypt_block(b),
        }
    }

    fn decrypt(&self, b: &mut [u8]) {
        let b = Block::from_mut_slice(b);
        match self {
            Key::Short(k) => k.decrypt_block(b),
            Key::Middle(k) => k.decrypt_block(b),
            Key::Long(k) => k.decrypt_block(b),
        }
    }
}

fn run<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>], encrypt: bool) -> Result<Value<'a>> {
    let name = if encrypt {
        "aes_encrypt"
    } else {
        "aes_decrypt"
    };
    let settings = &cx.front::<Front>()?.settings;
    let mut parts = settings.block_encryption_mode.split('-').skip(1);
    let size = match parts.next() {
        Some("192") => 24,
        Some("256") => 32,
        _ => 16,
    };
    let mode = match parts.next() {
        Some("cbc") => Mode::Cbc,
        Some("cfb1") => Mode::Cfb1,
        Some("cfb8") => Mode::Cfb8,
        Some("cfb128") => Mode::Cfb128,
        Some("ofb") => Mode::Ofb,
        _ => Mode::Ecb,
    };
    if a.len() == 2 && mode != Mode::Ecb {
        return Err(crate::error::wrong_arguments(name));
    }
    if a[0].is_null() || a[1].is_null() {
        return Ok(Value::NULL);
    }
    let (s, secret) = (a[0].text(arena), a[1].text(arena));
    let key = match a.get(3..).filter(|o| !o.is_empty()) {
        Some(options) => derived(secret, options, size, arena)?,
        None => {
            if secret.len() > size {
                cx.warn(
                    3237,
                    format!(
                        "AES key size should be {size} bytes length or secure KDF methods hkdf or \
                         pbkdf2_hmac should be used, please provide exact AES key size or use KDF \
                         methods for better security."
                    ),
                );
            }
            let mut key = vec![0; size];
            for (i, b) in secret.iter().enumerate() {
                key[i % size] ^= b;
            }
            key
        }
    };
    let key = Key::new(&key)?;
    let mut vector = [0; SIZE];
    if mode != Mode::Ecb {
        let v = a[2].text(arena);
        let v = v.first_chunk().filter(|_| !a[2].is_null());
        vector = *v.ok_or_else(|| {
            let text = format!(
                "The initialization vector supplied to {name} is too short. Must be at least 16 \
                 bytes long"
            );
            error(1882, text)
        })?;
    } else if a.len() > 2 && !a[2].is_null() {
        cx.warn(1618, "<IV> option ignored");
    }
    let blocks = matches!(mode, Mode::Ecb | Mode::Cbc);
    if blocks && encrypt {
        // Each byte that is added tells how many there are.
        let more = SIZE - s.len() % SIZE;
        let out = arena.zeroed(s.len() + more)?;
        out.fill(more as u8);
        out[..s.len()].copy_from_slice(s);
        for b in out.as_chunks_mut::<SIZE>().0 {
            if mode == Mode::Cbc {
                xor(b, &vector);
            }
            key.encrypt(b);
            vector.copy_from_slice(b);
        }
        return Ok(Value::bytes(out));
    }
    let out = arena.zeroed(s.len())?;
    out.copy_from_slice(s);
    if !blocks {
        stream(&key, mode, vector, out, encrypt);
        return Ok(Value::bytes(out));
    }
    if s.is_empty() || !s.len().is_multiple_of(SIZE) {
        return Ok(Value::NULL);
    }
    let before = s.as_chunks::<SIZE>().0;
    for (b, before) in out.as_chunks_mut::<SIZE>().0.iter_mut().zip(before) {
        key.decrypt(b);
        if mode == Mode::Cbc {
            xor(b, &vector);
            vector.copy_from_slice(before);
        }
    }
    let more = out[out.len() - 1] as usize;
    let good =
        (1..=SIZE).contains(&more) && out[out.len() - more..].iter().all(|&b| b as usize == more);
    Ok(match good {
        true => Value::bytes(&out[..s.len() - more]),
        false => Value::NULL,
    })
}

fn xor(b: &mut [u8], with: &[u8; SIZE]) {
    b.iter_mut().zip(with).for_each(|(b, w)| *b ^= w);
}

/// The modes that encrypt a register, with which they combine 1, 8 or 128 bits at a time.
fn stream(key: &Key, mode: Mode, mut register: [u8; SIZE], text: &mut [u8], encrypt: bool) {
    let mut pad = [0; SIZE];
    for (i, b) in text.iter_mut().enumerate() {
        let at = i % SIZE;
        let from = *b;
        match mode {
            Mode::Cfb1 => {
                let mut out = 0;
                for bit in (0..8).rev() {
                    pad = register;
                    key.encrypt(&mut pad);
                    let old = from >> bit & 1;
                    let new = old ^ pad[0] >> 7;
                    out |= new << bit;
                    let next = if encrypt { new } else { old };
                    let n = u128::from_be_bytes(register) << 1 | next as u128;
                    register = n.to_be_bytes();
                }
                *b = out;
            }
            Mode::Cfb8 => {
                pad = register;
                key.encrypt(&mut pad);
                *b ^= pad[0];
                register.rotate_left(1);
                register[SIZE - 1] = if encrypt { *b } else { from };
            }
            _ => {
                if at == 0 {
                    pad = register;
                    key.encrypt(&mut pad);
                }
                *b ^= pad[at];
                register[at] = match mode {
                    Mode::Ofb => pad[at],
                    _ if encrypt => *b,
                    _ => from,
                };
            }
        }
    }
}

/// A key that is made of a secret by a method with its options: a salt, and more information or
/// how often to repeat.
fn derived<'a>(
    secret: &[u8],
    options: &[Value<'a>],
    size: usize,
    arena: &'a Arena,
) -> Result<Vec<u8>> {
    let method = options[0].s;
    let rounds = method == b"pbkdf2_hmac";
    let mut texts = [&b""[..]; 3];
    for (i, o) in options.iter().enumerate() {
        let limit = if i == 2 && rounds { 6 } else { 256 };
        let s = o.text(arena);
        if o.is_null() || s.len() >= limit {
            return Err(error(
                3238,
                format!(
                    "KDF option size is invalid, please provide valid size < {limit} bytes and \
                     not NULL"
                ),
            ));
        }
        texts[i] = s;
    }
    let mut key = vec![0; size];
    let wrong = || error(1105, "No key could be derived");
    if rounds {
        let n = match options.get(2) {
            Some(_) => std::str::from_utf8(texts[2])
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(0),
            None => 1000,
        };
        if !(1000..=65535).contains(&n) {
            return Err(error(
                3236,
                "For KDF method pbkdf2_hmac iterations value less than 1000 or more than 65535 is \
                 not allowed due to security reasons. Please provide iterations >= 1000 and \
                 iterations < 65535",
            ));
        }
        pbkdf2::pbkdf2_hmac::<Sha512>(secret, texts[1], n, &mut key);
    } else if method == b"hkdf" {
        let made = hkdf::Hkdf::<Sha512>::new(Some(texts[1]), secret);
        made.expand(texts[2], &mut key).map_err(|_| wrong())?;
    } else {
        return Err(error(
            3235,
            "KDF method name is not valid. Please use hkdf or pbkdf2_hmac method name",
        ));
    }
    Ok(key)
}
