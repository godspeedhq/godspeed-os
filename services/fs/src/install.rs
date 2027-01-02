// SPDX-License-Identifier: Apache-2.0
//! Putting the running system on a drive that holds files, so that a PC starts from it (`os install`, `backlog/150`).
//!
//! What is written is what this machine was started from, which the kernel hands out. Nobody gives `fs` a system to write: whoever asks says which drive,
//! and what the version is called in the menu. It is asked for a piece at a time ([`step`]), so a drive that is slow holds nobody else up for long.
//!
//! The menu is written last of all. Without it the drive is one that has files, and asking again starts from the beginning.

use super::*;
use godspeed_bootvol::{first_in, versions_in, File, Holds as Has, System, Version, Volume, Which, BLOCK as BOOT_BLOCK, BLOCKS};

const _: () = assert!(BOOT_BLOCK == BLOCK && BLOCKS == parts::ROOM);

/// How many blocks one request writes, at most.
const EACH: usize = 16 * WRITE_RUN_MAX;
/// How many blocks at the start of a part a volume may say in what it is: 64 KiB.
const SAYS: u64 = 128;
/// What an answer says in place of the next block when everything is written.
const DONE: u32 = u32::MAX;

/// An install that is not finished.
#[derive(Clone, Copy)]
pub struct Install { drive: u8, id: u64, room: parts::Part, volume: Volume, at: u32, written: u32, of: u32 }

/// The system's part of the drive that is open, when its files end where that begins: so says the table as it was read when the drive was opened, or
/// written since. Every request asks it anew. Between two of them somebody else may have formatted the drive, and its files are then where the system was going.
pub fn room_now(ctx: &Disk) -> Option<parts::Part> {
    let blocks = drive_blocks(ctx).filter(|&n| n > 0)?;
    let (files, room) = parts::with_system(blocks, parts::layout(blocks)?)?;
    (ctx.part.get() == files).then_some(room)
}

/// What is said when it is not the drive, or not the filesystem, that a request before this one was about.
pub const CHANGED: &str = "the drive was changed while it was written: ask for it again";

/// The kernel's number for a file.
fn number(f: File) -> u16 { match f { File::Uefi => 1, File::Bios => 2, File::Start => 3, _ => 0 } }

/// One request: `at` is 0 to begin, and what the last answer said after that. The answer is the next block, and how many are written and of how many.
#[inline(never)]
pub fn step(ctx: &Disk, vol: &mut Option<Fs>, at: u32, name: &[u8]) -> Result<[u32; 3], &'static str> {
    let here = ctx.drive.get();
    if at == 0 { ctx.install.set(Some(begin(ctx, vol, name)?)); }
    let mut i = ctx.install.get().filter(|i| i.drive == here).ok_or("it was not begun, or the filesystem started again: ask for it again")?;
    // Asked for twice, as when an answer was lost: it is where it is.
    if at != 0 && at != i.at { return Ok([i.at, i.written, i.of]); }
    if vol.as_ref().map(|f| f.id) != Some(i.id) || room_now(ctx) != Some(i.room) {
        ctx.install.set(None);
        return Err(CHANGED);
    }
    if at != 0 { within(ctx, i.room, || piece(ctx, &mut i))?; }
    if i.at as u64 >= BLOCKS {
        finish(ctx, &i)?;
        ctx.install.set(None);
        ctx.log_fmt(format_args!("fs: drive {} has the system on it, and a PC can start from it", here));
        return Ok([DONE, i.of, i.of]);
    }
    if at == 0 { i.at = 1; }
    ctx.install.set(Some(i));
    Ok([i.at, i.written, i.of])
}

/// What drive `n` starts a PC with: its versions, the one that starts first; none when it starts none of ours. `Err` when it could not be read. Nothing is written.
#[inline(never)]
pub fn on(ctx: &Disk, n: u8) -> Result<[Option<Version>; 2], ()> {
    ctx.beside(n, || {
        let blocks = drive_blocks(ctx).filter(|&b| b > 0).ok_or(())?;
        let list = parts::list(blocks, |b| block_read(ctx, b)).ok_or(())?;
        for p in list.iter().flatten().filter(|p| p.blocks == parts::ROOM) {
            let menu = block_read(ctx, p.first + File::Menu.first()).ok_or(())?;
            let has = versions_in(&menu);
            if has[0].is_some() { return Ok(has); }
        }
        Ok([None; 2])
    })
}

/// `f`, with blocks counted from the first of `part`.
pub fn within<T>(ctx: &Disk, part: parts::Part, f: impl FnOnce() -> T) -> T {
    let was = ctx.part.replace(part);
    let got = f();
    ctx.part.set(was);
    got
}

/// Nothing in the system's part that could start a PC. It was the end of the files, so what a file held is still there: with a table that calls it the
/// system's, a PC would start from whatever somebody had once written in it. So this is on the drive BEFORE the table says so, and again at each beginning.
///
/// The blocks are those where a volume of any kind says what it is, the copy of a FAT's first block among them, and the menu.
#[inline(never)]
pub fn clear(ctx: &Disk, room: parts::Part) -> Result<(), &'static str> {
    const NONE: [[u8; BLOCK]; WRITE_RUN_MAX] = [[0; BLOCK]; WRITE_RUN_MAX];
    let done = within(ctx, room, || (0..SAYS).step_by(WRITE_RUN_MAX).all(|b| block_write_run(ctx, b, &NONE)) && block_write(ctx, File::Menu.first(), &NONE[0]));
    if done && block_flush(ctx) { Ok(()) } else { Err("the system's part could not be cleared") }
}

#[inline(never)]
fn begin(ctx: &Disk, vol: &mut Option<Fs>, name: &[u8]) -> Result<Install, &'static str> {
    let version = core::str::from_utf8(name).ok().and_then(Version::new).ok_or("its version is not one the menu can show")?;
    let size = |f: File| ctx.boot_file_size(number(f)).and_then(|n| u32::try_from(n).ok()).unwrap_or(0);
    let lens = [File::Uefi, File::Bios, File::Start].map(size);
    let system = System { version, bytes: size(File::Copy(Which::A)) };
    if system.bytes == 0 { return Err("this machine does not hand over the system it was started from"); }
    if lens.contains(&0) { return Err("this machine was started without the boot loader's files"); }
    let f = vol.as_mut().ok_or("it has no filesystem")?;
    let id = f.id;
    let room = f.make_room(ctx)?;
    let volume = Volume::new(room.first as u32, id as u32, lens, Some(system), None, Which::A).ok_or("the system is too large for its part")?;
    within(ctx, room, || {
        let menu = block_read(ctx, File::Menu.first()).ok_or(E_IO)?;
        if first_in(&menu).is_some() { return Err("GodspeedOS is on it already"); }
        Ok(())
    })?;
    clear(ctx, room)?;
    let own = lens.iter().sum::<u32>() + system.bytes;
    ctx.log_fmt(format_args!("fs: putting GodspeedOS {} on drive {}, {} KiB", version.as_str(), ctx.drive.get(), own / 1024));
    Ok(Install { drive: ctx.drive.get(), id, room, volume, at: 0, written: 0, of: volume.written() })
}

/// The next [`EACH`] blocks.
#[inline(never)]
fn piece(ctx: &Disk, i: &mut Install) -> Result<(), &'static str> {
    let mut from = Page { which: u16::MAX, at: 0, bytes: [0; 4096] };
    let mut run = [[0u8; BLOCK]; WRITE_RUN_MAX];
    let (mut first, mut n, mut wrote, mut at) = (0u64, 0usize, 0usize, i.at as u64);
    loop {
        // The first block and the menu make it a volume that starts, so they come last.
        let has = if at >= BLOCKS || at == 0 || at == File::Menu.first() { Has::Nothing } else { i.volume.block(at, &mut run[n]) };
        if let Has::Of(f, byte) = has { from.copy(ctx, number(f), byte, &mut run[n])?; }
        if has != Has::Nothing {
            if n == 0 { first = at; }
            n += 1;
            wrote += 1;
            at += 1;
        }
        if n > 0 && (has == Has::Nothing || n == WRITE_RUN_MAX) {
            if !block_write_run(ctx, first, &run[..n]) { return Err(E_IO); }
            n = 0;
            if wrote >= EACH { break; }
        }
        if has == Has::Nothing {
            if at >= BLOCKS { break; }
            at += 1;
        }
    }
    i.at = at as u32;
    i.written += wrote as u32;
    Ok(())
}

/// What makes it start: the volume's first block, the loader's own blocks, the drive's first, and the menu. Each is on the drive before the next.
#[inline(never)]
fn finish(ctx: &Disk, i: &Install) -> Result<(), &'static str> {
    let flushed = |ok: bool| if ok && block_flush(ctx) { Ok(()) } else { Err("the drive does not say that it has written it") };
    let mut b = [0u8; BLOCK];
    i.volume.block(0, &mut b);
    flushed(within(ctx, i.room, || block_write(ctx, 0, &b)))?;

    let mut from = Page { which: u16::MAX, at: 0, bytes: [0; 4096] };
    let blocks = i.volume.size(File::Start).div_ceil(BLOCK as u32);
    if blocks < 2 || blocks as u64 - 1 > parts::STAGE.blocks { return Err("the boot loader's first part is not as it should be"); }
    for k in 1..blocks {
        from.copy(ctx, number(File::Start), k * BLOCK as u32, &mut b)?;
        if !within(ctx, parts::STAGE, || block_write(ctx, k as u64 - 1, &b)) { return Err(E_IO); }
    }
    from.copy(ctx, number(File::Start), 0, &mut b)?;
    flushed(ctx.whole(|| {
        // The drive's own in that block stay: what a diskette's place would be used for, its number, and its table.
        let Some(was) = block_read(ctx, 0) else { return false };
        for keep in [218..224, 440..512] { b[keep.clone()].copy_from_slice(&was[keep]); }
        block_write(ctx, 0, &b)
    }))?;
    i.volume.block(File::Menu.first(), &mut b);
    flushed(within(ctx, i.room, || block_write(ctx, File::Menu.first(), &b)))
}

/// The piece of a file that was asked for last.
struct Page { which: u16, at: u32, bytes: [u8; 4096] }

impl Page {
    /// The block of file `which` from `byte` on, with zeros after its end.
    fn copy(&mut self, ctx: &Disk, which: u16, byte: u32, out: &mut [u8; BLOCK]) -> Result<(), &'static str> {
        let (page, within) = (byte & !4095, (byte & 4095) as usize);
        if (self.which, self.at) != (which, page) {
            self.bytes = [0; 4096];
            ctx.boot_file_read(which, page as u64, &mut self.bytes).filter(|&n| n > 0).ok_or("the system this machine was started from could not be read")?;
            (self.which, self.at) = (which, page);
        }
        out.copy_from_slice(&self.bytes[within..within + BLOCK]);
        Ok(())
    }
}
