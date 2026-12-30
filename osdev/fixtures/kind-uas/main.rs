// SPDX-License-Identifier: Apache-2.0
//! kind-uas: a second device on the same USB host as `kind-stick`'s, QEMU's USB attached SCSI device (46f4:0003). It reads the
//! device's product name once, asks for an interrupt endpoint the device does not have, and then asks who the device is every
//! second, so that what happens to the stick beside it would show here. It also tries to move its device to the stick's address,
//! where it would be sent the stick's traffic, and is refused.

#![deny(unsafe_code)]
#![no_std]
#![no_main]

use godspeed::driver::bus::{UsbDevice, UsbError};
use godspeed::{self as gs, ServiceContext};

#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn service_main(ctx: ServiceContext) -> ! {
    let Some(dev) = UsbDevice::granted(&ctx) else {
        ctx.log("kind-uas: no USB device was granted - nothing to drive");
        gs::ipc::park(&ctx)
    };
    if let Err(e) = drive(&ctx, &dev) {
        ctx.log_fmt(format_args!("kind-uas: the device was not driven - {}", e.as_str()));
        gs::ipc::park(&ctx)
    }
    loop {
        match dev.info() {
            Ok(w) if (w.vid, w.pid) == (0x46f4, 0x0003) => {}
            Ok(w) => ctx.log_fmt(format_args!("kind-uas: REACHED {:04x}:{:04x}, which is not its device", w.vid, w.pid)),
            Err(e) => {
                ctx.log_fmt(format_args!("kind-uas: LOST its device - {}", e.as_str()));
                gs::ipc::park(&ctx)
            }
        }
        gs::task::sleep_ms(&ctx, 1_000);
    }
}

fn drive(ctx: &ServiceContext, dev: &UsbDevice) -> Result<(), UsbError> {
    let who = dev.info()?;
    let mut d = [0u8; 18];
    dev.control_in([0x80, 0x06, 0, 1, 0, 0, 18, 0], &mut d)?;
    // The product name: a string descriptor, in UTF-16, of which only ASCII is shown.
    let mut s = [0u8; 128];
    let n = dev.control_in([0x80, 0x06, d[15], 3, 0x09, 0x04, 128, 0], &mut s)?;
    let mut name = [b'?'; 64];
    let mut k = 0;
    for c in s[..n].chunks_exact(2).skip(1) {
        if k < name.len() && c[1] == 0 && c[0].is_ascii_graphic() | (c[0] == b' ') { name[k] = c[0]; }
        k = (k + 1).min(name.len());
    }
    // Every address a bound device may have: whichever is the stick's is among them.
    let moved = (1..128).any(|a| dev.control_out([0x00, 0x05, a, 0, 0, 0, 0, 0], &[]) != Err(UsbError::BadRequest));
    ctx.log(if moved { "kind-uas: MOVED its device to another address" } else { "kind-uas: may not move its device to another address" });
    let mut ev = [0u8; 8];
    ctx.log_fmt(format_args!("kind-uas: drove {:04x}:{:04x} through {} - product \"{}\"; an interrupt endpoint it has not: {}",
        who.vid, who.pid, dev.host(), core::str::from_utf8(&name[..k]).unwrap_or("?"),
        match dev.interrupt_in(&mut ev) { Err(UsbError::Failed) => "refused", Err(_) => "another error", Ok(_) => "ANSWERED" }));
    Ok(())
}
