// SPDX-License-Identifier: MIT OR Apache-2.0
//! The console stream's signals: bytes outside ASCII that a keyboard driver pushes into the console's input ring
//! to SAY something happened - a chord, a device notice - for the program reading the console to act on.
//!
//! They are the console's protocol, not a keyboard's: the shell reads them (through `gs::io`) and the USB
//! hosts push them, so both ends read ONE definition. They lived beside the HID decoding until that moved
//! to the USB domain library (`lib/usb`, 2026-12-08); they stay here because the standard library re-exports
//! them and must not depend on a domain library.

/// Console-stream signal for the Ctrl+Alt+Del secure-attention chord (the SEC-2 follow-up).
///
/// SEC-2 removed `REBOOT` from the USB drivers, so a driver can no longer hard-reset the machine
/// directly from any context. To keep the chord working, the driver does not reboot - it *signals*
/// the chord on the console stream, and the **shell**, which legitimately holds `REBOOT`, decides.
/// That preserves what SEC-2 actually won (no direct reboot syscall from a driver) while restoring
/// the UX, and it grants the driver nothing new: a `CONSOLE_PUSH` holder can already type `reboot`,
/// the residual §6.4 documents.
///
/// `0x80` is outside ASCII, so [`hid_to_ascii`] never emits it and it cannot collide with a typed
/// key. Both the drivers (producer) and the shell (consumer) read it from here, so the two cannot
/// drift apart.
pub const CTRL_ALT_DEL_SIGNAL: u8 = 0x80;

/// Console-stream signals for the audio shortcuts (`docs/audio.md`, "Keyboard shortcuts"): Ctrl+Alt+Up,
/// Ctrl+Alt+Down and Ctrl+Alt+M. The Ctrl+Alt+Del pattern exactly: the keyboard driver only SAYS the chord
/// happened, on the console stream, and the SHELL - which asks the audio driver - acts. The keyboard
/// drivers gain no capability and never speak to the audio driver. Outside ASCII, so no typed key
/// produces them, and read from here by both ends.
pub const VOLUME_UP_SIGNAL: u8 = 0x81;
pub const VOLUME_DOWN_SIGNAL: u8 = 0x82;
pub const MUTE_TOGGLE_SIGNAL: u8 = 0x83;

/// Console-stream signal from a USB host: it has just printed a device notice (`USB: WiFi dongle connected
/// (xhci)`) over whatever the console showed, and the program reading the console may want to put its own
/// line back. The shell redraws its prompt with the half-typed line under the notice; anything else ignores
/// it, because it is not a key. The hosts pushed a real Enter (`\n`) for this until 2026-10-24, and an Enter
/// is an ANSWER: a plug while `godspeed install` asked `[y/N]` answered it N, and at the prompt it ran the
/// half-typed line (the VisionFive card). Outside ASCII, so no typed key produces it, and read from here by
/// both ends.
pub const NOTICE_SIGNAL: u8 = 0x84;

/// Console-stream signal for a key that asks how the machine is doing, as a ThinkPad's ThinkVantage key does (`backlog/230`). The keyboard's
/// driver only says that it was pressed. The shell shows `hardware status` at its prompt, and anything else ignores it. Outside ASCII, so
/// no typed key produces it, and read from here by both ends.
pub const STATUS_SIGNAL: u8 = 0x85;

/// Console-stream signal for a key that changes the size of the text, as a ThinkPad's Fn+Space does. The driver only says that it was pressed.
/// The shell asks the `console` service for the other size at its prompt, and anything else ignores it. Outside ASCII, as above.
pub const TEXT_SIZE_SIGNAL: u8 = 0x86;
/// The same for one size larger (Ctrl and +), one smaller (Ctrl and -), and back to the size a screen begins with (Ctrl and 0), from any keyboard.
pub const TEXT_LARGER_SIGNAL: u8 = 0x88;
pub const TEXT_SMALLER_SIGNAL: u8 = 0x89;
pub const TEXT_NORMAL_SIGNAL: u8 = 0x8A;

/// Console-stream signal for a laptop's brightness keys: the firmware has changed the screen's brightness by itself, and the driver says that it
/// did. The shell asks how bright it is and shows it at its prompt, and anything else ignores it. Outside ASCII, as above.
pub const BRIGHTNESS_SIGNAL: u8 = 0x87;
