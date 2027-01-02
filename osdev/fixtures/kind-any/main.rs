// SPDX-License-Identifier: Apache-2.0
//! kind-any: one SCSI INQUIRY to whichever USB stick it is given: its contract names none (`hw_usb_class`).
//!
//! USB mass storage, bulk only: a 31-byte command goes out, the answer comes in, then a 13-byte status. Then the same again, told of
//! each transfer (`notify_bulk_in`) instead of asking for it.

#![deny(unsafe_code)]
#![no_std]
#![no_main]

use godspeed::driver::bus::{wire, UsbDevice, UsbError};
use godspeed::{self as gs, ServiceContext};

const INQUIRY_LEN: usize = 36;
/// `ehci` waits 20 ms for an answer each time it is asked.
const ASKS: u32 = 50;

#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn service_main(ctx: ServiceContext) -> ! {
    let Some(dev) = UsbDevice::granted(&ctx) else {
        ctx.log("kind-any: no USB device was granted - nothing to drive");
        gs::ipc::park(&ctx)
    };
    if let Err(e) = drive(&ctx, &dev).and_then(|()| told(&ctx, &dev)) {
        ctx.log_fmt(format_args!("kind-any: the stick was not driven - {}", e.as_str()));
    }
    gs::ipc::park(&ctx)
}

fn drive(ctx: &ServiceContext, dev: &UsbDevice) -> Result<(), UsbError> {
    let who = dev.info()?;
    inquiry(dev)?;
    let mut buf = [0u8; 512];
    let n = answer(dev, &mut buf)?;
    let mut status = [0u8; 512];
    let s = answer(dev, &mut status)?;
    let text = |a: usize, b: usize| core::str::from_utf8(buf.get(a..b).unwrap_or(&[])).unwrap_or("?").trim_end();
    ctx.log_fmt(format_args!(
        "kind-any: drove {:04x}:{:04x} through {} - INQUIRY {} bytes: vendor \"{}\", product \"{}\"; status {}",
        who.vid, who.pid, dev.host(), n, text(8, 16), text(16, 32), if s == 13 { status[12] } else { 0xFF }));
    Ok(())
}

/// The same, three times over, told of each transfer instead of asking.
fn told(ctx: &ServiceContext, dev: &UsbDevice) -> Result<(), UsbError> {
    dev.notify_bulk_in()?;
    let mut buf = [0u8; 512];
    let empty = dev.bulk_in(&mut buf)?;
    let (mut got, mut notes) = (0, 0);
    for _ in 0..3 {
        inquiry(dev)?;
        for want in [INQUIRY_LEN, 13] {
            let mut n = 0;
            for _ in 0..ASKS {
                n = dev.bulk_in(&mut buf)?;
                if n > 0 { break; }
                let note = match dev.take_held() { Some(r) => Some(r.msg), None => gs::ipc::recv_within_ms(ctx, 1_000) };
                notes += note.is_some_and(|m| m.payload_bytes() == [wire::NOTE_BULK_IN]) as u32;
            }
            got += (n == want) as u32;
        }
    }
    ctx.log_fmt(format_args!("kind-any: told of its transfers - {} bytes before any, {} of 6 whole, by notes: {}", empty, got, if notes > 0 { "yes" } else { "no" }));
    Ok(())
}

fn inquiry(dev: &UsbDevice) -> Result<(), UsbError> {
    let mut cmd = [0u8; 31];
    cmd[..4].copy_from_slice(b"USBC");
    cmd[4..8].copy_from_slice(&1u32.to_le_bytes());
    cmd[8..12].copy_from_slice(&(INQUIRY_LEN as u32).to_le_bytes());
    cmd[12] = 0x80; // the data comes in
    cmd[14] = 6;
    cmd[15] = 0x12;
    cmd[19] = INQUIRY_LEN as u8;
    dev.bulk_out(0, &cmd)
}

fn answer(dev: &UsbDevice, buf: &mut [u8]) -> Result<usize, UsbError> {
    for _ in 0..ASKS {
        let n = dev.bulk_in(buf)?;
        if n > 0 { return Ok(n); }
    }
    Ok(0)
}
