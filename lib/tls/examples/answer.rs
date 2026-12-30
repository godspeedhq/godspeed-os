// SPDX-License-Identifier: MIT OR Apache-2.0
//! `cargo run --example answer <port> <bytes> [address]`: the server half on this computer, for other people's
//! clients, and for `osdev test serve`. It prints the code first, for the address it is reached at (127.0.0.1 if left out), then a line for each connection.
use godspeed_tls::{client::Event, identity::Identity, server::{client_record_len, Server, FLIGHT_MAX}};
use std::io::{Read, Write};
use std::hash::{BuildHasher, Hasher};

fn random() -> [u8; 32] {
    let mut r = [0; 32];
    for c in r.chunks_mut(8) { c.copy_from_slice(&std::collections::hash_map::RandomState::new().build_hasher().finish().to_le_bytes()); }
    r
}

fn talk(id: &Identity, s: &mut std::net::TcpStream, body: &[u8]) -> Result<(), String> {
    let mut hs = [0u8; 8192];
    let mut tls = Server::new(id, random(), random(), &mut hs);
    let (mut rec, mut out) = (vec![0u8; 17000], vec![0u8; 17000]);
    assert!(out.len() >= FLIGHT_MAX);
    loop {
        s.read_exact(&mut rec[..5]).map_err(|e| e.to_string())?;
        let n = client_record_len(&rec).map_err(|e| format!("{e:?}"))?;
        s.read_exact(&mut rec[5..n]).map_err(|e| e.to_string())?;
        match tls.read_record(&mut rec[..n], &mut out) {
            Err(e) => { let n = tls.failure_alert(&mut out).unwrap_or(0); let _ = s.write_all(&out[..n]); return Err(format!("{e:?}")); }
            Ok((event, n)) => {
                s.write_all(&out[..n]).map_err(|e| e.to_string())?;
                if let Event::Data(_) = event { break; }
            }
        }
    }
    let head = format!("HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n", body.len());
    let max = tls.max_plaintext();
    for piece in std::iter::once(head.as_bytes()).chain(body.chunks(max)) {
        let n = tls.seal(piece, &mut out).map_err(|e| format!("{e:?}"))?;
        s.write_all(&out[..n]).map_err(|e| e.to_string())?;
    }
    let n = tls.close(&mut out).map_err(|e| format!("{e:?}"))?;
    s.write_all(&out[..n]).map_err(|e| e.to_string())
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let body: Vec<u8> = (0..a[2].parse::<usize>().unwrap()).map(|k| (k * 31 + k / 997) as u8).collect();
    let ip: std::net::Ipv4Addr = a.get(3).map_or("127.0.0.1", |s| s.as_str()).parse().unwrap();
    let id = Identity::new(&random(), random()[..16].try_into().unwrap(), ip.octets()).unwrap();
    println!("{}", String::from_utf8_lossy(&id.code()));
    std::fs::write("answer.der", id.certificate()).unwrap();
    std::fs::write("answer.body", &body).unwrap();
    let l = std::net::TcpListener::bind(("127.0.0.1", a[1].parse().unwrap())).unwrap();
    for s in l.incoming() { let mut s = s.unwrap(); println!("{:?}", talk(&id, &mut s, &body)); }
}
