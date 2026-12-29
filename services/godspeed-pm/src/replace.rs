// SPDX-License-Identifier: Apache-2.0
//! `replace <service> <file>`: the first half of the shell's `restart <service> with <file>.gsp`, on a development
//! image only (CLAUDE.md 14.1, backlog/fixed/149). It unpacks the file where the supervisor reads a replacement, and then
//! checks what it wrote with the check the supervisor runs again before it stops anything (`check::built_in`, but for
//! the image's own contract, which only the supervisor holds).

use godspeed::{self as gs, ServiceContext};
use godspeed_package::gsp::PATH_MAX;

use crate::check::{self, BUILT_IN};
use crate::source::{GspSource, Source};
use crate::{cell, Rows};

/// The names it is unpacked under, beside how a package file spells them.
const DOCS: [(&str, usize); 3] = [
    ("manifest.toml", check::MANIFEST_MAX), ("manifest.sig", check::MSIG_MAX), (godspeed_package::CONTRACT_FILE, check::BUILT_IN_CONTRACT_MAX),
];

#[inline(never)]
pub fn unpack(ctx: &ServiceContext, r: &mut Rows, service: &str, file: &str) {
    let Some(arch) = crate::packages::this_arch() else {
        return r.fail("arch", env!("GODSPEED_PM_TARGET"), "no package architecture is named for this machine's target");
    };
    let mut src = match GspSource::open(ctx, file) {
        Ok(s) => s,
        Err(e) => return r.fail("file", file, e.text()),
    };
    // The one release in it: `packages/built-in/<service>/<version>/`.
    let (mut dir, mut dl) = ([0u8; PATH_MAX], 0usize);
    src.each_path(&mut |p, _| if let Some(d) = p.strip_suffix("manifest.toml") {
        if d.len() <= dir.len() { dir[..d.len()].copy_from_slice(d.as_bytes()); dl = d.len(); }
    });
    let dir = core::str::from_utf8(&dir[..dl]).unwrap_or("");
    let holds = dir.strip_prefix("packages/").and_then(|d| d.rsplit_once('/')).and_then(|(d, _)| d.rsplit_once('/')).map_or("", |(d, _)| d);
    if holds.split_once('/') != Some((BUILT_IN, service)) {
        return r.fail("file", file, cell(format_args!("it holds {}, not a build of the built-in {}",
            if holds.is_empty() { "no release" } else { holds }, service)).as_str());
    }
    let mut fs = gs::fs::Fs::new(ctx);
    let bad = |r: &mut Rows, what: &str, e: gs::Error| r.fail("disk", what, cell(format_args!("could not be written: {:?}", e)).as_str());
    let folder = check::replace_path(service, "");
    if let Err(e) = fs.create_dir_all(folder.as_str().trim_end_matches('/')) { return bad(r, folder.as_str(), e); }
    let mut buf = [0u8; check::BUILT_IN_CONTRACT_MAX];
    for (name, max) in DOCS {
        let mut n = 0usize;
        let got = src.get(cell(format_args!("{}{}", dir, name)).as_str(), &mut |b: &[u8]| {
            if n + b.len() > max { return false; }
            buf[n..n + b.len()].copy_from_slice(b);
            n += b.len();
            true
        });
        if !got.is_ok_and(|h| h.status == 200) { return r.fail("file", file, cell(format_args!("it holds no readable {}", name)).as_str()); }
        let to = check::replace_path(service, name);
        if let Err(e) = fs.write(to.as_str(), &buf[..n]) { return bad(r, to.as_str(), e); }
    }
    // The binary, a chunk at a time. Its size and digest are the check's to judge, over what reached the disk.
    let to = check::replace_path(service, "image.elf");
    let _ = fs.delete(to.as_str());
    let mark = match fs.mark() { Ok(m) => m, Err(e) => return bad(r, to.as_str(), e) };
    let (mut off, mut size) = (0u64, 0u64);
    let (mut made, mut wrote) = (Ok(()), Ok(()));
    let got = src.get_sized(cell(format_args!("{}{}", dir, arch.artifact_file())).as_str(), &mut |h| {
        size = h.length.unwrap_or(0);
        if h.status == 200 { made = gs::fs::Fs::new(ctx).create_sized(to.as_str(), size); }
        made.is_ok()
    }, &mut |b: &[u8]| {
        wrote = fs.write_at(to.as_str(), off, b);
        off += b.len() as u64;
        wrote.is_ok()
    });
    if let Err(e) = made.and(wrote) { return bad(r, to.as_str(), e); }
    match got {
        Ok(h) if h.status == 200 && off == size => {}
        Ok(h) if h.status == 404 => return r.fail("arch", arch.as_str(), "the file has no build for this machine"),
        _ => return r.fail("file", file, "it could not be read to the end - copy it again"),
    }
    if let Err(e) = fs.settle(mark) { return bad(r, to.as_str(), e); }
    r.row("service", service, "unpacked - the supervisor checks it and restarts the service");
}
