// SPDX-License-Identifier: MIT OR Apache-2.0
//! The server, driven by this crate's own client and by every way a client can get it wrong. Other people's clients are
//! driven by `examples/answer.rs`.

use crate::client::{Client, Event, Hello, ServerVerifier};
use crate::identity::{code_matches, is_code, CodeVerifier, Identity};
use crate::server::{client_record_len, Server, FLIGHT_MAX};
use crate::verify::WebPkiVerifier;
use crate::{CertProblem, TlsError};

const IP: [u8; 4] = [192, 0, 2, 10];

fn identity(n: u8) -> Identity { Identity::new(&[n; 32], &[n; 16], IP).unwrap() }

/// Both ends as far as they get: what the client made of it, and the server.
fn meet(id: &Identity, verifier: impl ServerVerifier, spoil: Option<usize>)
    -> (Result<Event, TlsError>, Result<Event, TlsError>) {
    let mut buf = [0u8; 4096];
    let mut server = Server::new(id, [7; 32], [8; 32], &mut buf);
    let mut cbuf = [0u8; 4096];
    let mut to_server = [0u8; 4096];
    let mut to_client = [0u8; FLIGHT_MAX];
    let hello = Hello { server_name: None, x25519_private: [9; 32], random: [10; 32], session_id: [11; 32] };
    let (mut client, n) = Client::start(hello, verifier, &mut cbuf, &mut to_server).unwrap();
    assert_eq!(client_record_len(&to_server), Ok(n));
    let (event, n) = server.read_record(&mut to_server[..n], &mut to_client).unwrap();
    assert_eq!(event, Event::Continue);
    if let Some(at) = spoil { assert!(at < n); to_client[at] ^= 1; }
    let (mut at, mut last, mut answer) = (0, Ok(Event::Continue), 0);
    while at < n {
        let len = crate::record_len(&to_client[at..]).unwrap();
        match client.read_record(&mut to_client[at..at + len], &mut to_server) {
            Ok((e, m)) => { last = Ok(e); answer = m; }
            Err(e) => { last = Err(e); break; }
        }
        at += len;
    }
    let mut got = Err(TlsError::NotConnected);
    let mut at = 0;
    while at < answer {
        let len = client_record_len(&to_server[at..]).unwrap();
        got = server.read_record(&mut to_server[at..at + len], &mut to_client).map(|(e, _)| e);
        at += len;
    }
    if last == Ok(Event::Connected) && got == Ok(Event::Connected) {
        let n = server.seal(b"a file", &mut to_client).unwrap();
        let (e, _) = client.read_record(&mut to_client[..n], &mut to_server).unwrap();
        let Event::Data(r) = e else { panic!("{e:?}") };
        assert_eq!(&to_client[r], b"a file");
        let n = client.seal(b"GET /", &mut to_server).unwrap();
        assert!(matches!(server.read_record(&mut to_server[..n], &mut to_client), Ok((Event::Data(_), 0))));
        // New keys, both ways, asked for twice.
        for _ in 0..2 {
            let n = client.ask_new_keys(&mut to_server);
            let (e, n) = server.read_record(&mut to_server[..n], &mut to_client).unwrap();
            assert!(e == Event::Continue && n > 0);
            assert_eq!(client.read_record(&mut to_client[..n], &mut to_server), Ok((Event::Continue, 0)));
            let n = server.seal(b"more of it", &mut to_client).unwrap();
            assert!(matches!(client.read_record(&mut to_client[..n], &mut to_server), Ok((Event::Data(_), 0))));
            let n = client.seal(b"again", &mut to_server).unwrap();
            assert!(matches!(server.read_record(&mut to_server[..n], &mut to_client), Ok((Event::Data(_), 0))));
        }
        let n = server.close(&mut to_client).unwrap();
        assert_eq!(client.read_record(&mut to_client[..n], &mut to_server), Ok((Event::Closed, 0)));
        assert_eq!(server.seal(b"more", &mut to_client), Err(TlsError::NotConnected));
    }
    (last, got)
}

const BOTH: (Result<Event, TlsError>, Result<Event, TlsError>) = (Ok(Event::Connected), Ok(Event::Connected));

#[test]
fn a_client_that_trusts_the_certificate_connects() {
    // webpki, not this crate, reads the certificate: its signature, its dates, its use and its address.
    let id = identity(3);
    assert_eq!(meet(&id, WebPkiVerifier::new(&[id.certificate()], "192.0.2.10", 1_800_000_000), None), BOTH);
    let (c, _) = meet(&id, WebPkiVerifier::new(&[id.certificate()], "192.0.2.11", 1_800_000_000), None);
    assert_eq!(c, Err(TlsError::CertificateRejected(CertProblem::NameMismatch)));
    let other = identity(4);
    let (c, _) = meet(&id, WebPkiVerifier::new(&[other.certificate()], "192.0.2.10", 1_800_000_000), None);
    assert!(matches!(c, Err(TlsError::CertificateRejected(_))), "{c:?}");
}

#[test]
fn the_code_lets_in_its_own_key_only() {
    let (id, other) = (identity(3), identity(4));
    let code = id.code();
    let typed = core::str::from_utf8(&code).unwrap();
    assert_eq!(meet(&id, CodeVerifier::new(typed, IP), None), BOTH);
    let (c, _) = meet(&id, CodeVerifier::new(typed, [192, 0, 2, 11]), None);
    assert_eq!(c, Err(TlsError::CertificateRejected(CertProblem::WrongCode)), "the same key, reached at another address");
    let (c, _) = meet(&other, CodeVerifier::new(typed, IP), None);
    assert_eq!(c, Err(TlsError::CertificateRejected(CertProblem::WrongCode)));
    for wrong in ["", &typed[..7]] {
        let (c, _) = meet(&id, CodeVerifier::new(wrong, IP), None);
        assert_eq!(c, Err(TlsError::CertificateRejected(CertProblem::WrongCode)), "{wrong:?}");
    }
}

#[test]
fn a_code_is_taken_as_a_person_types_it() {
    let code = *b"7KQ4M2XD";
    for ok in ["7KQ4-M2XD", "7kq4-m2xd", "7KQ4M2XD"] {
        assert!(code_matches(ok, &code), "{ok}");
    }
    assert!(is_code("7kq4-m2xd") && !is_code("7KQ4-M2X0") && !is_code("7KQ4-M2X") && !is_code("7KQ4-M2XDD"));
    for bad in ["7KQ4-M2X", "7KQ4-M2XDD", "7KQ4-M2XE", "", "7KQ4 M2XD"] {
        assert!(!code_matches(bad, &code), "{bad}");
    }
}

#[test]
fn one_changed_byte_of_the_answer_ends_it() {
    let id = identity(3);
    let code = id.code();
    let typed = core::str::from_utf8(&code).unwrap();
    // The server's random, its key, and the middle and the end of the sealed part.
    for at in [5 + 4 + 2, 5 + 4 + 2 + 32 + 33 + 3 + 2 + 6 + 10, 400, 600] {
        assert_ne!(meet(&id, CodeVerifier::new(typed, IP), Some(at)).0, Ok(Event::Connected), "byte {at}");
    }
}

/// A ClientHello with these extensions, as a record.
fn hello(suites: &[u8], exts: &[u8]) -> ([u8; 512], usize) {
    let mut b = [0u8; 512];
    let mut n = 9;
    let mut put = |x: &[u8]| { b[n..n + x.len()].copy_from_slice(x); n += x.len(); };
    put(&[3, 3]);
    put(&[5; 32]);
    put(&[0, 0, suites.len() as u8]);
    put(suites);
    put(&[1, 0, (exts.len() >> 8) as u8, exts.len() as u8]);
    put(exts);
    let body = n - 9;
    b[..9].copy_from_slice(&[22, 3, 1, ((body + 4) >> 8) as u8, (body + 4) as u8, 1, 0, (body >> 8) as u8, body as u8]);
    (b, n)
}

const VERSIONS: &[u8] = &[0, 43, 0, 3, 2, 3, 4];
const GROUPS: &[u8] = &[0, 10, 0, 4, 0, 2, 0, 0x1d];
const SIGNS: &[u8] = &[0, 13, 0, 4, 0, 2, 4, 3];
const NO_KEY: &[u8] = &[0, 51, 0, 2, 0, 0];

fn answer(server: &mut Server<'_>, suites: &[u8], exts: &[&[u8]]) -> Result<(Event, usize), TlsError> {
    let mut all = [0u8; 256];
    let mut n = 0;
    for e in exts {
        all[n..n + e.len()].copy_from_slice(e);
        n += e.len();
    }
    let (mut rec, len) = hello(suites, &all[..n]);
    server.read_record(&mut rec[..len], &mut [0; FLIGHT_MAX])
}

#[test]
fn what_a_client_cannot_do_is_refused_by_name() {
    let id = identity(3);
    const AES: &[u8] = &[0x13, 1];
    let cases: [(&[u8], &[&[u8]], TlsError); 7] = [
        (AES, &[], TlsError::ProtocolVersion),
        (AES, &[GROUPS, SIGNS, NO_KEY], TlsError::ProtocolVersion),
        (&[0x13, 2], &[VERSIONS, GROUPS, SIGNS, NO_KEY], TlsError::NoCommonParameters),
        (AES, &[VERSIONS, GROUPS, NO_KEY], TlsError::NoCommonParameters),
        (AES, &[VERSIONS, SIGNS, NO_KEY], TlsError::NoCommonParameters),
        (AES, &[VERSIONS, GROUPS, SIGNS, &[0, 51, 0, 5, 0, 3, 0, 0x1d, 0]], TlsError::DecodeError),
        (AES, &[VERSIONS, GROUPS, SIGNS, NO_KEY, &[0, 28, 0, 2, 0, 1]], TlsError::IllegalParameter),
    ];
    for (i, (suites, exts, why)) in cases.iter().enumerate() {
        let mut buf = [0u8; 1024];
        let mut s = Server::new(&id, [7; 32], [8; 32], &mut buf);
        assert_eq!(answer(&mut s, suites, exts), Err(*why), "case {i}");
        assert!(s.failure_alert(&mut [0; 64]).unwrap() > 0);
    }
}

#[test]
fn a_key_is_asked_for_once() {
    let id = identity(3);
    let mut buf = [0u8; 1024];
    let mut s = Server::new(&id, [7; 32], [8; 32], &mut buf);
    let ask: &[&[u8]] = &[VERSIONS, GROUPS, SIGNS, NO_KEY];
    assert!(matches!(answer(&mut s, &[0x13, 1], ask), Ok((Event::Continue, 1..))));
    assert_eq!(answer(&mut s, &[0x13, 1], ask), Err(TlsError::NoCommonParameters));
}

#[test]
fn a_hello_cut_anywhere_is_refused_or_waited_for() {
    let id = identity(3);
    let mut all = [0u8; 64];
    let mut n = 0;
    for e in [VERSIONS, GROUPS, SIGNS, NO_KEY] {
        all[n..n + e.len()].copy_from_slice(e);
        n += e.len();
    }
    let (whole, len) = hello(&[0x13, 1], &all[..n]);
    for cut in 10..len {
        // The lengths outside are made right, so what is cut is the hello itself.
        let mut rec = whole;
        let body = cut - 9;
        rec[3..5].copy_from_slice(&((body + 4) as u16).to_be_bytes());
        rec[7..9].copy_from_slice(&(body as u16).to_be_bytes());
        let mut buf = [0u8; 1024];
        let mut s = Server::new(&id, [7; 32], [8; 32], &mut buf);
        assert!(s.read_record(&mut rec[..cut], &mut [0; FLIGHT_MAX]).is_err(), "cut at {cut}");
    }
}
