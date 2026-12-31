// SPDX-License-Identifier: Apache-2.0
//! `random` - random numbers for keys, from every source this machine has (`docs/random-numbers.md`).
//!
//! Everything gathered is hashed into one 32-byte secret, and what is given out is hashed out of it, so a poor source cannot spoil a good
//! one and nothing given out says what comes next. Two sources are COUNTED: the processor's generator, where the kernel has one to ask,
//! and the timing of this program's own work, when it passes a check. What a driver offers is mixed in and counted for nothing, since
//! nothing here can tell where it came from. Until enough has been counted, every request is refused.
//!
//! Restartable like any service: a new instance gathers afresh, which takes some milliseconds, and nothing is kept.
#![deny(unsafe_code)]
#![no_std]
#![no_main]

mod health;

use gs::ipc::Message;
use gs::random::wire;
use gs::ServiceContext;
use godspeed as gs;
use health::{Health, SAMPLES};
use sha2::{Digest, Sha256};

/// Bits counted before anything is given out: as many as a key has.
const ENOUGH: u32 = 256;
/// A sample is counted for one part in this many of a bit, though what passes is worth at least a whole one by the check.
const SAMPLES_PER_BIT: u32 = 32;
/// The steps in the timed work, tried in turn: a clock that counts slowly sees no difference in the short one.
const STEPS: [usize; 3] = [64, 512, 4096];
/// How often a machine that has not enough tries again.
const AGAIN_MS: u64 = 10_000;
/// Samples mixed in with every request, uncounted.
const FRESH: usize = 128;

struct Pool {
    secret: [u8; 32],
    counted: u32,
    /// Bits counted from the processor's generator, and the timing's measure when last checked, in hundredths of a bit a sample.
    processor: u32,
    timing: u32,
    timing_good: bool,
    offers: u32,
    asked: u32,
    mem: [u8; 32 * 1024],
    at: usize,
}

impl Pool {
    fn mix(&mut self, what: &[u8]) {
        self.secret = Sha256::new().chain_update([0]).chain_update(self.secret).chain_update(what).finalize().into();
    }

    /// Fill `out`, and move the secret on so that what was given cannot be worked out from it later.
    fn give(&mut self, out: &mut [u8]) {
        for (i, c) in out.chunks_mut(32).enumerate() {
            let block = Sha256::new().chain_update([1, i as u8]).chain_update(self.secret).finalize();
            c.copy_from_slice(&block[..c.len()]);
        }
        self.secret = Sha256::new().chain_update([2]).chain_update(self.secret).finalize().into();
    }

    /// Time `n` small walks through memory and mix every time in.
    fn time(&mut self, ctx: &ServiceContext, n: usize, steps: usize, mut each: impl FnMut(u64)) {
        let mut h = Sha256::new();
        let mut last = gs::driver::wait::ticks(ctx);
        for _ in 0..n {
            for _ in 0..steps {
                let m = core::hint::black_box(&mut self.mem[self.at]);
                *m = m.wrapping_add(1);
                self.at = (self.at + 64 * 17 + 1) % self.mem.len();
            }
            let now = gs::driver::wait::ticks(ctx);
            let took = now.wrapping_sub(last);
            last = now;
            h.update(took.to_le_bytes());
            each(took);
        }
        self.mix(&h.finalize());
    }

    /// Eight words from the processor's generator, mixed in. False when there is none, or it says one thing over and over.
    fn processor(&mut self, ctx: &ServiceContext) -> bool {
        let mut words = [0u32; 8];
        for w in words.iter_mut() {
            let Some(v) = gs::task::hw_random(ctx) else { return false };
            *w = v;
        }
        for w in words { self.mix(&w.to_le_bytes()); }
        words.windows(2).all(|w| w[0] != w[1])
    }

    fn gather(&mut self, ctx: &ServiceContext) {
        self.counted = 0;
        self.processor = if self.processor(ctx) { 256 } else { 0 };
        self.counted += self.processor;
        self.timing_good = false;
        for steps in STEPS {
            let mut h = Health::new();
            self.time(ctx, SAMPLES, steps, |t| h.sample(t));
            self.timing = h.hundredths();
            if h.good() {
                self.timing_good = true;
                self.counted += SAMPLES as u32 / SAMPLES_PER_BIT;
                break;
            }
        }
    }

    fn ready(&self) -> bool { self.counted >= ENOUGH }

    fn say(&self, ctx: &ServiceContext) {
        ctx.log_fmt(format_args!("random: {} - the processor's generator: {}; timing: {}.{:02} bits a sample, {}",
            if self.ready() { "ready" } else { "NOT READY, every request is refused" },
            if self.processor > 0 { "yes" } else { "none" }, self.timing / 100, self.timing % 100,
            if self.timing_good { "good" } else { "not enough to count" }));
    }
}

#[allow(unsafe_code)] // the exported symbol (CLAUDE.md 18.2)
#[no_mangle]
pub extern "C" fn service_main(ctx: ServiceContext) -> ! {
    let mut pool = Pool {
        secret: [0; 32], counted: 0, processor: 0, timing: 0, timing_good: false, offers: 0, asked: 0, mem: [0; 32 * 1024], at: 0,
    };
    pool.gather(&ctx);
    pool.say(&ctx);
    loop {
        // Nothing to wake for once there is enough.
        let msg = if pool.ready() { Some(gs::ipc::recv(&ctx)) } else { gs::ipc::recv_within_ms(&ctx, AGAIN_MS) };
        let Some(msg) = msg else {
            pool.gather(&ctx);
            if pool.ready() { pool.say(&ctx); }
            continue;
        };
        let req = gs::ipc::Request::of(&ctx, msg);
        let p = req.msg.payload_bytes();
        let mut out = [0u8; 1 + wire::GIVE_MAX];
        let n = match *p {
            [wire::GIVE, want] if (1..=wire::GIVE_MAX).contains(&(want as usize)) => {
                if pool.ready() {
                    pool.asked = pool.asked.saturating_add(1);
                    let _ = pool.processor(&ctx);
                    pool.time(&ctx, FRESH, STEPS[0], |_| {});
                    pool.give(&mut out[1..1 + want as usize]);
                    out[0] = wire::OK;
                    1 + want as usize
                } else {
                    out[0] = wire::NOT_ENOUGH;
                    1
                }
            }
            [wire::OFFER, ref what @ ..] if !what.is_empty() => {
                pool.mix(what);
                pool.offers = pool.offers.saturating_add(1);
                out[0] = wire::OK;
                1
            }
            [wire::STATUS] => {
                out[0] = wire::OK;
                out[1] = pool.ready() as u8;
                out[2] = (pool.processor > 0) as u8;
                out[3] = pool.timing_good as u8;
                out[4..8].copy_from_slice(&pool.timing.to_le_bytes());
                out[8..12].copy_from_slice(&pool.offers.to_le_bytes());
                out[12..16].copy_from_slice(&pool.asked.to_le_bytes());
                wire::STATUS_LEN
            }
            _ => { out[0] = wire::REFUSED; 1 }
        };
        if let Some(reply) = req.reply {
            // A client that has gone is not this service's to wait for.
            let _ = gs::ipc::reply(&ctx, reply, &Message::from_bytes(&out[..n]));
        }
        out.fill(0);
    }
}
