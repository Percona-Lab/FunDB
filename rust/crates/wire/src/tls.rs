//! Encryption. rustls decrypts in our buffers, so that it keeps none of its own.

use crate::auth::fingerprint;
use crate::input::Input;
use rustls::crypto::aws_lc_rs;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::server::UnbufferedServerConnection;
use rustls::unbuffered::{ConnectionState, EncodeError, EncryptError};
use std::io;
use std::sync::Arc;

/// The certificate of a server and its key.
#[derive(Clone)]
pub struct TlsConfig {
    config: Arc<rustls::ServerConfig>,
    /// SHA-256 of the certificate.
    pub(crate) fingerprint: [u8; 32],
}

type Failure = Box<dyn std::error::Error + Send + Sync>;

impl TlsConfig {
    /// Reads a certificate, which others may follow that lead to the root, and its key.
    pub fn from_pem(certificates: &[u8], key: &[u8]) -> Result<TlsConfig, Failure> {
        let chain = CertificateDer::pem_slice_iter(certificates).collect::<Result<_, _>>()?;
        Self::new(chain, PrivateKeyDer::from_pem_slice(key)?)
    }

    /// Makes a certificate that nobody has signed, for servers that have none. It protects
    /// only from those who listen.
    pub fn self_signed() -> Result<TlsConfig, Failure> {
        let made = rcgen::generate_simple_self_signed(vec!["localhost".to_string()])?;
        let key = PrivatePkcs8KeyDer::from(made.signing_key.serialize_der());
        Self::new(vec![made.cert.der().clone()], key.into())
    }

    fn new(
        chain: Vec<CertificateDer<'static>>,
        key: PrivateKeyDer<'static>,
    ) -> Result<TlsConfig, Failure> {
        let fingerprint = chain.first().map(|c| fingerprint(c)).unwrap_or_default();
        let config =
            rustls::ServerConfig::builder_with_provider(aws_lc_rs::default_provider().into())
                .with_safe_default_protocol_versions()?
                .with_no_client_auth()
                .with_single_cert(chain, key)?;
        Ok(TlsConfig {
            config: config.into(),
            fingerprint,
        })
    }
}

/// The encryption of one connection.
pub struct Tls {
    connection: UnbufferedServerConnection,
    /// What has arrived.
    pub input: Input,
    /// What TLS itself has to say.
    pub own: Vec<u8>,
}

/// What a record adds to the plain text.
const OVERHEAD: usize = 5 + 8 + 16 + 1;
const RECORD: usize = 1 << 14;

fn broken(e: impl Into<Failure>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e)
}

impl Tls {
    pub fn new(config: &TlsConfig) -> io::Result<Tls> {
        Ok(Tls {
            connection: UnbufferedServerConnection::new(config.config.clone()).map_err(broken)?,
            input: Input::default(),
            own: vec![],
        })
    }

    /// Decrypts all complete records that have arrived. Returns whether the handshake is over.
    pub fn decrypt(&mut self, plain: &mut Input) -> io::Result<bool> {
        loop {
            let status = self.connection.process_tls_records(self.input.unread_mut());
            let mut used = status.discard;
            let mut state = match status.state {
                Ok(state) => state,
                Err(e) => {
                    self.input.consume(used);
                    self.alert();
                    return Err(broken(e));
                }
            };
            let over = match &mut state {
                ConnectionState::ReadTraffic(read) => {
                    while let Some(record) = read.next_record() {
                        let record = record.map_err(broken)?;
                        used += record.discard;
                        plain.extend(record.payload);
                    }
                    None
                }
                ConnectionState::EncodeTlsData(data) => {
                    encode(&mut self.own, |to| data.encode(to))?;
                    None
                }
                ConnectionState::TransmitTlsData(_) => None, // `own` is sent before anything else
                ConnectionState::BlockedHandshake => Some(false),
                ConnectionState::WriteTraffic(_) => Some(true),
                ConnectionState::PeerClosed | ConnectionState::Closed => {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                _ => return Err(broken("unexpected early data")),
            };
            if let ConnectionState::TransmitTlsData(sent) = state {
                sent.done();
            }
            self.input.consume(used);
            if let Some(over) = over {
                return Ok(over);
            }
        }
    }

    /// Takes what rustls wants to tell the client about an error.
    fn alert(&mut self) {
        while let Ok(ConnectionState::EncodeTlsData(mut data)) =
            self.connection.process_tls_records(&mut []).state
        {
            if encode(&mut self.own, |to| data.encode(to)).is_err() {
                return;
            }
        }
    }

    /// Appends `plain` encrypted to `out`, or the end of the connection if it is None.
    pub fn encrypt(&mut self, plain: Option<&[u8]>, out: &mut Vec<u8>) -> io::Result<()> {
        out.append(&mut self.own);
        if plain.is_some_and(<[u8]>::is_empty) {
            return Ok(());
        }
        loop {
            let status = self.connection.process_tls_records(self.input.unread_mut());
            debug_assert_eq!(status.discard, 0); // as `decrypt` has used what it could
            match status.state.map_err(broken)? {
                ConnectionState::EncodeTlsData(mut data) => encode(out, |to| data.encode(to))?,
                ConnectionState::TransmitTlsData(sent) => sent.done(),
                ConnectionState::WriteTraffic(mut write) => {
                    let at = out.len();
                    let size = plain.map_or(0, <[u8]>::len);
                    out.resize(at + size + (size / RECORD + 1) * OVERHEAD, 0);
                    let n = match plain {
                        Some(plain) => write.encrypt(plain, &mut out[at..]),
                        None => write.queue_close_notify(&mut out[at..]),
                    };
                    out.truncate(at + *n.as_ref().unwrap_or(&0));
                    return n.map(drop).map_err(|e: EncryptError| broken(e));
                }
                _ => return Err(io::ErrorKind::BrokenPipe.into()),
            }
        }
    }

    /// The version and the cipher, as the status variables of MySQL have them.
    pub fn describe(&self) -> Option<(&'static str, &'static str)> {
        use rustls::CipherSuite as C;
        let version = match self.connection.protocol_version()? {
            rustls::ProtocolVersion::TLSv1_3 => "TLSv1.3",
            _ => "TLSv1.2",
        };
        let cipher = match self.connection.negotiated_cipher_suite()?.suite() {
            C::TLS13_AES_256_GCM_SHA384 => "TLS_AES_256_GCM_SHA384",
            C::TLS13_AES_128_GCM_SHA256 => "TLS_AES_128_GCM_SHA256",
            C::TLS13_CHACHA20_POLY1305_SHA256 => "TLS_CHACHA20_POLY1305_SHA256",
            C::TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384 => "ECDHE-ECDSA-AES256-GCM-SHA384",
            C::TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256 => "ECDHE-ECDSA-AES128-GCM-SHA256",
            C::TLS_ECDHE_ECDSA_WITH_CHACHA20_POLY1305_SHA256 => "ECDHE-ECDSA-CHACHA20-POLY1305",
            C::TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384 => "ECDHE-RSA-AES256-GCM-SHA384",
            C::TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256 => "ECDHE-RSA-AES128-GCM-SHA256",
            C::TLS_ECDHE_RSA_WITH_CHACHA20_POLY1305_SHA256 => "ECDHE-RSA-CHACHA20-POLY1305",
            other => other.as_str()?,
        };
        Some((version, cipher))
    }
}

/// Appends what `write` writes, which tells how much room it needs.
fn encode(
    out: &mut Vec<u8>,
    mut write: impl FnMut(&mut [u8]) -> Result<usize, EncodeError>,
) -> io::Result<()> {
    let at = out.len();
    loop {
        match write(&mut out[at..]) {
            Ok(n) => {
                out.truncate(at + n);
                return Ok(());
            }
            Err(EncodeError::InsufficientSize(e)) => out.resize(at + e.required_size, 0),
            Err(e) => return Err(broken(e)),
        }
    }
}
