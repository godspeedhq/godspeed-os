// SPDX-License-Identifier: MIT OR Apache-2.0
//! The answering half of the TLS 1.3 handshake (RFC 8446 4), and the connection after it.
//!
//! ```text
//!   let mut server = Server::new(&identity, private, random, &mut handshake_buf);
//!   loop:
//!       read 5 bytes; client_record_len(header) says how long the record is; read the rest
//!       let (event, n) = server.read_record(&mut record, &mut out)?;                 send out[..n]
//!       event: Continue | Connected | Data(range of record) | Closed
//!   server.seal(answer, &mut out)  ->  send;     server.close(&mut out)  ->  send
//! ```
//!
//! It takes what [`crate::client`] offers and no more: TLS 1.3, TLS_AES_128_GCM_SHA256, X25519, ECDSA P-256. A client
//! that can do those but sent no X25519 key is asked for one (a HelloRetryRequest), once. It never asks a client who it is.
//! No resumption, no early data: a client that sends early data is refused by its records not opening.
//!
//! Any error ends the connection, as for the client.

use crate::client::{alert_description, ext, msg, next_secret, Event, ECDSA_SECP256R1_SHA256, HELLO_RETRY_RANDOM, TLS13,
                    TLS_AES_128_GCM_SHA256, X25519};
use crate::codec::{Reader, Writer};
use crate::ecdhe::{self, X25519_LEN};
use crate::identity::{Identity, CERTIFICATE_MAX, SIGNATURE_MAX};
use crate::record::{self, content, Protector, HEADER_LEN, LEGACY_VERSION, MAX_PLAINTEXT, TAG_LEN};
use crate::schedule::{self, Transcript, HASH_LEN};
use crate::TlsError;

/// The room `out` needs for everything [`Server::read_record`] writes.
pub const FLIGHT_MAX: usize = 1024 + CERTIFICATE_MAX;

/// [`record::record_len`] for what a client sends: its first record may say version 3.1 (RFC 8446 5.1).
pub fn client_record_len(header: &[u8]) -> Result<usize, TlsError> {
    match header {
        [content::HANDSHAKE, 3, 1, a, b, ..] => record::record_len(&[content::HANDSHAKE, 3, 3, *a, *b]),
        _ => record::record_len(header),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    AwaitClientHello,
    /// A key was asked for, and this is the ClientHello that must hold it.
    AwaitSecondHello,
    AwaitFinished,
    Connected,
    Closed,
    Failed(TlsError),
}

/// One TLS 1.3 connection, answered.
pub struct Server<'i> {
    state: State,
    identity: &'i Identity,
    /// Handshake messages not yet complete. A browser's ClientHello is some 2 KiB.
    buf: &'i mut [u8],
    held: usize,
    transcript: Transcript,
    private: [u8; X25519_LEN],
    random: [u8; 32],
    client_hs: [u8; HASH_LEN],
    client_ap: [u8; HASH_LEN],
    server_ap: [u8; HASH_LEN],
    /// The transcript up to this end's Finished, which the client's Finished is over.
    flight_hash: [u8; HASH_LEN],
    rx: Option<Protector>,
    tx: Option<Protector>,
    max_send: usize,
    write_closed: bool,
}

/// What of a ClientHello matters here.
struct Offer<'a> {
    session_id: &'a [u8],
    key: Option<[u8; X25519_LEN]>,
    x25519: bool,
    max_send: usize,
}

impl<'i> Server<'i> {
    /// Wait for a client. `private` and `random` are 32 random bytes each, new for every connection.
    pub fn new(identity: &'i Identity, private: [u8; 32], random: [u8; 32], handshake_buf: &'i mut [u8]) -> Self {
        Self {
            state: State::AwaitClientHello, identity, buf: handshake_buf, held: 0, transcript: Transcript::new(), private, random,
            client_hs: [0; HASH_LEN], client_ap: [0; HASH_LEN], server_ap: [0; HASH_LEN], flight_hash: [0; HASH_LEN], rx: None, tx: None,
            max_send: MAX_PLAINTEXT, write_closed: false,
        }
    }

    /// The most [`Server::seal`] takes at once.
    pub fn max_plaintext(&self) -> usize { self.max_send }

    /// Take one record, whole. What it calls for is written to `out` ([`FLIGHT_MAX`] bytes) and sent before the next read.
    pub fn read_record(&mut self, record: &mut [u8], out: &mut [u8]) -> Result<(Event, usize), TlsError> {
        match self.state {
            State::Failed(e) => return Err(e),
            State::Closed => return Err(TlsError::UnexpectedMessage),
            _ => {}
        }
        let r = self.read_inner(record, out);
        if let Err(e) = r { self.state = State::Failed(e); }
        r
    }

    fn read_inner(&mut self, record: &mut [u8], out: &mut [u8]) -> Result<(Event, usize), TlsError> {
        if client_record_len(record)? != record.len() { return Err(TlsError::BadRecordHeader); }
        let before_keys = matches!(self.state, State::AwaitClientHello | State::AwaitSecondHello);
        match record[0] {
            content::CHANGE_CIPHER_SPEC if self.state != State::Connected && record[HEADER_LEN..] == [1] => Ok((Event::Continue, 0)),
            // A client that will not go on may say so before it has made its keys.
            content::ALERT if self.state != State::Connected => self.alert(&record[HEADER_LEN..]),
            content::HANDSHAKE if before_keys => { self.append(&record[HEADER_LEN..])?; self.process(out) }
            content::APPLICATION_DATA => {
                let (inner, range) = self.rx.as_mut().ok_or(TlsError::UnexpectedMessage)?.open(record)?;
                match inner {
                    content::HANDSHAKE => { self.append(&record[range])?; self.process(out) }
                    content::ALERT => self.alert(&record[range]),
                    content::APPLICATION_DATA if self.state == State::Connected && self.held == 0 => Ok((Event::Data(range), 0)),
                    _ => Err(TlsError::UnexpectedMessage),
                }
            }
            _ => Err(TlsError::UnexpectedMessage),
        }
    }

    fn alert(&mut self, body: &[u8]) -> Result<(Event, usize), TlsError> {
        let &[_, what] = body else { return Err(TlsError::DecodeError) };
        if what == 0 && self.state == State::Connected {
            self.state = State::Closed;
            return Ok((Event::Closed, 0));
        }
        Err(TlsError::AlertReceived(what))
    }

    fn append(&mut self, fragment: &[u8]) -> Result<(), TlsError> {
        if fragment.is_empty() { return Err(TlsError::UnexpectedMessage); }
        let end = self.held + fragment.len();
        self.buf.get_mut(self.held..end).ok_or(TlsError::HandshakeTooLarge)?.copy_from_slice(fragment);
        self.held = end;
        Ok(())
    }

    /// Act on the message held, once it is whole. A client's messages each end a flight or change its keys, so nothing may
    /// follow one in the same record (RFC 8446 5.1).
    fn process(&mut self, out: &mut [u8]) -> Result<(Event, usize), TlsError> {
        if self.held < 4 { return Ok((Event::Continue, 0)); }
        let whole = 4 + ((self.buf[1] as usize) << 16 | (self.buf[2] as usize) << 8 | self.buf[3] as usize);
        if whole > self.buf.len() { return Err(TlsError::HandshakeTooLarge); }
        if self.held < whole { return Ok((Event::Continue, 0)); }
        if self.held > whole { return Err(TlsError::UnexpectedMessage); }
        self.held = 0;
        match (self.buf[0], self.state) {
            (msg::CLIENT_HELLO, State::AwaitClientHello | State::AwaitSecondHello) => Ok((Event::Continue, self.hello(whole, out)?)),
            (msg::FINISHED, State::AwaitFinished) => {
                let expected = schedule::finished_verify_data(&self.client_hs, &self.flight_hash);
                if !schedule::verify_data_matches(&expected, &self.buf[4..whole]) { return Err(TlsError::BadFinished); }
                self.rx = Some(Protector::new(&schedule::traffic_keys(&self.client_ap)));
                self.state = State::Connected;
                Ok((Event::Connected, 0))
            }
            // The client's sending key moves on, and this end's too when it asks for that (4.6.3).
            (msg::KEY_UPDATE, State::Connected) => {
                let &[asked @ (0 | 1)] = &self.buf[4..whole] else { return Err(TlsError::IllegalParameter) };
                self.client_ap = next_secret(&self.client_ap);
                self.rx = Some(Protector::new(&schedule::traffic_keys(&self.client_ap)));
                if asked == 0 || self.write_closed { return Ok((Event::Continue, 0)); }
                let tx = self.tx.as_mut().ok_or(TlsError::UnexpectedMessage)?;
                let n = tx.seal(content::HANDSHAKE, &[msg::KEY_UPDATE, 0, 0, 1, 0], out)?;
                self.server_ap = next_secret(&self.server_ap);
                self.tx = Some(Protector::new(&schedule::traffic_keys(&self.server_ap)));
                Ok((Event::Continue, n))
            }
            _ => Err(TlsError::UnexpectedMessage),
        }
    }

    fn hello(&mut self, whole: usize, out: &mut [u8]) -> Result<usize, TlsError> {
        let offer = read_hello(&self.buf[4..whole])?;
        self.max_send = offer.max_send;
        let mut w = Writer::new(out);
        let Some(peer) = offer.key else {
            if self.state == State::AwaitSecondHello || !offer.x25519 { return Err(TlsError::NoCommonParameters); }
            // The first hello is replaced in the transcript by its hash (4.4.1).
            self.transcript.update(&self.buf[..whole]);
            let first = self.transcript.current();
            self.transcript = Transcript::new();
            self.transcript.update(&[254, 0, 0, HASH_LEN as u8]);
            self.transcript.update(&first);
            server_hello(&mut self.transcript, offer.session_id, &HELLO_RETRY_RANDOM, None, true, &mut w)?;
            self.state = State::AwaitSecondHello;
            return Ok(w.len());
        };
        self.transcript.update(&self.buf[..whole]);
        let shared = ecdhe::shared_secret(&self.private, &peer)?;
        let ours = ecdhe::public_key(&self.private);
        server_hello(&mut self.transcript, offer.session_id, &self.random, Some(&ours), self.state == State::AwaitClientHello, &mut w)?;

        let handshake = schedule::handshake_secret(&schedule::early_secret(), &shared);
        let hash = self.transcript.current();
        self.client_hs = schedule::derive_secret(&handshake, b"c hs traffic", &hash);
        let server_hs = schedule::derive_secret(&handshake, b"s hs traffic", &hash);
        self.rx = Some(Protector::new(&schedule::traffic_keys(&self.client_hs)));
        let mut tx = Protector::new(&schedule::traffic_keys(&server_hs));

        // EncryptedExtensions (nothing to say), Certificate, CertificateVerify and Finished, in one record.
        let mut flight = [0u8; CERTIFICATE_MAX + 256];
        let mut f = Writer::new(&mut flight);
        f.put(&[msg::ENCRYPTED_EXTENSIONS, 0, 0, 2, 0, 0])?;
        f.u8(msg::CERTIFICATE)?;
        let m = f.begin(3)?;
        f.u8(0)?;
        let list = f.begin(3)?;
        let cert = f.begin(3)?;
        f.put(self.identity.certificate())?;
        f.end(cert);
        f.u16(0)?;
        f.end(list);
        f.end(m);
        self.transcript.update(f.written());
        let from = f.len();

        // 64 spaces, the context, a zero, and the transcript so far (4.4.3).
        const CONTEXT: &[u8] = b"TLS 1.3, server CertificateVerify\0";
        let mut signed = [b' '; 64 + CONTEXT.len() + HASH_LEN];
        signed[64..64 + CONTEXT.len()].copy_from_slice(CONTEXT);
        signed[64 + CONTEXT.len()..].copy_from_slice(&self.transcript.current());
        let mut sig = [0u8; SIGNATURE_MAX];
        let n = self.identity.sign(&signed, &mut sig)?;
        f.u8(msg::CERTIFICATE_VERIFY)?;
        let m = f.begin(3)?;
        f.u16(ECDSA_SECP256R1_SHA256)?;
        let s = f.begin(2)?;
        f.put(&sig[..n])?;
        f.end(s);
        f.end(m);
        self.transcript.update(&f.written()[from..]);
        let from = f.len();
        f.put(&[msg::FINISHED, 0, 0, HASH_LEN as u8])?;
        f.put(&schedule::finished_verify_data(&server_hs, &self.transcript.current()))?;
        self.transcript.update(&f.written()[from..]);
        self.flight_hash = self.transcript.current();

        let mut sealed = [0u8; CERTIFICATE_MAX + 256 + HEADER_LEN + 1 + TAG_LEN];
        let n = tx.seal(content::HANDSHAKE, f.written(), &mut sealed)?;
        w.put(&sealed[..n])?;

        let master = schedule::master_secret(&handshake);
        self.client_ap = schedule::derive_secret(&master, b"c ap traffic", &self.flight_hash);
        self.server_ap = schedule::derive_secret(&master, b"s ap traffic", &self.flight_hash);
        self.tx = Some(Protector::new(&schedule::traffic_keys(&self.server_ap)));
        self.private = [0; X25519_LEN];
        self.state = State::AwaitFinished;
        Ok(w.len())
    }

    /// Protect `data` as one record into `out`. At most [`Server::max_plaintext`] bytes.
    pub fn seal(&mut self, data: &[u8], out: &mut [u8]) -> Result<usize, TlsError> {
        if let State::Failed(e) = self.state { return Err(e); }
        // A client that has said it will send no more still reads.
        if !matches!(self.state, State::Connected | State::Closed) || self.write_closed { return Err(TlsError::NotConnected); }
        if data.len() > self.max_send { return Err(TlsError::RecordTooLarge); }
        self.tx.as_mut().ok_or(TlsError::NotConnected)?.seal(content::APPLICATION_DATA, data, out)
    }

    /// Say that nothing more is sent. Without it a client cannot tell a whole answer from one cut short.
    pub fn close(&mut self, out: &mut [u8]) -> Result<usize, TlsError> {
        if !matches!(self.state, State::Connected | State::Closed) || self.write_closed { return Err(TlsError::NotConnected); }
        let n = self.tx.as_mut().ok_or(TlsError::NotConnected)?.seal(content::ALERT, &[1, 0], out)?;
        self.write_closed = true;
        Ok(n)
    }

    /// After an error: the alert that says why, to send before closing. 0 when there is nothing to say.
    pub fn failure_alert(&mut self, out: &mut [u8]) -> Result<usize, TlsError> {
        let State::Failed(e) = self.state else { return Ok(0) };
        let Some(what) = alert_description(e) else { return Ok(0) };
        match self.tx.as_mut() {
            Some(tx) if !self.write_closed => tx.seal(content::ALERT, &[2, what], out),
            Some(_) => Ok(0),
            None => record::write_plaintext(content::ALERT, LEGACY_VERSION, &[2, what], out),
        }
    }
}

/// A ServerHello record, or with no key a HelloRetryRequest (4.1.3, 4.1.4). `first`: a change_cipher_spec follows it for a client
/// that sent a session id, which it expects once (D.4).
fn server_hello(t: &mut Transcript, session_id: &[u8], random: &[u8; 32], key: Option<&[u8; X25519_LEN]>, first: bool,
                w: &mut Writer<'_>) -> Result<(), TlsError> {
    let mut hello = [0u8; 160];
    let mut h = Writer::new(&mut hello);
    h.u8(msg::SERVER_HELLO)?;
    let m = h.begin(3)?;
    h.put(&LEGACY_VERSION)?;
    h.put(random)?;
    let id = h.begin(1)?;
    h.put(session_id)?;
    h.end(id);
    h.u16(TLS_AES_128_GCM_SHA256)?;
    h.u8(0)?;
    let all = h.begin(2)?;
    h.u16(ext::SUPPORTED_VERSIONS)?;
    h.u16(2)?;
    h.u16(TLS13)?;
    h.u16(ext::KEY_SHARE)?;
    let share = h.begin(2)?;
    h.u16(X25519)?;
    if let Some(key) = key {
        h.u16(X25519_LEN as u16)?;
        h.put(key)?;
    }
    h.end(share);
    h.end(all);
    h.end(m);
    t.update(h.written());
    let mut rec = [0u8; HEADER_LEN + 160];
    let n = record::write_plaintext(content::HANDSHAKE, LEGACY_VERSION, h.written(), &mut rec)?;
    w.put(&rec[..n])?;
    if first && !session_id.is_empty() {
        w.put(&[content::CHANGE_CIPHER_SPEC, 3, 3, 0, 1, 1])?;
    }
    Ok(())
}

/// Read a ClientHello's body (4.1.2). Extensions not known here are passed over, as 4.2 requires.
fn read_hello(body: &[u8]) -> Result<Offer<'_>, TlsError> {
    let mut r = Reader::new(body);
    r.take(2 + 32)?;
    let session_id = r.vec8()?;
    if session_id.len() > 32 { return Err(TlsError::DecodeError); }
    let suites = r.vec16()?;
    if r.vec8()? != [0] { return Err(TlsError::IllegalParameter); }
    // A hello with no extensions is an older version's.
    if r.is_empty() { return Err(TlsError::ProtocolVersion); }
    let mut e = Reader::new(r.vec16()?);
    r.finish()?;
    let has = |list: &[u8], v: u16| list.chunks_exact(2).any(|c| c == v.to_be_bytes());
    let (mut tls13, mut x25519, mut signs, mut key, mut max_send) = (false, false, false, None, MAX_PLAINTEXT);
    while !e.is_empty() {
        let (kind, data) = (e.u16()?, e.vec16()?);
        let mut d = Reader::new(data);
        match kind {
            ext::SUPPORTED_VERSIONS => { tls13 = has(d.vec8()?, TLS13); d.finish()?; }
            ext::SUPPORTED_GROUPS => { x25519 = has(d.vec16()?, X25519); d.finish()?; }
            ext::SIGNATURE_ALGORITHMS => { signs = has(d.vec16()?, ECDSA_SECP256R1_SHA256); d.finish()?; }
            ext::KEY_SHARE => {
                let mut shares = Reader::new(d.vec16()?);
                d.finish()?;
                while !shares.is_empty() {
                    let (group, share) = (shares.u16()?, shares.vec16()?);
                    if group == X25519 { key = Some(share.try_into().map_err(|_| TlsError::IllegalParameter)?); }
                }
            }
            // RFC 8449: the limit counts the content type, so one less is data.
            ext::RECORD_SIZE_LIMIT => {
                let n = d.u16()? as usize;
                d.finish()?;
                if n < 64 { return Err(TlsError::IllegalParameter); }
                max_send = (n - 1).min(MAX_PLAINTEXT);
            }
            _ => {}
        }
    }
    if !tls13 { return Err(TlsError::ProtocolVersion); }
    if !signs || !has(suites, TLS_AES_128_GCM_SHA256) { return Err(TlsError::NoCommonParameters); }
    Ok(Offer { session_id, key, x25519, max_send })
}
