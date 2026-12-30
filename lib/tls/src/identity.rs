// SPDX-License-Identifier: MIT OR Apache-2.0
//! A key and a certificate made in memory, for a server nobody has met before (`crate::server`).
//!
//! No authority signed the certificate, so a client that has not been told what to expect cannot know whose it is. The
//! [`Identity::code`] is that word: short enough to read out, and made slowly, so that finding another key with the
//! same one takes a guesser the same time for every try.

use p256::ecdsa::signature::{Signer, Verifier};
use p256::ecdsa::{DerSignature, SigningKey, VerifyingKey};
use sha2::{Digest, Sha256};

use crate::client::{CertificateChain, ServerVerifier, ECDSA_SECP256R1_SHA256};
use crate::codec::Writer;
use crate::{CertProblem, TlsError};

/// SubjectPublicKeyInfo for a P-256 key, up to the 64 bytes of the point (RFC 5480 2).
const SPKI_HEAD: [u8; 27] = [
    0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce,
    0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00, 0x04,
];
/// How long a P-256 SubjectPublicKeyInfo is.
pub const SPKI_LEN: usize = SPKI_HEAD.len() + 64;
/// ecdsa-with-SHA256 (RFC 5758 3.2).
const ECDSA_SHA256: [u8; 12] = [0x30, 0x0a, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02];
/// CN=GodspeedOS, as issuer and as subject.
const NAME: [u8; 23] = [
    0x30, 0x15, 0x31, 0x13, 0x30, 0x11, 0x06, 0x03, 0x55, 0x04, 0x03, 0x0c, 0x0a, b'G', b'o', b'd', b's', b'p', b'e',
    b'e', b'd', b'O', b'S',
];
/// 2020 to 2049. The key lives as long as one program, so the dates limit nothing, and a machine whose clock is not
/// set yet can make one.
const VALIDITY: &[u8] = b"\x30\x1e\x17\x0d200101000000Z\x17\x0d491231235959Z";
/// Not an authority; for TLS servers (RFC 5280 4.2.1.9, 4.2.1.12).
const FIXED_EXTENSIONS: [u8; 35] = [
    0x30, 0x0c, 0x06, 0x03, 0x55, 0x1d, 0x13, 0x01, 0x01, 0xff, 0x04, 0x02, 0x30, 0x00, 0x30, 0x13, 0x06, 0x03, 0x55,
    0x1d, 0x25, 0x04, 0x0c, 0x30, 0x0a, 0x06, 0x08, 0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 0x03, 0x01,
];

/// The largest certificate made here.
pub const CERTIFICATE_MAX: usize = 512;
/// The letters of a code: none that is read as another (no 0, O, 1 or I).
const LETTERS: &[u8; 32] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
/// The longest DER ECDSA P-256 signature.
pub(crate) const SIGNATURE_MAX: usize = 72;
/// A code: eight letters, 40 bits.
pub const CODE_LEN: usize = 8;
/// How many hashes a code takes. Changing it changes every code, so both ends must agree on it.
pub const CODE_ROUNDS: u32 = 50_000;

/// A server's key and the certificate that carries it. The key is overwritten when this is dropped.
pub struct Identity {
    key: SigningKey,
    cert: [u8; CERTIFICATE_MAX],
    cert_len: usize,
    spki: [u8; SPKI_LEN],
    ip: [u8; 4],
}

impl Identity {
    /// Make one for the machine at `ip`. `secret` is the private key and `serial` the certificate's number: both are
    /// random bytes from the caller, used here and nowhere else.
    ///
    /// [`TlsError::IllegalParameter`] when `secret` is not a P-256 key, one time in four thousand million: ask again
    /// with other bytes.
    pub fn new(secret: &[u8; 32], serial: &[u8; 16], ip: [u8; 4]) -> Result<Self, TlsError> {
        let key = SigningKey::from_bytes(secret.into()).map_err(|_| TlsError::IllegalParameter)?;
        let point = key.verifying_key().to_encoded_point(false);
        let mut spki = [0u8; SPKI_LEN];
        spki[..SPKI_HEAD.len()].copy_from_slice(&SPKI_HEAD);
        spki[SPKI_HEAD.len()..].copy_from_slice(&point.as_bytes()[1..]);

        let mut tbs = [0u8; CERTIFICATE_MAX];
        let mut t = Writer::new(&mut tbs);
        t.put(&[0xa0, 0x03, 0x02, 0x01, 0x02])?; // version 3
        // A positive number with no leading zero byte.
        t.put(&[0x02, 16, serial[0] & 0x3f | 0x40])?;
        t.put(&serial[1..])?;
        t.put(&ECDSA_SHA256)?;
        t.put(&NAME)?;
        t.put(VALIDITY)?;
        t.put(&NAME)?;
        t.put(&spki)?;
        // subjectAltName: this one address.
        let san = [0x30, 0x0f, 0x06, 0x03, 0x55, 0x1d, 0x11, 0x04, 0x08, 0x30, 0x06, 0x87, 0x04, ip[0], ip[1], ip[2], ip[3]];
        let all = (FIXED_EXTENSIONS.len() + san.len()) as u8;
        t.put(&[0xa3, all + 2, 0x30, all])?;
        t.put(&FIXED_EXTENSIONS)?;
        t.put(&san)?;
        let n = t.len();

        // What is signed is the whole of it, its own header included.
        let mut signed = [0u8; CERTIFICATE_MAX];
        let mut b = Writer::new(&mut signed);
        sequence(&mut b, n)?;
        b.put(&tbs[..n])?;
        let signed_len = b.len();
        let mut sig = [0u8; SIGNATURE_MAX];
        let sig_len = sign(&key, &signed[..signed_len], &mut sig)?;

        let mut cert = [0u8; CERTIFICATE_MAX];
        let mut c = Writer::new(&mut cert);
        sequence(&mut c, signed_len + ECDSA_SHA256.len() + 3 + sig_len)?;
        c.put(&signed[..signed_len])?;
        c.put(&ECDSA_SHA256)?;
        c.put(&[0x03, sig_len as u8 + 1, 0])?;
        c.put(&sig[..sig_len])?;
        let cert_len = c.len();
        Ok(Self { key, cert, cert_len, spki, ip })
    }

    /// The certificate, DER.
    pub fn certificate(&self) -> &[u8] {
        &self.cert[..self.cert_len]
    }

    /// This key's code at this address, [`CODE_LEN`] letters. It takes [`CODE_ROUNDS`] hashes.
    pub fn code(&self) -> [u8; CODE_LEN] {
        code_of(&self.spki, self.ip)
    }

    /// A signature by this key over `message` (ECDSA P-256 with SHA-256, DER), into `out`: its length.
    pub(crate) fn sign(&self, message: &[u8], out: &mut [u8]) -> Result<usize, TlsError> {
        sign(&self.key, message, out)
    }
}

fn sign(key: &SigningKey, message: &[u8], out: &mut [u8]) -> Result<usize, TlsError> {
    let sig: DerSignature = key.try_sign(message).map_err(|_| TlsError::BadSignature)?;
    let sig = sig.as_bytes();
    out.get_mut(..sig.len()).ok_or(TlsError::BufferTooSmall)?.copy_from_slice(sig);
    Ok(sig.len())
}

/// A DER SEQUENCE's header, for `n` bytes of content.
fn sequence(w: &mut Writer<'_>, n: usize) -> Result<(), TlsError> {
    match n {
        0..=0x7f => w.put(&[0x30, n as u8]),
        0x80..=0xff => w.put(&[0x30, 0x81, n as u8]),
        _ => w.put(&[0x30, 0x82, (n >> 8) as u8, n as u8]),
    }
}

/// The P-256 key in a certificate, or `None` when it holds none. The first match is taken: what matters is only that the
/// key checked against the code is the key the signature is then checked with.
fn key_in(cert: &[u8]) -> Option<[u8; SPKI_LEN]> {
    let at = cert.windows(SPKI_HEAD.len()).position(|w| w == SPKI_HEAD)?;
    cert.get(at..at + SPKI_LEN)?.try_into().ok()
}

/// The address goes in with the key, so that work done beforehand to find another key with some code is of use against
/// one address, and not against every machine there is.
fn code_of(spki: &[u8; SPKI_LEN], ip: [u8; 4]) -> [u8; CODE_LEN] {
    let mut h: [u8; 32] = Sha256::new().chain_update(b"godspeed serve code 2").chain_update(ip).chain_update(spki).finalize().into();
    for _ in 1..CODE_ROUNDS {
        h = Sha256::new().chain_update(h).chain_update(spki).finalize().into();
    }
    let bits = h[..5].iter().fold(0u64, |n, &b| n << 8 | b as u64);
    core::array::from_fn(|i| LETTERS[(bits >> (35 - 5 * i) & 31) as usize])
}

/// Whether what a person typed could be a code at all.
pub fn is_code(typed: &str) -> bool {
    let letters = || typed.bytes().filter(|&c| c != b'-');
    letters().count() == CODE_LEN && letters().all(|c| LETTERS.contains(&c.to_ascii_uppercase()))
}

/// Whether what a person typed is `code`: small letters and dashes are taken.
pub fn code_matches(typed: &str, code: &[u8; CODE_LEN]) -> bool {
    let mut letters = typed.bytes().filter(|&c| c != b'-').map(|c| c.to_ascii_uppercase());
    code.iter().all(|&c| letters.next() == Some(c)) && letters.next().is_none()
}

/// A [`ServerVerifier`] for a server known by its code alone: the certificate's key must have it, at the address the
/// connection goes to, and must have signed this handshake. Nothing else in the certificate is looked at, since anybody can write one.
pub struct CodeVerifier<'c> {
    typed: &'c str,
    ip: [u8; 4],
    key: Option<VerifyingKey>,
}

impl<'c> CodeVerifier<'c> {
    /// `ip` is the address connected to, never one the server says.
    pub fn new(typed: &'c str, ip: [u8; 4]) -> Self {
        Self { typed, ip, key: None }
    }
}

impl ServerVerifier for CodeVerifier<'_> {
    fn certificate_chain(&mut self, chain: CertificateChain<'_>) -> Result<(), TlsError> {
        self.key = None;
        let refused = |why| TlsError::CertificateRejected(why);
        let spki = key_in(chain.leaf()).ok_or(refused(CertProblem::Malformed))?;
        if !code_matches(self.typed, &code_of(&spki, self.ip)) {
            return Err(refused(CertProblem::WrongCode));
        }
        let key = VerifyingKey::from_sec1_bytes(&spki[SPKI_HEAD.len() - 1..]).map_err(|_| refused(CertProblem::Malformed))?;
        self.key = Some(key);
        Ok(())
    }

    fn handshake_signature(&mut self, scheme: u16, message: &[u8], signature: &[u8]) -> Result<(), TlsError> {
        let key = self.key.as_ref().ok_or(TlsError::UnexpectedMessage)?;
        if scheme != ECDSA_SECP256R1_SHA256 {
            return Err(TlsError::BadSignature);
        }
        let signature = DerSignature::try_from(signature).map_err(|_| TlsError::BadSignature)?;
        key.verify(message, &signature).map_err(|_| TlsError::BadSignature)
    }
}
