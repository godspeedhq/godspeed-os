// SPDX-License-Identifier: MIT OR Apache-2.0
//! RSA signature verification, with public keys only: PKCS#1 v1.5 (RFC 8017 8.2.2), which certificate
//! authorities sign certificates with, and PSS (RFC 8017 8.1.2), which TLS 1.3 requires of an RSA server's
//! CertificateVerify (RFC 8446 4.2.3).
//!
//! # Bounded
//!
//! A key is 2048 to 4096 bits ([`MIN_BITS`], [`MAX_BITS`]), held in a fixed 4096-bit integer on the stack
//! (`crypto-bigint`'s `U4096`): no heap, and no buffer that grows with the key. The floor is the one webpki's
//! own RSA verifiers keep (`RSA_PKCS1_2048_8192_SHA256` and its siblings, in its `ring_algs.rs`). Their
//! ceiling is 8192; this one is 4096, so the integer stays fixed and small, and a key of 4097 to 8192 bits
//! that they would take is refused here (recorded, CLAUDE.md 26.7). Both refusals reach the caller as a bad
//! signature, because webpki reports every refusal from a verifier that way.
//!
//! # Not secret
//!
//! Verifying uses only public values, so nothing here needs to run in constant time.
//!
//! # PSS as TLS uses it
//!
//! MGF1 with the message's own hash, and a salt as long as that hash: the only parameters TLS 1.3 allows
//! (RFC 8446 4.2.3) and the only ones webpki names for a certificate (`rsa_pss_*` in `rustls-pki-types`).

use crypto_bigint::modular::runtime_mod::{DynResidue, DynResidueParams};
use crypto_bigint::{Encoding, U4096, U64};

/// The smallest key accepted, in bits.
pub const MIN_BITS: usize = 2048;
/// The largest key accepted, in bits.
pub const MAX_BITS: usize = 4096;
const MAX_BYTES: usize = MAX_BITS / 8;

/// The hash a signature was made over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hash {
    Sha256,
    Sha384,
    Sha512,
}

impl Hash {
    fn len(self) -> usize {
        match self {
            Hash::Sha256 => 32,
            Hash::Sha384 => 48,
            Hash::Sha512 => 64,
        }
    }

    /// The hash of `parts` laid end to end, in `out[..self.len()]`.
    fn digest(self, parts: &[&[u8]], out: &mut [u8; 64]) -> usize {
        fn run<D: sha2::Digest>(parts: &[&[u8]], out: &mut [u8]) {
            let mut d = D::new();
            for p in parts {
                d.update(p);
            }
            out.copy_from_slice(&d.finalize());
        }
        let n = self.len();
        match self {
            Hash::Sha256 => run::<sha2::Sha256>(parts, &mut out[..n]),
            Hash::Sha384 => run::<sha2::Sha384>(parts, &mut out[..n]),
            Hash::Sha512 => run::<sha2::Sha512>(parts, &mut out[..n]),
        }
        n
    }

    /// The DER DigestInfo that comes before the hash in a PKCS#1 v1.5 signature (RFC 8017 9.2, note 1).
    fn digest_info(self) -> &'static [u8] {
        match self {
            Hash::Sha256 => &[0x30, 0x31, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01, 0x05, 0x00, 0x04, 0x20],
            Hash::Sha384 => &[0x30, 0x41, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x02, 0x05, 0x00, 0x04, 0x30],
            Hash::Sha512 => &[0x30, 0x51, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x03, 0x05, 0x00, 0x04, 0x40],
        }
    }
}

/// Why a signature was not accepted. Only tests look inside; the verifier reports every one as a bad signature.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// The key is not a DER RSAPublicKey, or its exponent is even, below 3 or above 2^33.
    BadKey,
    /// The key is shorter than [`MIN_BITS`] or longer than [`MAX_BITS`].
    KeySize,
    /// The signature is not as long as the key, or not smaller than its modulus.
    BadLength,
    /// The signature does not verify.
    Mismatch,
}

/// An RSA public key: the modulus, its length, and the public exponent.
pub struct PublicKey {
    n: U4096,
    bytes: usize,
    bits: usize,
    e: u64,
}

impl PublicKey {
    /// A key from the DER `RSAPublicKey ::= SEQUENCE { modulus INTEGER, publicExponent INTEGER }` that a
    /// certificate's subjectPublicKey holds (RFC 8017 A.1.1).
    pub fn from_der(der: &[u8]) -> Result<PublicKey, Refused> {
        let (seq, rest) = tlv(der, 0x30).ok_or(Refused::BadKey)?;
        if !rest.is_empty() {
            return Err(Refused::BadKey);
        }
        let (n, seq) = tlv(seq, 0x02).ok_or(Refused::BadKey)?;
        let (e, seq) = tlv(seq, 0x02).ok_or(Refused::BadKey)?;
        if !seq.is_empty() {
            return Err(Refused::BadKey);
        }
        let n = positive(n).ok_or(Refused::BadKey)?;
        let e = positive(e).ok_or(Refused::BadKey)?;
        let bits = n.len() * 8 - n[0].leading_zeros() as usize;
        if !(MIN_BITS..=MAX_BITS).contains(&bits) {
            return Err(Refused::KeySize);
        }
        // Odd, at least 3, and below 2^33: the ceiling is ring's (`PublicExponent::MAX` in ring 0.17), which
        // bounds the work an exponent can ask for.
        if e.len() > 5 {
            return Err(Refused::BadKey);
        }
        let e = e.iter().fold(0u64, |a, &b| (a << 8) | b as u64);
        if e < 3 || e >= 1 << 33 || e & 1 == 0 || n[n.len() - 1] & 1 == 0 {
            return Err(Refused::BadKey);
        }
        let mut wide = [0u8; MAX_BYTES];
        wide[MAX_BYTES - n.len()..].copy_from_slice(n);
        Ok(PublicKey { n: U4096::from_be_bytes(wide), bytes: n.len(), bits, e })
    }

    /// The key's length in bits.
    pub fn bits(&self) -> usize {
        self.bits
    }

    /// RSAVP1 (RFC 8017 5.2.2): `signature` raised to the exponent, as many bytes as the key, in
    /// `out[..self.bytes]`.
    fn public_op(&self, signature: &[u8], out: &mut [u8; MAX_BYTES]) -> Result<(), Refused> {
        if signature.len() != self.bytes {
            return Err(Refused::BadLength);
        }
        let mut wide = [0u8; MAX_BYTES];
        wide[MAX_BYTES - self.bytes..].copy_from_slice(signature);
        let s = U4096::from_be_bytes(wide);
        if s >= self.n {
            return Err(Refused::BadLength);
        }
        // `from_der` refused an even modulus, the one thing `new` panics on.
        let params = DynResidueParams::new(&self.n);
        let e = U64::from_u64(self.e);
        let m = DynResidue::new(&s, params).pow_bounded_exp(&e, 64 - self.e.leading_zeros() as usize).retrieve();
        let m = m.to_be_bytes();
        out[..self.bytes].copy_from_slice(&m[MAX_BYTES - self.bytes..]);
        Ok(())
    }

    /// RSASSA-PKCS1-v1_5-VERIFY (RFC 8017 8.2.2): the signature opens to `00 01 FF..FF 00 DigestInfo hash`.
    pub fn verify_pkcs1(&self, hash: Hash, message: &[u8], signature: &[u8]) -> Result<(), Refused> {
        let mut em = [0u8; MAX_BYTES];
        self.public_op(signature, &mut em)?;
        let em = &em[..self.bytes];
        let mut h = [0u8; 64];
        let hl = hash.digest(&[message], &mut h);
        let info = hash.digest_info();
        let t = info.len() + hl;
        // A 2048-bit key leaves room for any of the three; the check is RFC 8017 9.2 step 3.
        if self.bytes < t + 11 {
            return Err(Refused::Mismatch);
        }
        let pad = self.bytes - 3 - t;
        let ok = em[0] == 0
            && em[1] == 1
            && em[2..2 + pad].iter().all(|&b| b == 0xff)
            && em[2 + pad] == 0
            && &em[3 + pad..3 + pad + info.len()] == info
            && em[3 + pad + info.len()..] == h[..hl];
        if ok { Ok(()) } else { Err(Refused::Mismatch) }
    }

    /// RSASSA-PSS-VERIFY (RFC 8017 8.1.2, EMSA-PSS-VERIFY 9.1.2), with MGF1 over `hash` and a salt as long as
    /// the hash.
    pub fn verify_pss(&self, hash: Hash, message: &[u8], signature: &[u8]) -> Result<(), Refused> {
        let mut full = [0u8; MAX_BYTES];
        self.public_op(signature, &mut full)?;
        // The encoded message is modBits - 1 bits long; when that is a whole number of bytes, the top byte of
        // the key-sized output must be zero and is not part of it.
        let em_bits = self.bits - 1;
        let em_len = em_bits.div_ceil(8);
        let em = &full[self.bytes - em_len..self.bytes];
        if em_len < self.bytes && full[0] != 0 {
            return Err(Refused::Mismatch);
        }
        let h_len = hash.len();
        let s_len = h_len;
        if em_len < h_len + s_len + 2 || em[em_len - 1] != 0xbc {
            return Err(Refused::Mismatch);
        }
        let db_len = em_len - h_len - 1;
        let (masked, h) = (&em[..db_len], &em[db_len..db_len + h_len]);
        let top = 8 * em_len - em_bits;
        let top_mask = 0xffu8 >> top;
        if masked[0] & !top_mask != 0 {
            return Err(Refused::Mismatch);
        }
        let mut db = [0u8; MAX_BYTES];
        let db = &mut db[..db_len];
        db.copy_from_slice(masked);
        mgf1_xor(hash, h, db);
        db[0] &= top_mask;
        let zeros = db_len - s_len - 1;
        if db[..zeros].iter().any(|&b| b != 0) || db[zeros] != 1 {
            return Err(Refused::Mismatch);
        }
        let salt = &db[zeros + 1..];
        let mut m_hash = [0u8; 64];
        hash.digest(&[message], &mut m_hash);
        let mut expect = [0u8; 64];
        hash.digest(&[&[0u8; 8], &m_hash[..h_len], salt], &mut expect);
        if expect[..h_len] == *h { Ok(()) } else { Err(Refused::Mismatch) }
    }
}

/// `out` XOR MGF1(`seed`) (RFC 8017 B.2.1): the hash of the seed and a 32-bit counter, block after block.
fn mgf1_xor(hash: Hash, seed: &[u8], out: &mut [u8]) {
    let mut block = [0u8; 64];
    for (counter, chunk) in out.chunks_mut(hash.len()).enumerate() {
        let n = hash.digest(&[seed, &(counter as u32).to_be_bytes()], &mut block);
        for (o, m) in chunk.iter_mut().zip(&block[..n]) {
            *o ^= m;
        }
    }
}

/// One DER element with tag `tag` at the start of `der`: its contents, and what follows it. Definite lengths
/// only, in the shortest form, as DER requires.
fn tlv(der: &[u8], tag: u8) -> Option<(&[u8], &[u8])> {
    let (&t, rest) = der.split_first()?;
    if t != tag {
        return None;
    }
    let (&first, rest) = rest.split_first()?;
    let (len, rest) = match first {
        0..=0x7f => (first as usize, rest),
        0x81 => {
            let (&l, rest) = rest.split_first()?;
            if l < 0x80 {
                return None;
            }
            (l as usize, rest)
        }
        0x82 => {
            if rest.len() < 2 || rest[0] == 0 {
                return None;
            }
            ((rest[0] as usize) << 8 | rest[1] as usize, &rest[2..])
        }
        _ => return None,
    };
    if rest.len() < len {
        return None;
    }
    Some(rest.split_at(len))
}

/// A DER INTEGER's contents as an unsigned number with no leading zero byte: refused if negative, zero, or not
/// in the shortest form.
fn positive(int: &[u8]) -> Option<&[u8]> {
    match int {
        [] => None,
        [b, ..] if b & 0x80 != 0 => None,
        [0] => None,
        [0, b, ..] if b & 0x80 == 0 => None,
        [0, rest @ ..] => Some(rest),
        _ => Some(int),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::certs as c;

    fn key() -> PublicKey {
        PublicKey::from_der(&c::RSA_LEAF_PUBLIC_KEY).unwrap_or_else(|e| panic!("{e:?}"))
    }

    #[test]
    fn openssl_signatures_verify_and_nothing_else_does() {
        let k = key();
        assert_eq!(k.bits(), 2048);
        let m = &c::RSA_MESSAGE[..];
        assert_eq!(k.verify_pss(Hash::Sha256, m, &c::RSA_PSS_SHA256_SIG), Ok(()));
        assert_eq!(k.verify_pss(Hash::Sha384, m, &c::RSA_PSS_SHA384_SIG), Ok(()));
        assert_eq!(k.verify_pss(Hash::Sha512, m, &c::RSA_PSS_SHA512_SIG), Ok(()));
        assert_eq!(k.verify_pkcs1(Hash::Sha256, m, &c::RSA_PKCS1_SHA256_SIG), Ok(()));
        // The wrong hash, the wrong padding, the wrong message.
        assert_eq!(k.verify_pss(Hash::Sha384, m, &c::RSA_PSS_SHA256_SIG), Err(Refused::Mismatch));
        assert_eq!(k.verify_pkcs1(Hash::Sha384, m, &c::RSA_PKCS1_SHA256_SIG), Err(Refused::Mismatch));
        assert_eq!(k.verify_pss(Hash::Sha256, m, &c::RSA_PKCS1_SHA256_SIG), Err(Refused::Mismatch));
        assert_eq!(k.verify_pkcs1(Hash::Sha256, m, &c::RSA_PSS_SHA256_SIG), Err(Refused::Mismatch));
        assert_eq!(k.verify_pss(Hash::Sha256, &m[1..], &c::RSA_PSS_SHA256_SIG), Err(Refused::Mismatch));
        assert_eq!(k.verify_pkcs1(Hash::Sha256, &m[1..], &c::RSA_PKCS1_SHA256_SIG), Err(Refused::Mismatch));
    }

    /// One bit changed anywhere in a signature, and it is refused: by its length check where the change makes
    /// it no smaller than the modulus, by its padding everywhere else.
    #[test]
    fn every_bit_of_a_signature_matters() {
        let k = key();
        for (i, bit) in (0..256).flat_map(|i| [(i, 0x01u8), (i, 0x80)]) {
            let mut pss = c::RSA_PSS_SHA256_SIG;
            pss[i] ^= bit;
            assert!(k.verify_pss(Hash::Sha256, &c::RSA_MESSAGE, &pss).is_err(), "pss byte {i}");
            let mut pkcs1 = c::RSA_PKCS1_SHA256_SIG;
            pkcs1[i] ^= bit;
            assert!(k.verify_pkcs1(Hash::Sha256, &c::RSA_MESSAGE, &pkcs1).is_err(), "pkcs1 byte {i}");
        }
    }

    #[test]
    fn a_signature_must_be_as_long_as_the_key_and_below_its_modulus() {
        let k = key();
        assert_eq!(k.verify_pss(Hash::Sha256, &c::RSA_MESSAGE, &c::RSA_PSS_SHA256_SIG[1..]), Err(Refused::BadLength));
        assert_eq!(k.verify_pss(Hash::Sha256, &c::RSA_MESSAGE, &[0xff; 256]), Err(Refused::BadLength));
        assert_eq!(k.verify_pss(Hash::Sha256, &c::RSA_MESSAGE, &[]), Err(Refused::BadLength));
    }

    #[test]
    fn a_key_outside_2048_to_4096_bits_is_refused() {
        assert_eq!(PublicKey::from_der(&c::RSA_1024_PUBLIC_KEY).err(), Some(Refused::KeySize));
        // The same key with its exponent made even, and with a byte left over after it.
        let mut even = c::RSA_LEAF_PUBLIC_KEY;
        let last = even.len() - 1;
        even[last] &= 0xfe;
        assert_eq!(PublicKey::from_der(&even).err(), Some(Refused::BadKey));
        let mut longer = [0u8; 271];
        longer[..270].copy_from_slice(&c::RSA_LEAF_PUBLIC_KEY);
        assert_eq!(PublicKey::from_der(&longer).err(), Some(Refused::BadKey));
        assert_eq!(PublicKey::from_der(b"not a key").err(), Some(Refused::BadKey));
    }

    #[test]
    fn der_integers_are_read_strictly() {
        assert_eq!(positive(&[0x01, 0x00]), Some(&[0x01, 0x00][..]));
        assert_eq!(positive(&[0x00, 0x80]), Some(&[0x80][..]));
        assert_eq!(positive(&[0x80]), None, "negative");
        assert_eq!(positive(&[0x00, 0x01]), None, "a leading zero DER would not write");
        assert_eq!(positive(&[0x00]), None, "zero");
        assert_eq!(tlv(&[0x02, 0x81, 0x05, 1, 2, 3, 4, 5], 0x02), None, "a long form for a short length");
        assert_eq!(tlv(&[0x02, 0x02, 1, 2, 9], 0x02), Some((&[1u8, 2][..], &[9u8][..])));
    }
}
