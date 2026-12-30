// SPDX-License-Identifier: Apache-2.0
//! kind-stick: one SCSI INQUIRY to QEMU's USB stick (46f4:0001), through whichever host has it.
//!
//! USB mass storage, bulk only: a 31-byte command goes out, the answer comes in, then a 13-byte status.

#![deny(unsafe_code)]
#![no_std]
#![no_main]

use godspeed::driver::bus::{UsbDevice, UsbError};
use godspeed::{self as gs, ServiceContext};

const INQUIRY_LEN: usize = 36;
/// `ehci` waits 20 ms for an answer each time it is asked.
const ASKS: u32 = 50;

#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn service_main(ctx: ServiceContext) -> ! {
    let Some(dev) = UsbDevice::granted(&ctx) else {
        ctx.log("kind-stick: no USB device was granted - nothing to drive");
        gs::ipc::park(&ctx)
    };
    if let Err(e) = drive(&ctx, &dev) {
        ctx.log_fmt(format_args!("kind-stick: the stick was not driven - {}", e.as_str()));
    }
    gs::ipc::park(&ctx)
}

fn drive(ctx: &ServiceContext, dev: &UsbDevice) -> Result<(), UsbError> {
    let who = dev.info()?;
    let mut cmd = [0u8; 31];
    cmd[..4].copy_from_slice(b"USBC");
    cmd[4..8].copy_from_slice(&1u32.to_le_bytes());
    cmd[8..12].copy_from_slice(&(INQUIRY_LEN as u32).to_le_bytes());
    cmd[12] = 0x80; // the data comes in
    cmd[14] = 6;
    cmd[15] = 0x12;
    cmd[19] = INQUIRY_LEN as u8;
    dev.bulk_out(0, &cmd)?;
    let mut buf = [0u8; 512];
    let n = answer(dev, &mut buf)?;
    let mut status = [0u8; 512];
    let s = answer(dev, &mut status)?;
    let text = |a: usize, b: usize| core::str::from_utf8(buf.get(a..b).unwrap_or(&[])).unwrap_or("?").trim_end();
    ctx.log_fmt(format_args!(
        "kind-stick: drove {:04x}:{:04x} through {} - INQUIRY {} bytes: vendor \"{}\", product \"{}\"; status {}",
        who.vid, who.pid, dev.host(), n, text(8, 16), text(16, 32), if s == 13 { status[12] } else { 0xFF }));
    Ok(())
}

fn answer(dev: &UsbDevice, buf: &mut [u8]) -> Result<usize, UsbError> {
    for _ in 0..ASKS {
        let n = dev.bulk_in(buf)?;
        if n > 0 { return Ok(n); }
    }
    Ok(0)
}
