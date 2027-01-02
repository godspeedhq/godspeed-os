// SPDX-License-Identifier: Apache-2.0
//! Putting a released system beside the one a drive has, and choosing which of the two starts (`os upgrade`, `os use`, `backlog/150`).
//!
//! The release is a file on the drive in use, and whoever asks may be wrong about it: so it is believed for its signature alone, by the one key that was
//! built in. Its bytes are hashed as they are written, and not before, so what was checked is what is on the drive.
//!
//! **The system that is running is never written over.** Nor is the one that starts, when neither is the one that runs. The copy that goes is taken off
//! the menu first and is put there again only when all of it is as it was signed, so a stop anywhere leaves a drive that starts the other.

use super::*;
use godspeed_bootvol::release::{self, is_older, open, Opened, Release};
use godspeed_bootvol::{File, Holds as Has, System, Version, Volume, Which, BLOCKS};
use godspeed_package::{ManifestSignature, Sha256Digest, Sha256Stream};

/// The public key that system releases are signed with, or nothing in a build that takes none.
const KEY: Option<&str> = option_env!("GODSPEED_SYSTEM_KEY");
/// What the menu of a drive calls the system that is running.
const THIS: &str = concat!(env!("CARGO_PKG_VERSION"), "+", env!("GODSPEED_GIT_SHA"));

/// How many of the file's pieces one request writes, of seven blocks each.
const EACH: u32 = 16;
const PIECE: usize = WRITE_RUN_MAX * BLOCK;
/// What an answer says in place of the next block when everything is written.
const DONE: u32 = u32::MAX;

/// An upgrade that is not finished.
pub struct Upgrade {
    /// The filesystem it was begun on.
    id: u64,
    room: parts::Part,
    /// What the drive holds when it is done.
    to: Volume,
    which: Which,
    /// The file, and where in it the system begins.
    path: [u8; PATH_MAX],
    path_len: usize,
    from: u64,
    release: Release,
    hash: Sha256Stream,
    at: u32,
}

fn other(w: Which) -> Which { match w { Which::A => Which::B, Which::B => Which::A } }

/// The system's part of the drive in use, and what is in it.
#[inline(never)]
fn here(ctx: &Disk) -> Result<(parts::Part, Volume), &'static str> {
    const NONE: &str = "the drive in use has no GodspeedOS on it: `os install` puts it there";
    let room = install::room_now(ctx).ok_or(NONE)?;
    let v = install::within(ctx, room, || {
        let menu = block_read(ctx, File::Menu.first()).ok_or(E_IO)?;
        if godspeed_bootvol::first_in(&menu).is_none() { return Err(NONE); }
        Volume::read(|at| block_read(ctx, at)).ok_or("its start-up part was not made by this system, and is left as it is")
    })?;
    Ok((room, v))
}

/// The copy that stays. It is the one that runs, when the drive has it: one that was put there and has not been started yet may not work.
fn keeps(v: &Volume) -> Which {
    let runs = |w: Which| v.copy(w).is_some_and(|s| s.version.as_str() == THIS);
    if !runs(v.starts()) && runs(other(v.starts())) { other(v.starts()) } else { v.starts() }
}

/// One request: `at` is 0 to begin, and what the last answer said after that. The answer is the next block, and how many are written and of how many.
#[inline(never)]
pub fn step(ctx: &Disk, vol: &mut Option<Fs>, at: u32, older: bool, path: &[u8], version: &[u8]) -> Result<[u32; 3], &'static str> {
    let f = vol.as_mut().ok_or("there is no filesystem")?;
    if f.read_only || f.replay_owed.get() { return Err("the drive can only be read"); }
    let mut u = if at == 0 { begin(ctx, f, older, path, version)? } else { ctx.upgrade.take().ok_or("it was not begun, or the filesystem started again: ask for it again")? };
    if u.id != f.id || install::room_now(ctx) != Some(u.room) { return Err(install::CHANGED); }
    // Two programs may ask at once, each about a file of its own.
    if u.path[..u.path_len] != *path || u.release.version.as_str().as_bytes() != version { return Err("another upgrade was begun: ask for it again"); }
    let of = u.release.bytes.div_ceil(BLOCK as u32);
    // Asked for twice, as when an answer was lost: it is where it is. A failure ends it, and the drive then starts the copy that stayed.
    if at != 0 && at == u.at {
        piece(ctx, f, &mut u)?;
        if u.at > of {
            finish(ctx, u)?;
            return Ok([DONE, of, of]);
        }
    }
    let said = [u.at, u.at - 1, of];
    ctx.upgrade.set(Some(u));
    Ok(said)
}

/// Checks the release, and takes the copy it goes in place of off the menu.
#[inline(never)]
/// What is in a release file, and everything that can be said against it before its bytes are read. Changes nothing.
#[inline(never)]
pub fn look(ctx: &Disk, vol: &Option<Fs>, older: bool, path: &[u8]) -> Result<Version, &'static str> {
    weigh(ctx, vol.as_ref().ok_or("there is no filesystem")?, older, path).map(|w| w.release.version)
}

struct Weighed { release: Release, from: u64, room: parts::Part, v: Volume, keep: Which, stays: Version }

fn weigh(ctx: &Disk, f: &Fs, older: bool, path: &[u8]) -> Result<Weighed, &'static str> {
    let (release, from) = signed(ctx, f, path)?;
    let (room, v) = here(ctx)?;
    let keep = keeps(&v);
    let stays = v.copy(keep).ok_or(E_IO)?.version;
    if release.version == stays { return Err("it is the version that the drive keeps"); }
    if !older && is_older(&release.version, &stays) { return Err("it is an older release: add `older` to allow that"); }
    Ok(Weighed { release, from, room, v, keep, stays })
}

fn begin(ctx: &Disk, f: &Fs, older: bool, path: &[u8], version: &[u8]) -> Result<Upgrade, &'static str> {
    ctx.upgrade.set(None);
    let Weighed { release, from, room, v, keep, stays } = weigh(ctx, f, older, path)?;
    // What somebody said yes to. The file may have been exchanged since it was looked at.
    if release.version.as_str().as_bytes() != version { return Err("the file has another version in it than it had"); }
    let which = other(keep);
    let to = v.with(which, Some(System { version: release.version, bytes: release.bytes }), which).ok_or("the system in it is too large for its place")?;
    let without = v.with(which, None, keep).ok_or(E_IO)?;
    menu(ctx, room, &without)?;
    ctx.log_fmt(format_args!("fs: putting GodspeedOS {} beside {}, {} KiB", release.version.as_str(), stays.as_str(), release.bytes / 1024));
    let mut p = [0; PATH_MAX];
    p.get_mut(..path.len()).ok_or("its path is too long")?.copy_from_slice(path);
    Ok(Upgrade { id: f.id, room, to, which, path: p, path_len: path.len(), from, release, hash: Sha256Stream::new(), at: 1 })
}

/// What the file says it is, when the key says so too, and where in it the system begins.
#[inline(never)]
fn signed(ctx: &Disk, f: &Fs, path: &[u8]) -> Result<(Release, u64), &'static str> {
    const NOT: &str = "the file is not a GodspeedOS system release";
    let key = KEY.filter(|k| !k.is_empty()).ok_or("this build takes no system releases: it was given no key to check one with")?;
    let mut b = [0u8; MAX_FILE_BYTES];
    let n = f.read_at(ctx, path, 0, MAX_FILE_BYTES, &mut b)?.ok_or("there is no such file, or it could not be read")?;
    let Opened { manifest, signature, at, size } = open(&b[..n]).ok_or(NOT)?;
    let sig = ManifestSignature::parse(signature).map_err(|_| "its signature is not in the form of one")?;
    if key.parse() != Ok(sig.key) { return Err("it is signed with a key that is not the one for system releases"); }
    sig.verify(manifest.as_bytes()).map_err(|_| "its signature is not for what it says")?;
    let r = Release::parse(manifest).ok_or(NOT)?;
    if machine(ctx).ok_or("this machine does not hand over the system it was started from")? != r.arch { return Err("it is for another kind of processor"); }
    if size != r.bytes as u64 { return Err("the file is not the size that was signed"); }
    Ok((r, at))
}

/// Which machine this is, as the file of the running system says.
#[inline(never)]
fn machine(ctx: &Disk) -> Option<&'static str> {
    let mut page = [0u8; 4096];
    let n = ctx.boot_file_read(0, 0, &mut page)?;
    release::arch_of(page.get(..n)?)
}

/// The next pieces of the file, written and hashed. `u.at` is one past the blocks that are written, and one more than that at the end.
#[inline(never)]
fn piece(ctx: &Disk, f: &Fs, u: &mut Upgrade) -> Result<(), &'static str> {
    let mut run = [[0u8; BLOCK]; WRITE_RUN_MAX];
    let bytes = u.release.bytes;
    for _ in 0..EACH {
        let done = (u.at - 1) * BLOCK as u32;
        let want = (bytes.saturating_sub(done) as usize).min(PIECE);
        if want == 0 { break; }
        let flat = run.as_flattened_mut();
        flat.fill(0);
        let mut n = 0;
        while n < want {
            match f.read_at(ctx, &u.path[..u.path_len], u.from + done as u64 + n as u64, want - n, &mut flat[n..want])? {
                Some(got) if got > 0 => n += got,
                _ => return Err("the file ended early, or a block of it could not be read"),
            }
        }
        u.hash.update(&flat[..want]);
        let blocks = want.div_ceil(BLOCK);
        let first = File::Copy(u.which).first() + (u.at - 1) as u64;
        if !install::within(ctx, u.room, || block_write_run(ctx, first, &run[..blocks])) { return Err(E_IO); }
        u.at += blocks as u32;
    }
    if (u.at - 1) as u64 * BLOCK as u64 >= bytes as u64 { u.at = bytes.div_ceil(BLOCK as u32) + 1; }
    Ok(())
}

/// Puts the copy on the menu, as the one that starts, when what was written is what was signed.
#[inline(never)]
fn finish(ctx: &Disk, u: Upgrade) -> Result<(), &'static str> {
    if u.hash.finish() != Sha256Digest(u.release.digest) { return Err("the file is damaged: what is in it is not what was signed"); }
    let mut b = [0u8; BLOCK];
    let wrote = install::within(ctx, u.room, || Volume::changed(u.which).filter(|at| *at != File::Menu.first()).all(|at| {
        u.to.block(at, &mut b) == Has::Nothing || block_write(ctx, at, &b)
    }) && block_flush(ctx));
    if !wrote { return Err("the drive does not say that it has written it"); }
    menu(ctx, u.room, &u.to)?;
    ctx.log_fmt(format_args!("fs: GodspeedOS {} is on the drive in use, and starts next", u.release.version.as_str()));
    Ok(())
}

/// Writes the menu, whole, and waits for the drive to have it.
fn menu(ctx: &Disk, room: parts::Part, v: &Volume) -> Result<(), &'static str> {
    let mut b = [0u8; BLOCK];
    v.block(File::Menu.first(), &mut b);
    if install::within(ctx, room, || block_write(ctx, File::Menu.first(), &b) && block_flush(ctx)) { Ok(()) } else { Err("the drive does not say that it has written it") }
}

/// `os use <version>`: that one of the two starts from now on.
#[inline(never)]
pub fn choose(ctx: &Disk, vol: &Option<Fs>, version: &[u8]) -> Result<(), &'static str> {
    if vol.as_ref().is_none_or(|f| f.read_only || f.replay_owed.get()) { return Err("the drive can only be read"); }
    let want = core::str::from_utf8(version).ok().and_then(Version::new).ok_or("that is no version")?;
    let (room, v) = here(ctx)?;
    let w = [Which::A, Which::B].into_iter().find(|w| v.copy(*w).is_some_and(|s| s.version == want)).ok_or("the drive in use does not have that version")?;
    if w == v.starts() { return Ok(()); }
    ctx.upgrade.set(None);
    menu(ctx, room, &v.with(w, v.copy(w), w).ok_or(E_IO)?)
}

const _: () = assert!(BLOCKS < DONE as u64);
