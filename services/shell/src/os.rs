// SPDX-License-Identifier: Apache-2.0
//! `os` and `os install on <drive> [as <label>] [force] [yes]`: which drives have the system on them, and putting it on one (`utilities/74_os.md`).
//! `fs` writes it (`services/fs/src/install.rs`), from what the machine was started from; this says which drive, and asks first.

use super::generate::Bar;
use super::{confirm, disk_format, disks_here, drain_stale_fs_replies, drive_to_change, drives_format, drives_use, drives_what, gs, label_ok, term, Chosen,
            FixedStr, ShellCtx, ShellError, Table, ARCH};
use gs::fs::DiskHolds;

const USAGE: &str = "usage: os | os install on <drive> [as <label>] [force] [yes]    `drives` lists the drives";
/// What the menu of a drive calls this system: the release, and the commit it was built from.
const THIS: &str = concat!(env!("CARGO_PKG_VERSION"), "+", env!("GODSPEED_GIT_SHA"));
/// The smallest drive that holds files and the system, in sectors: 1026 MiB.
const SMALLEST: u64 = 1026 * 2048;
const BLOCK: u64 = 512;

pub(super) fn cmd(ctx: &ShellCtx, words: &[&str]) -> Result<(), ShellError> {
    if words.is_empty() { return list(ctx); }
    // `force` and `yes` may stand anywhere after the drive, and can be no label.
    let has = |w: &str| words.iter().any(|a| *a == w);
    let mut kept = [""; super::MAX_ARGS];
    let mut n = 0;
    for w in words.iter().filter(|w| !matches!(**w, "force" | "yes")) { kept[n] = w; n += 1; }
    let (sel, label) = match kept[..n] {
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
    let mut t = Table::new(&["drive", "version", "label"]);
    for (i, d) in disks.there() {
        drain_stale_fs_replies(ctx);
        // One that cannot be read is said by `drives`.
        if let Ok(Some(v)) = ctx.fs().system_on(i as u8) {
            let row = [t.intern(disks.called(i).as_str().as_bytes()), t.intern(v.as_str().as_bytes()), t.intern(super::or_dash(super::disk_label(d)).as_bytes())];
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
        if let Ok(Some(v)) = ctx.fs().system_on(i as u8) {
            if !any { term::println(ctx, "DRIVE  VERSION                           LABEL"); }
            any = true;
            term::println_fmt(ctx, format_args!("{:<5}  {:<32}  {}", disks.called(i).as_str(), v.as_str(), super::or_dash(super::disk_label(d))));
        }
    }
    if !any { term::println(ctx, "no drive has GodspeedOS on it - `os install on <drive>` puts it on one"); }
    Ok(())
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
        if let Ok(Some(v)) = fs.system_on(chosen.at as u8) { return no(format_args!("{} has GodspeedOS {} on it already", name, v.as_str())); }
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
