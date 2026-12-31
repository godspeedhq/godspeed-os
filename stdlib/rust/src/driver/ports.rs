// SPDX-License-Identifier: MIT OR Apache-2.0
//! A driver's PORTS: a device that has no registers in memory, only a status, a data and a command byte.
//!
//! # Why this exists
//!
//! Most devices answer in memory, and [`registers`](super::registers()) is their window. A few chips on a PC answer only
//! through the processor's I/O ports, which a program may not touch: a laptop's keyboard controller, and its embedded
//! controller, which knows the lid, the battery and the fan. The
//! kernel makes each access for the driver that was granted the device (`DevicePort`, CLAUDE.md 12.3).
//!
//! # What it is, and is not
//!
//! The one device the contract names (`hw_device = "keyboard_controller"`, `"embedded_controller"`,
//! `"key_memory"`, `"processor_temperature"` or `"memory_sticks"`) and the operator approved. No port is named here
//! or anywhere above the kernel. [`ports`] answers `None` where none was granted, and a driver says so and parks.
//!
//! **A command can be refused.** The kernel sends only commands that stay within the device: a PC's keyboard controller has
//! one that resets the whole machine, and driving a keyboard is not the power to reboot. An embedded controller may be asked for a
//! register and not told to change one, because its registers hold the fan. [`Ports::command`] answers `false`
//! and nothing was sent.
//!
//! **`key_memory` is five bytes and not a chip.** [`Ports::command`] chooses one of them by its address (0x65, 0x66, 0x67, 0x6C or 0x6E), and
//! [`Ports::read`] reads it, once one is chosen. The status is always 0, and there is no write. A ThinkPad's firmware marks some of its keys there.
//!
//! **`processor_temperature` is one register of 32 bits.** [`Ports::read32`] reads it, and there is nothing else to do with it.
//!
//! **`memory_sticks` is a bus with up to four sticks on it.** [`Ports::command`] with 1 asks for the bus and with 2 gives it back. In between, write the number of a byte
//! with [`Ports::write`], start its read with the stick's address (0x50 to 0x53), wait on the status, and [`Ports::read`] it. No stick can be written to.
//! Only a driver that has the bus may write: [`Ports::write`] without it ends the driver, as any access the device does not have does.
//!
//! What a byte MEANS, when to read it and how long to wait are the device's, and stay in its driver.
//!
//! ```ignore
//! let Some(kbd) = gs::driver::ports(&ctx) else {
//!     ctx.log("mykeyboard: no device was granted - nothing to drive");
//!     gs::ipc::park(&ctx)
//! };
//! while kbd.status() & 0x01 != 0 { let _byte = kbd.read(); }
//! ```

#[cfg(not(test))]
use godspeed_sdk::service_context::ServiceContext;

/// The port-reached device the kernel granted this driver. Every copy is the same device.
#[cfg(not(test))]
#[derive(Clone, Copy)]
pub struct Ports {
    ports: godspeed_sdk::mmio::Ports,
}

/// This driver's port-reached device, or `None` when the spawn granted none.
#[cfg(not(test))]
pub fn ports(_ctx: &ServiceContext) -> Option<Ports> {
    godspeed_sdk::mmio::Ports::granted().map(|ports| Ports { ports })
}

#[cfg(not(test))]
impl Ports {
    /// The device's status byte.
    pub fn status(&self) -> u8 {
        self.ports.status()
    }

    /// The device's data byte. Reading it takes it, so read only when the status says there is one.
    pub fn read(&self) -> u8 {
        self.ports.read()
    }

    /// The data of a device that is one register of 32 bits (`processor_temperature`), read in one go.
    pub fn read32(&self) -> u32 {
        self.ports.read32()
    }

    /// Write a data byte.
    pub fn write(&self, val: u8) {
        self.ports.write(val)
    }

    /// Send the device a command byte. `false` when the kernel refused it because it could reach beyond this device.
    #[must_use = "the command was NOT sent if this is false"]
    pub fn command(&self, cmd: u8) -> bool {
        self.ports.command(cmd)
    }
}
