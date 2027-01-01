//! How a connection begins, and how it changes its user.

use crate::auth::{self, Digest, LoginKey, Plugin, Salt};
use crate::channel::Channel;
use crate::codec::{Reader, put_bytes};
use crate::compress::{Compression, Method};
use crate::conn::{Config, Handler};
use crate::error::{Error, SqlError};
use crate::link::Link;
use crate::protocol::capability as cap;
use crate::tls::Tls;
use std::io;
use std::sync::{Arc, LazyLock};
use zeroize::Zeroizing;

/// Somebody who wants to log in.
pub struct Login<'a> {
    pub user: &'a [u8],
    /// What to use at first, or nothing.
    pub database: &'a [u8],
    pub attributes: Attributes<'a>,
    /// What both the client and the server can do.
    pub capabilities: u32,
    /// The number of the collation that the client has asked for, 0 if it has not.
    pub collation: u16,
    pub link: &'a Arc<Link>,
    /// The version of TLS and the cipher.
    pub tls: Option<(&'static str, &'static str)>,
    /// The connection had another user before. Its session starts anew.
    pub again: bool,
}

impl Login<'_> {
    /// Whether nobody else can have listened.
    pub fn is_secure(&self) -> bool {
        self.tls.is_some() || self.link.is_private()
    }
}

/// Names and values with which a client describes itself.
#[derive(Clone, Copy, Default)]
pub struct Attributes<'a>(&'a [u8]);

impl<'a> Iterator for Attributes<'a> {
    type Item = (&'a [u8], &'a [u8]);

    fn next(&mut self) -> Option<Self::Item> {
        let mut r = Reader(self.0);
        let pair = (r.bytes()?, r.bytes()?);
        self.0 = r.0;
        Some(pair)
    }
}

/// What is known about the one who logs in.
pub struct Account {
    /// False if there is no such account. The client cannot tell this from a wrong password.
    pub exists: bool,
    pub plugin: Plugin,
    /// What `hash_password` has made. Nothing if there is no password.
    pub stored: Vec<u8>,
    /// The same of a former password that is still valid, or nothing.
    pub older: Vec<u8>,
    /// What an earlier login with the stored password has left.
    pub digest: Option<Digest>,
}

/// The part of a handshake or of COM_CHANGE_USER that is about the user.
#[derive(Default)]
pub struct Request {
    user: Vec<u8>,
    answer: Zeroizing<Vec<u8>>,
    database: Vec<u8>,
    plugin: Vec<u8>,
    attributes: Vec<u8>,
    collation: u16,
}

impl Request {
    /// Reads a response to the greeting, after the fixed part.
    fn read(r: &mut Reader, capabilities: u32) -> Option<Request> {
        let has = |c| capabilities & c != 0;
        let mut q = Request {
            user: r.text()?.to_vec(),
            ..Request::default()
        };
        q.answer = Zeroizing::new(
            if has(cap::PLUGIN_AUTH_LENENC_CLIENT_DATA) {
                r.bytes()?
            } else {
                r.short_bytes()?
            }
            .to_vec(),
        );
        if has(cap::CONNECT_WITH_DB) && !r.0.is_empty() {
            q.database = r.text()?.to_vec();
        }
        q.read_rest(r, has(cap::PLUGIN_AUTH), has(cap::CONNECT_ATTRS))?;
        Some(q)
    }

    /// Reads COM_CHANGE_USER.
    pub fn read_change(packet: &[u8], capabilities: u32) -> Option<Request> {
        let (has, r) = (|c| capabilities & c != 0, &mut Reader(packet));
        let mut q = Request {
            user: r.text()?.to_vec(),
            answer: Zeroizing::new(r.short_bytes()?.to_vec()),
            database: r.text()?.to_vec(),
            ..Request::default()
        };
        if !r.0.is_empty() {
            q.collation = r.u16()?;
        }
        q.read_rest(r, has(cap::PLUGIN_AUTH), has(cap::CONNECT_ATTRS))?;
        Some(q)
    }

    fn read_rest(&mut self, r: &mut Reader, plugin: bool, attributes: bool) -> Option<()> {
        self.plugin = if plugin && !r.0.is_empty() {
            r.text()?.to_vec()
        } else {
            Plugin::Native.name().into()
        };
        if attributes && !r.0.is_empty() {
            let all = r.bytes()?;
            let mut names = Attributes(all);
            while names.next().is_some() {}
            if !names.0.is_empty() {
                return None;
            }
            self.attributes = all.to_vec();
        }
        Some(())
    }

    fn login<'a>(&'a self, c: &'a Channel, again: bool) -> Login<'a> {
        Login {
            user: &self.user,
            database: &self.database,
            attributes: Attributes(&self.attributes),
            capabilities: c.capabilities,
            collation: self.collation,
            link: &c.link,
            tls: c.tls.as_ref().and_then(|t| t.describe()),
            again,
        }
    }
}

/// The longest packet of somebody who has not logged in. Attributes have up to 64 KB.
const FIRST_LIMIT: usize = 128 << 10;

/// Greets a client and lets it log in.
pub async fn greet<H: Handler>(
    c: &mut Channel,
    config: &Config,
    id: u32,
    salt: &mut Salt,
    handler: &mut H,
) -> Result<(), Error> {
    let limit = std::mem::replace(&mut c.limit, FIRST_LIMIT);
    c.capabilities = cap::PROTOCOL_41; // until the client tells otherwise, for errors
    let mut offer = config.capabilities & !(1 << 29); // the one that nobody knows
    if config.tls.is_none() {
        offer &= !cap::SSL;
    }
    // MariaDB tells more, where MySQL has zeros.
    let is_mariadb = offer & cap::LONG_PASSWORD == 0;
    let extended = if is_mariadb { config.extended } else { 0 };
    let status = handler.status();
    c.put(|out| {
        let [low1, low2, high1, high2] = offer.to_le_bytes();
        out.push(10); // the version of the protocol
        out.extend_from_slice(config.version.as_bytes());
        out.push(0);
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&salt[..8]);
        out.extend_from_slice(&[0, low1, low2, config.collation]);
        out.extend_from_slice(&status.to_le_bytes());
        out.extend_from_slice(&[high1, high2, 21]);
        out.extend_from_slice(&[0; 6]);
        out.extend_from_slice(&extended.to_le_bytes());
        out.extend_from_slice(&salt[8..]);
        out.push(0);
        out.extend_from_slice(config.plugin.name().as_bytes());
        out.push(0);
    });
    let (place, capabilities) = loop {
        let place = c.read().await?;
        let mut r = Reader(c.input.slice(place.clone()));
        let asked = r.u32().ok_or_else(SqlError::handshake)?;
        if asked & cap::PROTOCOL_41 == 0 || asked & cap::SECURE_CONNECTION == 0 {
            c.capabilities = 0;
            return Err(SqlError::old_client().into());
        }
        // 32 bytes with the flag for it ask for TLS. Whatever has come after them was not
        // encrypted, or else is the beginning of the encryption.
        if place.len() == 32 && asked & cap::SSL != 0 && c.tls.is_none() {
            let Some(tls) = &config.tls else {
                return Err(SqlError::handshake().into());
            };
            let mut tls = Box::new(Tls::new(tls)?);
            tls.input = std::mem::take(&mut c.input);
            c.tls = Some(tls);
            while !c.decrypt()? {
                c.flush().await?;
                c.fill().await?;
            }
            continue;
        }
        break (place, asked & offer);
    };
    let mut rest = Reader(c.input.slice(place));
    let fixed: [u8; 32] = rest.array().ok_or_else(SqlError::handshake)?;
    let [.., e1, e2, e3, e4] = fixed;
    if capabilities & cap::LONG_PASSWORD == 0 {
        c.extended = u32::from_le_bytes([e1, e2, e3, e4]) & extended;
    }
    let mut request = Request::read(&mut rest, capabilities).ok_or_else(SqlError::handshake)?;
    request.collation = fixed[8].into();
    let zstd_level = rest.u8();
    c.capabilities = capabilities;
    c.limit = FIRST_LIMIT;
    let proof = authenticate(c, config, salt, &request, false, handler).await?;
    c.limit = limit;
    c.input.forget();
    c.tls.iter_mut().for_each(|t| t.input.forget());
    let status = handler.status();
    put_ok(c, status, &proof);
    c.flush().await?;
    c.seq = 0;
    // zlib has precedence, as in MySQL.
    let method = if c.has(cap::COMPRESS) {
        Some(Method::Zlib)
    } else if c.has(cap::ZSTD_COMPRESSION) {
        let level = zstd_level.map_or(3, i32::from).clamp(1, 22);
        Some(Method::Zstd { level })
    } else {
        None
    };
    if let Some(method) = method {
        let mut compression = Box::new(Compression::new(method));
        compression.input = std::mem::take(&mut c.input);
        c.compression = Some(compression);
    }
    Ok(())
}

pub fn put_ok(c: &mut Channel, status: u16, info: &str) {
    c.put(|out| {
        out.extend_from_slice(&[0, 0, 0]);
        out.extend_from_slice(&status.to_le_bytes());
        out.extend_from_slice(&[0, 0]);
        if !info.is_empty() {
            put_bytes(out, info.as_bytes());
        }
    });
}

/// Parts of the exchange of `caching_sha2_password`.
const MORE: u8 = 1;
const ASK_FOR_KEY: [u8; 1] = [2];
const FAST_DONE: u8 = 3;
const SEND_PASSWORD: u8 = 4;

/// Lets a client prove who it is, and signs it in. Returns what the OK says.
pub async fn authenticate<H: Handler>(
    c: &mut Channel,
    config: &Config,
    salt: &mut Salt,
    request: &Request,
    again: bool,
    handler: &mut H,
) -> Result<String, Error> {
    let account = handler.account(&request.login(c, again)).await?;
    let mut answer = request.answer.clone();
    // Clients do not agree on which salt counts after an earlier change, so that they get a new
    // one each time they change the user.
    let differs = request.plugin != account.plugin.name().as_bytes();
    if differs || again && c.has(cap::PLUGIN_AUTH) {
        if !c.has(cap::PLUGIN_AUTH) {
            return Err(SqlError::old_client().into());
        }
        *salt = auth::salt();
        c.put(|out| {
            out.push(0xfe);
            out.extend_from_slice(account.plugin.name().as_bytes());
            out.push(0);
            out.extend_from_slice(&*salt);
            out.push(0);
        });
        answer = receive(c).await?;
    }
    let using = !matches!(answer[..], [] | [0]);
    let (mut digest, mut proof) = (None, String::new());
    let valid = match account.plugin {
        _ if !using => account.stored.is_empty(),
        Plugin::Native => {
            let valid = [&account.stored, &account.older]
                .into_iter()
                .find(|stored| auth::answers_native(stored, salt, &answer));
            // Clients of MariaDB check the certificate with this.
            if let (Some(stored), Some(tls), 0) =
                (valid, &config.tls, config.capabilities & cap::LONG_PASSWORD)
            {
                proof = auth::vouch(stored, salt, &tls.fingerprint).unwrap_or_default();
            }
            valid.is_some()
        }
        Plugin::CachingSha2 => match &account.digest {
            Some(known) if auth::answers_digest(known, salt, &answer) => {
                c.put(|out| out.extend_from_slice(&[MORE, FAST_DONE]));
                true
            }
            _ => {
                let password = ask(c, &config.key, salt).await?;
                match password {
                    Some(password) => {
                        let valid = check(password, &account).await?;
                        digest = valid.1;
                        valid.0
                    }
                    None => false,
                }
            }
        },
    };
    let login = request.login(c, again);
    if !valid || !account.exists {
        return Err(handler.denied(&login, using).into());
    }
    handler.sign_in(&login, digest).await?;
    Ok(proof)
}

/// Waits for an answer.
async fn receive(c: &mut Channel) -> Result<Zeroizing<Vec<u8>>, Error> {
    let place = c.read().await?;
    Ok(Zeroizing::new(c.input.slice(place).to_vec()))
}

/// Gets the password itself, encrypted if others could listen. None if it cannot be decrypted.
async fn ask(
    c: &mut Channel,
    key: &LoginKey,
    salt: &Salt,
) -> Result<Option<Zeroizing<Vec<u8>>>, Error> {
    c.put(|out| out.extend_from_slice(&[MORE, SEND_PASSWORD]));
    let mut password = receive(c).await?;
    let asks = password[..] == ASK_FOR_KEY;
    // Over a socket most clients send the password as it is, but some encrypt it.
    if c.tls.is_none() && (asks || !c.link.is_private()) {
        if asks {
            c.put(|out| {
                out.push(MORE);
                out.extend_from_slice(key.public.as_bytes());
            });
            password = receive(c).await?;
        }
        match key.open(&password, salt) {
            Some(p) => password = p,
            None => return Ok(None),
        }
    }
    if password.last() == Some(&0) {
        password.pop();
    }
    Ok(Some(password))
}

/// Takes as long to check as the hash of a real password, which nobody knows.
static DECOY: LazyLock<Vec<u8>> =
    LazyLock::new(|| auth::hash_password(Plugin::CachingSha2, &auth::salt()).unwrap_or_default());

/// Checks a password against the slow hashes, apart from the threads that serve connections.
/// Returns what makes the next login fast.
async fn check(
    password: Zeroizing<Vec<u8>>,
    account: &Account,
) -> Result<(bool, Option<Digest>), Error> {
    let (stored, older) = (account.stored.clone(), account.older.clone());
    let work = tokio::task::spawn_blocking(move || {
        if stored.is_empty() {
            auth::matches_password(Plugin::CachingSha2, &DECOY, &password);
            return (false, None);
        }
        if auth::matches_password(Plugin::CachingSha2, &stored, &password) {
            return (true, Some(auth::digest_of(&password)));
        }
        let old =
            !older.is_empty() && auth::matches_password(Plugin::CachingSha2, &older, &password);
        (old, None)
    });
    work.await.map_err(|e| io::Error::other(e).into())
}
