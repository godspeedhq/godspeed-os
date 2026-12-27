// SPDX-License-Identifier: Apache-2.0
//! A bad network, for `backlog/155` (step C). TEST BUILDS ONLY (`bad-network`).
//!
//! Between this service and `nic-driver`: some frames are lost, some come twice, some in the wrong order and some
//! with one bit wrong, both ways. Everything above has to notice, since the network it runs on may do any of this.
//! Nothing is kept between frames: the choice for each one comes from the clock.

use crate::gs::{self, ServiceContext};
use crate::gs::ipc::Message;

/// The most frames of one answer this looks at. Any past it are passed on untouched.
const MOST: usize = 64;
/// The shortest thing sent that is a frame and not a question to the driver: Ethernet, IPv4 and UDP headers.
const FRAME_MIN: usize = 42;

/// A number from 0 to 999 for frame `i`, and one more to say where. Different each time it is asked.
fn roll(ctx: &ServiceContext, i: usize) -> (u32, u32) {
    let mut x = gs::driver::wait::ticks(ctx) ^ (i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    ((x % 1000) as u32, (x >> 32) as u32)
}

/// Flip one bit after the Ethernet header, where only a checksum can notice.
fn flip(frame: &mut [u8], at: u32) {
    if frame.len() > 14 {
        let i = 14 + at as usize % (frame.len() - 14);
        frame[i] ^= 1 << (at >> 29);
    }
}

/// A frame on its way out: 5 in 100 go to an address nobody has, 2 in 100 with a bit wrong. `None`: as it was.
#[inline(never)]
pub fn sent(ctx: &ServiceContext, msg: &Message) -> Option<Message> {
    let p = msg.payload_bytes();
    if p.len() < FRAME_MIN { return None; }
    let (r, at) = roll(ctx, 0);
    if r >= 70 { return None; }
    let mut out = Message::from_bytes(p);
    let f = &mut out.payload[..p.len()];
    if r < 50 { f[0] = 0x02; f[5] ^= 0xFF; } else { flip(f, at); }
    Some(out)
}

/// The driver's answer, `[count, (length, frame)...]`: of each hundred frames 5 are dropped, 2 come twice, 2 change
/// places with the one before and 2 have a bit wrong.
#[inline(never)]
pub fn heard(ctx: &ServiceContext, msg: Message) -> Message {
    let p = msg.payload_bytes();
    let count = p.first().copied().unwrap_or(0) as usize;
    if count == 0 || count > MOST { return msg; }
    // Where each frame starts and ends, in the order it will be handed on.
    let mut order = [(0usize, 0usize); MOST];
    let (mut kept, mut pos) = (0, 1);
    for i in 0..count {
        let Some(l) = p.get(pos..pos + 2) else { return msg };
        let len = u16::from_le_bytes([l[0], l[1]]) as usize;
        let end = pos + 2 + len;
        if end > p.len() { return msg; }
        match roll(ctx, i).0 {
            0..=49 => {}
            70..=89 if kept > 0 => { order[kept] = order[kept - 1]; order[kept - 1] = (pos, end); kept += 1; }
            _ => { order[kept] = (pos, end); kept += 1; }
        }
        pos = end;
    }
    let mut out = [0u8; gs::ipc::MAX_BYTES];
    let (mut n, mut at) = (0u8, 1);
    for (i, &(from, to)) in order[..kept].iter().enumerate() {
        let (r, bit) = roll(ctx, MOST + i);
        for _ in 0..if r < 20 { 2 } else { 1 } {
            let end = at + (to - from);
            if end > out.len() { break; }
            out[at..end].copy_from_slice(&p[from..to]);
            if (20..40).contains(&r) { flip(&mut out[at + 2..end], bit); }
            at = end;
            n += 1;
        }
    }
    out[0] = n;
    Message::from_bytes(&out[..at])
}
