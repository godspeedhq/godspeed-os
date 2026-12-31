// SPDX-License-Identifier: Apache-2.0
//! kind-keeps: counts its starts in its settings file (`gs::settings`), and says what it found and whether it could save.

#![deny(unsafe_code)]
#![no_std]
#![no_main]

use godspeed::ipc::{self, Request};
use godspeed::settings::{Given, Settings, MAX};
use godspeed::ServiceContext;

#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn service_main(ctx: ServiceContext) -> ! {
    let mut file = Settings::new(&ctx);
    if file.write("starts 9\n").is_ok() { ctx.log("kind-keeps: WROTE A FILE IT WAS NOT GIVEN"); }
    let mut start = 0u32;
    loop {
        let r = Request::of(&ctx, ipc::recv(&ctx));
        let again = match file.given(&r) {
            Given::No => continue,
            Given::First => {
                let was = file.read(&mut [0; MAX]).ok().and_then(|t| t.strip_prefix("starts ")?.parse().ok()).unwrap_or(0);
                start = was + 1;
                ""
            }
            Given::Again => "given again, ",
        };
        let mut text = *b"starts 0\n";
        text[7] += (start % 10) as u8;
        let saved = file.write(core::str::from_utf8(&text).unwrap_or("")).is_ok();
        ctx.log_fmt(format_args!("kind-keeps: {}start {}, {}", again, start, if saved { "saved" } else { "NOT SAVED" }));
    }
}
