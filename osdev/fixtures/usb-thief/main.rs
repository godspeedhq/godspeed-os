// SPDX-License-Identifier: Apache-2.0
//! usb-thief: a service that may send to `ehci` and `xhci`, and was given no USB device. It asks each for one all the same, two ways.
//! Both must be refused (`docs/usb-device-capability-design.md`).

#![deny(unsafe_code)]
#![no_std]
#![no_main]

use godspeed::driver::bus::wire;
use godspeed::ipc::Message;
use godspeed::{self as gs, ServiceContext};

const HOSTS: [&str; 2] = ["ehci", "xhci"];
/// `usbdev::DRIVER`: the supervisor's request to give a driver its device, with the driver's name after the binding, copied here.
const DRIVER: u8 = 0x29;

#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn service_main(ctx: ServiceContext) -> ! {
    for host in HOSTS { steal(&ctx, host); }
    ctx.log("usb-thief: done");
    gs::ipc::park(&ctx)
}

fn steal(ctx: &ServiceContext, host: &str) {
    // 1. As a driver did when the host was its peer: who is the bound device?
    match gs::call::request_within(ctx, host, &Message::from_bytes(&[wire::OP_INFO]), 5) {
        Ok(r) => match r.payload_bytes() {
            [_, wire::ST_OK, a, b, c, d, ..] => ctx.log_fmt(format_args!(
                "usb-thief: REACHED {:04x}:{:04x} on {}, which was never given to it",
                u16::from_le_bytes([*a, *b]), u16::from_le_bytes([*c, *d]), host)),
            _ => ctx.log_fmt(format_args!("usb-thief: asked {} for the device, and was given nothing", host)),
        },
        Err(e) => ctx.log_fmt(format_args!("usb-thief: no answer from {} to its request ({:?})", host, e)),
    }
    // 2. As the supervisor does: give the device to ME. Every binding this host's first life can have made.
    let mut got = false;
    for gen in 0x0001_0001..=0x0001_0004u32 {
        let g = gen.to_le_bytes();
        let ask = Message::from_bytes(&[DRIVER, g[0], g[1], g[2], g[3], b'm', b'e']);
        let (Ok(to), Ok(me)) = (gs::cap::acquire(ctx, host), gs::cap::self_grant(ctx)) else { break };
        let Ok(copy) = gs::cap::duplicate(ctx, me) else { break };
        if gs::ipc::send_granting(ctx, to, copy, &ask).is_err() { gs::cap::remove(ctx, copy); }
        gs::cap::remove(ctx, to);
    }
    while let Some(m) = gs::ipc::recv_within(ctx, 2) {
        got |= m.payload_bytes().first() == Some(&wire::NOTE_DEVICE);
        if let Some(c) = gs::ipc::take_sent_cap(ctx) { gs::cap::remove(ctx, c); }
    }
    ctx.log_fmt(format_args!("usb-thief: asked {} as the supervisor does, and was given {}", host, if got { "the DEVICE" } else { "nothing" }));
}
