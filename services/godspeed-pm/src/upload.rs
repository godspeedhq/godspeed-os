// SPDX-License-Identifier: Apache-2.0
//! `upload <file> to <link>`: one file from this machine's disk, sent to a web server (`utilities/67_upload.md`,
//! `backlog/fixed/140`).
//!
//! **In this program, beside `download`, for the reason `download` is:** it needs exactly what the package manager
//! already holds - `fs` for the file, `net-stack` for the connection, TLS and the roots for an `https://` link, the
//! clock a certificate is checked against - and adds no authority.
//!
//! - The file is sent as the body of one `PUT` (the default) or `POST`, read from `fs` in pieces as the connection
//!   takes them (`conn::Http::post`): never held whole, so a file of any size is sent in the same memory.
//! - `https://` is checked as `download` checks it; `http://` is sent and the answer says nothing checked it.
//! - A redirect is NOT followed: a body sent to one place and then again to another is two uploads. It is
//!   reported, with where the server pointed.
//! - Success is the server saying so, a 2xx. Anything else is its status, said.
//! - No resume: HTTP has no common way to continue an upload; it starts again from the beginning.

use core::cell::Cell;

use godspeed::{self as gs, ServiceContext};

use crate::config;
use crate::conn::{open, Http};
use crate::download::Setup;
use crate::{cell, Rows};

/// Send `src`, an absolute path the shell resolved, to `typed` with `method` (`PUT` or `POST`).
#[inline(never)]
pub fn run(ctx: &ServiceContext, r: &mut Rows, src: &str, typed: &str, method: &str, setup: &Setup<'_>) {
    let mut fs = gs::fs::Fs::new(ctx);
    let size = match fs.stat(src) {
        Ok(s) if s.is_dir => return r.fail("file", src, "is a folder - name a file"),
        Ok(s) => s.size,
        Err(gs::Error::NotFound) => return r.fail("file", src, "does not exist"),
        Err(e) => return r.fail("file", src, cell(format_args!("could not be read: {:?}", e)).as_str()),
    };
    // `/a/b` and `disc:b` are both sent as `b`.
    let name = src.rsplit_once('/').or_else(|| src.split_once(':')).map_or(src, |(_, name)| name);
    let (u, tls) = match config::link(typed) {
        Ok(x) => x,
        Err(why) => return r.fail("link", typed, why),
    };
    if tls && setup.now.is_none() {
        return r.fail("clock", "not set", "a certificate's dates cannot be checked - `date sync` first");
    }

    // THE BODY, read as it is taken: `fill` is handed the connection's piece (4 KiB) and fills it from a staging
    // buffer of one IO_CHUNK, refilled by ONE `read_at` of a whole chunk at a chunk-aligned offset. Filling the
    // piece straight from `read_at` took two reads per piece, all but the first unaligned, and ran a 9.5 MiB file
    // at 404 KiB/s over a cable that carries 1.7 MiB/s (the 2026-12-22 card). A read that fails, or a file that
    // ends early, stops the upload where it is (`fill` returning 0) and is said below rather than sent short.
    let read_err: Cell<Option<gs::Error>> = Cell::new(None);
    let short = Cell::new(false);
    let off = Cell::new(0u64); // bytes handed to the connection
    let mut rfs = gs::fs::Fs::new(ctx);
    let mut stage = [0u8; gs::fs::IO_CHUNK];
    let mut stage_len = 0usize;
    let mut stage_pos = 0usize;
    let mut next_read = 0u64; // where the next chunk starts: always a multiple of IO_CHUNK
    // How long the disk took, said on the card beside the whole: the 2026-12-22 cards ran 404-459 KiB/s on a cable
    // that carries 1.7 MiB/s, and this is what says whether the file or the connection is the bound.
    let disk_ms = Cell::new(0u64);
    let disk_reads = Cell::new(0u64);
    let mut fill = |piece: &mut [u8]| -> usize {
        let mut n = 0usize;
        while n < piece.len() {
            if stage_pos == stage_len {
                let r0 = gs::driver::wait::counter_ms(ctx);
                let got = rfs.read_at(src, next_read, &mut stage);
                disk_ms.set(disk_ms.get() + gs::driver::wait::counter_ms(ctx).saturating_sub(r0));
                disk_reads.set(disk_reads.get() + 1);
                match got {
                    Ok(0) => { short.set(true); break; }
                    Ok(k) => { stage_len = k; stage_pos = 0; next_read += k as u64; }
                    Err(e) => { read_err.set(Some(e)); return 0; }
                }
            }
            let k = (stage_len - stage_pos).min(piece.len() - n);
            piece[n..n + k].copy_from_slice(&stage[stage_pos..stage_pos + k]);
            stage_pos += k;
            n += k;
            off.set(off.get() + k as u64);
        }
        if short.get() { 0 } else { n }
    };
    let began = gs::driver::wait::counter_ms(ctx);
    let t0 = gs::task::uptime_secs(ctx);
    let sent = Cell::new(0u64);
    let shown_step = Cell::new(u64::MAX);
    let shown_secs = Cell::new(-1i64);
    let mut on_sent = |k: u64| {
        let got = sent.get() + k;
        sent.set(got);
        let step = got * 28 / size.max(1);
        let secs = gs::task::uptime_secs(ctx) - t0;
        if step != shown_step.get() || secs != shown_secs.get() || got == size {
            shown_step.set(step);
            shown_secs.set(secs);
            let ms = gs::driver::wait::counter_ms(ctx).saturating_sub(began);
            crate::progress(ctx, format_args!("  uploading {}  [{}]  {}%  {}  {}  {}{}", name,
                crate::packages::bar(step as usize, 28).as_str(), got * 100 / size.max(1),
                crate::packages::of_text(got, size).as_str(),
                crate::packages::rate_text(got, ms).as_str(),
                crate::packages::time_text(secs, got, size).as_str(),
                if got == size { "" } else { "   [q] quit" }));
        }
    };
    let link: Cell<Option<gs::net::Link>> = Cell::new(None);
    let res = open(ctx, &u, tls, setup, &mut |s: &mut dyn Http| {
        link.set(s.link());
        s.post(method, u.base, size, &mut fill, &mut on_sent)
    }).and_then(|x| x);
    let ms = gs::driver::wait::counter_ms(ctx).saturating_sub(began).max(1);

    let head = match res {
        Ok(Some(h)) => h,
        Ok(None) => {
            let why = if let Some(e) = read_err.get() {
                cell(format_args!("could not be read at byte {}: {:?} - the upload stopped there", off.get(), e))
            } else {
                cell(format_args!("ended at byte {} of the {} it had when the upload began - the upload stopped there",
                    off.get(), size))
            };
            return r.fail("file", src, why.as_str());
        }
        Err(f) => {
            let (item, why) = crate::failure(&f, setup.folder, setup.clock_word);
            return r.fail(item, u.host, cell(format_args!("{} - after {} of {} bytes", why.as_str(), sent.get(), size)).as_str());
        }
    };
    match head.status {
        200..=299 => {}
        301 | 302 | 303 | 307 | 308 => {
            let to = head.location.get().unwrap_or("nowhere it said");
            return r.fail("http", typed, cell(format_args!(
                "the server answered HTTP {}, pointing at {} - not followed, since that would send the file twice; \
                 upload to that link yourself", head.status, to)).as_str());
        }
        other => return r.fail("http", typed, cell(format_args!(
            "the server answered HTTP {} - it did not take the file", other)).as_str()),
    }

    r.columns(&["key", "value", "note"]);
    r.row("sent", src, crate::packages::size_text(size).as_str());
    r.row("to", typed, cell(format_args!("as {}", method)).as_str());
    crate::conn::via_row(r, link.get());
    if tls {
        r.row("checked", "https", "TLS 1.3; the server's certificate chain reaches a trusted root and names it");
    } else {
        r.row("checked", "NOT checked", "plain http: anyone between here and the server could read or change it");
    }
    r.row("answer", cell(format_args!("HTTP {}", head.status)).as_str(), "the server took it");
    if began != 0 {
        r.row("speed", crate::packages::rate_text(sent.get(), ms).as_str(),
              cell(format_args!("{} bytes in {}, the connection included", sent.get(),
                crate::packages::duration_text(ms / 1000).as_str())).as_str());
    }
    if began != 0 {
        r.row("disk", cell(format_args!("{} ms", disk_ms.get())).as_str(),
              cell(format_args!("reading the file, {} reads of up to {} bytes, of the {} ms in all", disk_reads.get(),
                gs::fs::IO_CHUNK, ms)).as_str());
    }
    r.note(format_args!("{}", if tls { "uploaded and checked" } else { "uploaded over plain http - not checked" }));
}
