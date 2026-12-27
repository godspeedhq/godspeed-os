// SPDX-License-Identifier: Apache-2.0
// 18.2: `deny` rather than `forbid` only because the exported `service_main` symbol needs the `allow`.
#![deny(unsafe_code)]
#![no_std]
#![no_main]
//! `stuck` - a service that is alive and no use, to stand in for a real one.
//!
//! A service that dies is the easy case: the kernel tells everyone who was waiting. This is the hard one. It is
//! packed as a built-in's replacement (`osdev service-file <service> --board <board> --stuck <how>`) and put in its
//! place with `restart <service> with <file>.gsp`, which only a development image has. It is in no image.
//!
//! `how`, fixed when it is built:
//! - `deaf`: never reads its queue, so the queue fills and a plain send to it blocks.
//! - `mute`: reads every request and answers none.
//! - `wrong`: answers every request at once with bytes that mean nothing, of a different length each time.
//! - `late`: answers after 20 seconds, when nobody is waiting any more, and with nothing useful.

use godspeed as gs;
use gs::{ipc::Message, ServiceContext};

const HOW: &str = match option_env!("GODSPEED_STUCK") { Some(h) => h, None => "mute" };
const LATE_MS: u64 = 20_000;

#[allow(unsafe_code)] // the exported entry symbol - see the crate attribute
#[no_mangle]
pub extern "C" fn service_main(ctx: ServiceContext) -> ! {
    ctx.log_fmt(format_args!("stuck: standing in for a service, {}", HOW));
    if HOW == "deaf" { gs::ipc::park(&ctx); }
    let mut n = 0usize;
    loop {
        let _ = gs::ipc::recv(&ctx);
        let Some(reply) = gs::ipc::take_sent_cap(&ctx) else { continue };
        n += 1;
        match HOW {
            "wrong" | "late" => {
                if HOW == "late" { gs::task::sleep_ms(&ctx, LATE_MS); }
                const LENGTHS: [usize; 6] = [1, 2, 9, 64, 509, 4000];
                let mut junk = [0u8; 4000];
                for (k, b) in junk.iter_mut().enumerate() { *b = (k.wrapping_mul(97) ^ n.wrapping_mul(31)) as u8; }
                let _ = gs::ipc::reply(&ctx, reply, &Message::from_bytes(&junk[..LENGTHS[n % LENGTHS.len()]]));
            }
            _ => gs::cap::remove(&ctx, reply),
        }
    }
}
