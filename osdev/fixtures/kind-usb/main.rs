// SPDX-License-Identifier: Apache-2.0
//! kind-usb: QEMU's FTDI serial adapter (0403:6001), one line each way, through whichever host has it.
//!
//! Every packet the adapter sends starts with two bytes about its line; what follows them is what came in from the serial port.

#![deny(unsafe_code)]
#![no_std]
#![no_main]

use godspeed::driver::bus::{UsbDevice, UsbError};
use godspeed::{self as gs, ServiceContext};

const LISTEN_SECS: i64 = 10;
const LINE: &[u8] = b"hello from a Godspeed driver package\r\n";
/// Standard request: get the device descriptor, 18 bytes.
const DEVICE_DESCRIPTOR: [u8; 8] = [0x80, 6, 0, 1, 0, 0, 18, 0];

#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn service_main(ctx: ServiceContext) -> ! {
    let Some(dev) = UsbDevice::granted(&ctx) else {
        ctx.log("kind-usb: no USB device was granted - nothing to drive");
        gs::ipc::park(&ctx)
    };
    if let Err(e) = drive(&ctx, &dev) {
        ctx.log_fmt(format_args!("kind-usb: the adapter was not driven - {}", e.as_str()));
    }
    gs::ipc::park(&ctx)
}

fn drive(ctx: &ServiceContext, dev: &UsbDevice) -> Result<(), UsbError> {
    let who = dev.info()?;
    let mut desc = [0u8; 18];
    let n = dev.control_in(DEVICE_DESCRIPTOR, &mut desc)?;
    if n < 18 {
        ctx.log_fmt(format_args!("kind-usb: the device descriptor came back {} bytes long, not 18", n));
        return Ok(());
    }
    let sent = dev.bulk_out(0, LINE);
    ctx.log_fmt(format_args!("kind-usb: listening on the adapter's bulk IN for up to {} s", LISTEN_SECS));
    let mut line = [0u8; 64];
    let mut len = 0;
    let end = gs::task::uptime_secs(ctx) + LISTEN_SECS;
    let mut buf = [0u8; 512];
    while gs::task::uptime_secs(ctx) < end && !line[..len].contains(&b'\n') {
        let n = dev.bulk_in(&mut buf)?;
        for &b in buf[..n].iter().skip(2) {
            if len < line.len() { line[len] = b; len += 1; }
        }
    }
    let text = core::str::from_utf8(&line[..len]).unwrap_or("?").trim_end();
    ctx.log_fmt(format_args!(
        "kind-usb: drove {:04x}:{:04x} through {} - device release {:04x}, {} bytes sent by bulk OUT {}, bulk IN {} bytes: \"{}\"",
        who.vid, who.pid, dev.host(), u16::from_le_bytes([desc[12], desc[13]]), LINE.len(), if sent.is_ok() { "ok" } else { "FAILED" }, len, text));
    Ok(())
}
