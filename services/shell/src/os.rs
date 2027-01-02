// SPDX-License-Identifier: Apache-2.0
//! `os`: which drives have the system on them, putting it on one, putting a newer one beside it, and choosing which of the two starts
//! (`utilities/74_os.md`). `fs` writes it (`services/fs/src/install.rs`, `upgrade.rs`), from what the machine was started from or from a signed file; this
//! says which, and asks first.

use super::generate::Bar;
use super::{confirm, disk_format, disks_here, drain_stale_fs_replies, drive_to_change, drives_format, drives_use, drives_what, gs, label_ok, term, Chosen,
            FixedStr, ShellCtx, ShellError, Table, ARCH};
use gs::fs::DiskHolds;

const USAGE: &str = "usage: os | os install on <drive> [as <label>] [force] [yes] | os upgrade [from <file>] [older] [yes] | os use <version>";
/// What the menu of a drive calls this system: the release, and the commit it was built from.
const THIS: &str = concat!(env!("CARGO_PKG_VERSION"), "+", env!("GODSPEED_GIT_SHA"));
/// The smallest drive that holds files and the system, in sectors: 1026 MiB.
const SMALLEST: u64 = 1026 * 2048;
const BLOCK: u64 = 512;

pub(super) fn cmd(ctx: &ShellCtx, cwd: &super::Cwd, words: &[&str]) -> Result<(), ShellError> {
    if words.is_empty() { return list(ctx); }
    // `force` and `yes` may stand anywhere after the drive, and can be no label.
    let has = |w: &str| words.iter().any(|a| *a == w);
    let mut kept = [""; super::MAX_ARGS];
    let mut n = 0;
    for w in words.iter().filter(|w| !matches!(**w, "force" | "yes")) { kept[n] = w; n += 1; }
    let (sel, label) = match kept[..n] {
        ["use", v] if !has("force") => return choose(ctx, v),
        ["upgrade"] if !has("force") => return fetch(ctx, false, has("yes")),
        ["upgrade", "older"] if !has("force") => return fetch(ctx, true, has("yes")),
        ["upgrade", "from", file] if !has("force") => return upgrade(ctx, cwd, file, false, has("yes")),
        ["upgrade", "from", file, "older"] if !has("force") => return upgrade(ctx, cwd, file, true, has("yes")),
        ["install", "on", d] => (d, ""),
        ["install", "on", d, "as", l] if !l.is_empty() => (d, l),
        _ => { term::println(ctx, USAGE); return Err(ShellError::Unknown); }
    };
    let chosen = drive_to_change(ctx, sel).ok_or(ShellError::Unknown)?;
    install(ctx, chosen, label, has("force"), has("yes"))
}

/// The drives that have the system on them, as records: what each calls it is its menu's word.
#[inline(never)]
pub(super) fn table(ctx: &ShellCtx) -> Option<Table> {
    let disks = disks_here(ctx)?;
    let mut t = Table::new(&["drive", "version", "starts", "label"]);
    for (i, d) in disks.there() {
        drain_stale_fs_replies(ctx);
        // One that cannot be read is said by `drives`.
        for (k, v) in ctx.fs().systems_on(i as u8).unwrap_or([None; 2]).iter().flatten().enumerate() {
            let starts = if k == 0 { "yes" } else { "no" };
            let row = [t.intern(disks.called(i).as_str().as_bytes()), t.intern(v.as_str().as_bytes()), t.intern(starts.as_bytes()),
                       t.intern(super::or_dash(super::disk_label(d)).as_bytes())];
            t.add_row(&row);
        }
    }
    Some(t)
}

#[inline(never)]
fn list(ctx: &ShellCtx) -> Result<(), ShellError> {
    term::println_fmt(ctx, format_args!("running  GodspeedOS {} {}", THIS, ARCH));
    let disks = disks_here(ctx).ok_or(ShellError::Unknown)?;
    let mut any = false;
    for (i, d) in disks.there() {
        drain_stale_fs_replies(ctx);
        for (k, v) in ctx.fs().systems_on(i as u8).unwrap_or([None; 2]).iter().flatten().enumerate() {
            if !any { term::println(ctx, "DRIVE  VERSION                           STARTS  LABEL"); }
            any = true;
            term::println_fmt(ctx, format_args!("{:<5}  {:<32}  {:<6}  {}", disks.called(i).as_str(), v.as_str(), if k == 0 { "yes" } else { "no" },
                super::or_dash(super::disk_label(d))));
        }
    }
    if !any { term::println(ctx, "no drive has GodspeedOS on it - `os install on <drive>` puts it on one"); }
    Ok(())
}

/// The systems on the drive in use, the one that starts first.
fn on_mine(ctx: &ShellCtx) -> Option<[Option<gs::fs::SystemVersion>; 2]> {
    let disks = disks_here(ctx)?;
    let Some(i) = disks.in_use() else { term::println(ctx, "os: no drive is in use. `drives` lists them"); return None; };
    drain_stale_fs_replies(ctx);
    match ctx.fs().systems_on(i as u8) {
        Ok(has) if has[0].is_some() => Some(has),
        Ok(_) => { term::println_fmt(ctx, format_args!("os: {} has no GodspeedOS on it - `os install on {}` puts it there", disks.called(i).as_str(), disks.called(i).as_str())); None }
        Err(e) => { term::println_fmt(ctx, format_args!("os: {} could not be read: {}", disks.called(i).as_str(), e.as_str())); None }
    }
}

const BACK: &str = "  The one before it stays. If the new one does not work, choose the other in the menu that the PC shows for three seconds as it starts";

fn refused(ctx: &ShellCtx, fs: &gs::fs::Fs, e: gs::Error) -> Result<(), ShellError> {
    let why = fs.reason();
    term::println_fmt(ctx, format_args!("os: not upgraded: {}", if why.is_empty() { e.as_str() } else { why }));
    Err(ShellError::Unknown)
}

#[inline(never)]
fn upgrade(ctx: &ShellCtx, cwd: &super::Cwd, file: &str, older: bool, yes: bool) -> Result<(), ShellError> {
    let mut buf = [0u8; super::PATH_MAX];
    let path = super::resolve_or_err(ctx, cwd, file, &mut buf).ok_or(ShellError::Unknown)?;
    // `fs` reads it from the drive that it writes to.
    if path.first() != Some(&b'/') { term::println(ctx, "os: copy the file to this machine's own drive first"); return Err(ShellError::Unknown); }
    on_mine(ctx).ok_or(ShellError::Unknown)?;
    apply(ctx, path, None, older, yes)
}

/// Where a system from a registry is kept until it is on the drive.
const FETCHED: &str = "/system/upgrade.gsp";

/// `os upgrade`: the newest system that a registry has. It is downloaded to a file, and from there on it is as any other file.
#[inline(never)]
fn fetch(ctx: &ShellCtx, older: bool, yes: bool) -> Result<(), ShellError> {
    let has = on_mine(ctx).ok_or(ShellError::Unknown)?;
    let mut t = Table::new(&[]);
    if !super::godspeed_answer(ctx, "system", &mut t) { return Err(ShellError::Unknown); }
    let Some(r) = (0..t.nrows()).find(|r| t.cell_bytes(*r, 0) == b"system" && t.cell_bytes(*r, 1) != b"-") else { return super::godspeed_present(ctx, &mut t) };
    let (mut version, mut line) = (FixedStr::<32>::new(), FixedStr::<400>::new());
    use core::fmt::Write as _;
    let of = |c| core::str::from_utf8(t.cell_bytes(r, c)).unwrap_or("");
    let _ = write!(version, "{}", of(1));
    let _ = write!(line, "download {} {}", of(2), FETCHED);
    let new = version.as_str();
    let says = |why: core::fmt::Arguments| { term::println_fmt(ctx, format_args!("os: {}", why)); Err(ShellError::Unknown) };
    // It keeps what fits, so a full one was cut.
    if !line.as_str().ends_with(FETCHED) { return says(format_args!("the registry's link is too long")); }
    if new == THIS { term::println_fmt(ctx, format_args!("GodspeedOS {} is the newest there is, and it is running", new)); return Ok(()); }
    if has.iter().flatten().any(|v| v.as_str() == new) { return says(format_args!("{} is on the drive already: `os use {}` has it start", new, new)); }
    if !older && is_older(new) { return says(format_args!("the newest there is, {}, is older than this one: `os upgrade older` takes it", new)); }
    if !confirm(ctx, yes, format_args!("Download GodspeedOS {}, put it beside {}, and start it from then on. Continue? [y/N] ", new, THIS)) { return says(format_args!("aborted")); }
    // What a stopped one left. Nobody else writes this name.
    drain_stale_fs_replies(ctx);
    let _ = ctx.fs().delete(FETCHED);
    if !super::godspeed_answer(ctx, line.as_str(), &mut t) { return Err(ShellError::Unknown); }
    if (0..t.nrows()).any(|r| t.cell_bytes(r, 0) == b"status" && t.cell_bytes(r, 1) == b"failed") { return super::godspeed_present(ctx, &mut t); }
    let did = if ctx.quit.get() { says(format_args!("stopped, and nothing was changed")) } else { apply(ctx, FETCHED.as_bytes(), Some(new), older, true) };
    drain_stale_fs_replies(ctx);
    if ctx.fs().delete(FETCHED).is_err() { term::println_fmt(ctx, format_args!("  {} could not be deleted, and is not needed any more", FETCHED)); }
    did
}

fn is_older(new: &str) -> bool {
    use godspeed_bootvol::{release::is_older, Version};
    matches!((Version::new(new), Version::new(THIS)), (Some(n), Some(t)) if is_older(&n, &t))
}

/// Puts the system in `path` on the drive in use. `agreed` is the version that somebody has said yes to already, and then no other is taken.
#[inline(never)]
fn apply(ctx: &ShellCtx, path: &[u8], agreed: Option<&str>, older: bool, yes: bool) -> Result<(), ShellError> {
    drain_stale_fs_replies(ctx);
    let mut fs = ctx.fs();
    let new = match fs.system_in(path, older) { Ok(v) => v, Err(e) => return refused(ctx, &fs, e) };
    if let Some(a) = agreed.filter(|a| *a != new.as_str()) {
        term::println_fmt(ctx, format_args!("os: not upgraded: the file holds {}, and not {}", new.as_str(), a));
        return Err(ShellError::Unknown);
    }
    if agreed.is_none() && !confirm(ctx, yes, format_args!("Put GodspeedOS {} beside {}, and start it from then on. Continue? [y/N] ", new.as_str(), THIS)) {
        term::println(ctx, "os: aborted");
        return Err(ShellError::Unknown);
    }
    let mut bar: Option<Bar> = None;
    drain_stale_fs_replies(ctx);
    let did = fs.upgrade_system(path, &new, older, |done, of| {
        bar.get_or_insert_with(|| Bar::new(ctx, "writing", of as u64 * BLOCK)).at(ctx, done as u64 * BLOCK);
        !ctx.quit.get()
    });
    if let Some(b) = &mut bar { b.clear(ctx); }
    match did {
        Ok(true) => {
            term::println_fmt(ctx, format_args!("GodspeedOS {} starts next: `reboot now`", new.as_str()));
            term::println(ctx, BACK);
            Ok(())
        }
        Ok(false) | Err(gs::Error::Cancelled) => { term::println(ctx, "os: stopped. The one that is running stays, and starts"); Ok(()) }
        Err(e) => refused(ctx, &fs, e),
    }
}

/// `want` is a whole version, or its release when only one of the two has it.
#[inline(never)]
fn choose(ctx: &ShellCtx, want: &str) -> Result<(), ShellError> {
    let has = on_mine(ctx).ok_or(ShellError::Unknown)?;
    let is = |v: &&gs::fs::SystemVersion| v.as_str() == want || v.as_str().split('+').next() == Some(want);
    let mut found = has.iter().flatten().filter(is);
    let v = match (found.next(), found.next()) {
        (Some(v), None) => v,
        (Some(_), Some(_)) => { term::println_fmt(ctx, format_args!("os: both are {} - give the whole version, as `os` shows it", want)); return Err(ShellError::Unknown); }
        _ => { term::println_fmt(ctx, format_args!("os: the drive in use does not have {} - `os` shows what it has", want)); return Err(ShellError::Unknown); }
    };
    drain_stale_fs_replies(ctx);
    let mut fs = ctx.fs();
    match fs.use_system(v.as_str()) {
        Ok(()) => { term::println_fmt(ctx, format_args!("GodspeedOS {} starts next: `reboot now`", v.as_str())); Ok(()) }
        Err(e) => {
            let why = fs.reason();
            term::println_fmt(ctx, format_args!("os: nothing was changed: {}", if why.is_empty() { e.as_str() } else { why }));
            Err(ShellError::Unknown)
        }
    }
}

#[inline(never)]
fn install(ctx: &ShellCtx, chosen: Chosen, label: &str, force: bool, yes: bool) -> Result<(), ShellError> {
    let name = chosen.called.as_str();
    let no = |why: core::fmt::Arguments| { term::println_fmt(ctx, format_args!("os: {}", why)); Err(ShellError::Unknown) };
    if !label_ok(ctx, label) { return Err(ShellError::Unknown); }
    // Everything that can be known is asked before anything is erased.
    if (0..4).any(|f| ctx.boot_file_size(f).unwrap_or(0) == 0) {
        return no(format_args!("this machine was not started in a way that hands over the system, so it cannot be put on a drive from here"));
    }
    let erase = match chosen.disk.holds {
        DiskHolds::InUse | DiskHolds::Ours | DiskHolds::Marked | DiskHolds::Next => false,
        DiskHolds::Nothing => true,
        DiskHolds::Unread => return no(format_args!("{} could not be read", name)),
        _ if force => true,
        _ => {
            term::println_fmt(ctx, format_args!("os: REFUSED - {} holds {}, and nothing was done", name, disk_format(&chosen.disk)));
            term::println_fmt(ctx, format_args!("  To erase it and put GodspeedOS there: os install on {} force", name));
            return Err(ShellError::Unknown);
        }
    };
    if chosen.disk.sectors < SMALLEST {
        return no(format_args!("{} has {} MiB, and the system and its files need {}", name, chosen.disk.sectors / 2048, SMALLEST / 2048));
    }
    if !erase {
        let mut fs = ctx.fs();
        if let Ok([Some(v), _]) = fs.systems_on(chosen.at as u8) { return no(format_args!("{} has GodspeedOS {} on it already", name, v.as_str())); }
        if matches!(fs.parts(chosen.at as u8), Ok(p) if p[0].is_none()) {
            term::println_fmt(ctx, format_args!("os: {} was formatted before drives had a partition table, so it has no room for the system, and nothing was done", name));
            term::println_fmt(ctx, format_args!("  Copy off it what you want to keep. Then `drives flash {}`, which erases it, and this again", name));
            return Err(ShellError::Unknown);
        }
    }
    if !erase && !label.is_empty() && label != super::disk_label(&chosen.disk) {
        return no(format_args!("{} has files already, and its label is changed by `drives set label {} for {}`", name, label, name));
    }
    drives_what(ctx, &chosen, if erase { "GSFS with GodspeedOS" } else { "the same files, and GodspeedOS" });
    let sure = if erase { confirm(ctx, yes, format_args!("This ERASES everything on it, and a PC can then start from it. Continue? [y/N] ")) }
        else { confirm(ctx, yes, format_args!("The files stay. 512 MiB at the end of the drive becomes the system's. Continue? [y/N] ")) };
    if !sure { term::println(ctx, "os: aborted"); return Err(ShellError::Unknown); }

    if erase {
        drives_format(ctx, &chosen, label, force)?;
        term::println_fmt(ctx, format_args!("{} is formatted as GSFS", name));
    }
    // A system that starts from it needs a drive in use. One that is in use already stays so: installing moves nobody's settings.
    if ctx.quit.get() { return Ok(()); }
    let disks = disks_here(ctx).ok_or(ShellError::Unknown)?;
    let other = match disks.in_use() { None => { drives_use(ctx, name)?; None } Some(i) => Some(i).filter(|i| *i != chosen.at) };

    use core::fmt::Write as _;
    let mut path = FixedStr::<8>::new();
    let _ = write!(path, "{}:", chosen.at);
    let mut bar: Option<Bar> = None;
    drain_stale_fs_replies(ctx);
    let mut fs = ctx.fs();
    let did = fs.install_system(path.as_str().as_bytes(), THIS, |done, of| {
        bar.get_or_insert_with(|| Bar::new(ctx, "writing", of as u64 * BLOCK)).at(ctx, done as u64 * BLOCK);
        !ctx.quit.get()
    });
    if let Some(b) = &mut bar { b.clear(ctx); }
    match did {
        Ok(true) => {
            term::println_fmt(ctx, format_args!("GodspeedOS {} is on {}. Set the PC to start from that drive", THIS, name));
            if let Some(i) = other {
                let was = disks.called(i);
                term::println_fmt(ctx, format_args!("  {} is still the drive in use here: its settings and packages were not copied", was.as_str()));
            }
            Ok(())
        }
        Ok(false) | Err(gs::Error::Cancelled) => {
            term::println_fmt(ctx, format_args!("os: stopped. {} has its files and does not start a PC; the same command begins again", name));
            Ok(())
        }
        Err(e) => {
            // `fs` says why in words, when it is a refusal of its own.
            let why = fs.reason();
            no(format_args!("GodspeedOS was not put on {}: {}", name, if why.is_empty() { e.as_str() } else { why }))
        }
    }
}
