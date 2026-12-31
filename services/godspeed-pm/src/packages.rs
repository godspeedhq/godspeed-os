// SPDX-License-Identifier: Apache-2.0
//! Packages: search, inspect, fetch, list, verify and remove (`docs/developer-services-design.md` 10.1).
//!
//! **Fetched is not installed.** A fetched package is verified and kept under `/system/packages/` (10.5): its
//! signed manifest, its signature, its service contract and this machine's binary, each checked against what
//! the manifest names. This machine cannot start a program from disk yet (the supervisor runs only the images
//! built into it; 9.2), so nothing here runs one, and every answer says so rather than calling it installed.
//!
//! **Every answer is verified first.** Search reads the verified snapshot; info reads an index the snapshot
//! names by digest, and the chosen release's manifest, signature and contract; fetch reads all of that and
//! the binary (`chain.rs`, `godspeed_package`). A file that does not match is never kept. `verify` checks a
//! fetched copy again from what is on disk, without the network.
//!
//! **A command's rows are written after its last request**, so when the server closes a kept-alive
//! connection part way (`Fail::Closed`) the command runs again on a fresh one without saying anything twice.

use core::fmt::Write as _;

use godspeed::{self as gs, ServiceContext};
use godspeed_package::{trust::KeyStatus, Arch, ArtifactVerifier, ManifestSignature, PackageName, PublicKey, Release, Version};

use crate::chain::{self, Docs, Path, Why};
use crate::config;
use crate::https::{self, Fail};
use crate::source::{GspSource, Recorder, Source};
use crate::meta::{self, Artifacts, Releases};
use crate::toml_lines::{lines, Line, Val};
use crate::{cell, Cell, Roots, Rows, C};

/// Where fetched packages live: one folder per publisher, package and version (10.5).
pub const DIR: &str = "/system/packages/";
// Sized to what each holds, as `chain.rs`'s are: `godspeed/hello`'s manifest is 821 bytes and its contract
// 439, and an index grows by about 200 bytes a release.
const INDEX_MAX: usize = 8 * 1024;
const MANIFEST_MAX: usize = 4 * 1024;
const CONTRACT_MAX: usize = 4 * 1024;
// The sizes of the documents a fetched copy keeps are `check.rs`'s, which reads them back.
use crate::check::{self, MSIG_MAX, ORIGIN_MAX};
/// How many times a command is tried on a fresh connection when the server closed the last one part way.
const ATTEMPTS: u32 = 3;
/// The most fetched versions of ONE package that are read, and the most packages of one publisher. More are said, not dropped in silence.
pub const MAX_FETCHED: usize = 32;
/// The most packages `list updates` asks the registries about.
pub const MAX_PACKAGES: usize = 64;
/// How a command that did not read them all ends its note.
const MORE: &str = "; more are fetched than were read - `godspeed cleanup` deletes the unused";

/// The GodspeedOS release this machine runs, as the workspace says (`build.rs`).
pub const OS_RELEASE: &str = env!("GODSPEED_OS_RELEASE");

/// This machine's architecture, as package manifests name it: the one whose name begins the target triple
/// this program was built for (`build.rs`).
pub fn this_arch() -> Option<Arch> {
    Arch::ALL.into_iter().find(|a| env!("GODSPEED_PM_TARGET").starts_with(a.as_str()))
}

/// Everything a registry command needs before it connects.
pub struct Ready<'c> {
    pub reg: config::Registry<'c>,
    pub url: config::Url<'c>,
    pub now: u64,
    pub timeout: u32,
    pub max_bytes: u64,
}

/// `publisher/name` and an optional `@version`.
fn spec(s: &str) -> Result<(PackageName<'_>, Option<Version>), &'static str> {
    let (n, v) = match s.split_once('@') {
        Some((n, v)) => (n, Some(v)),
        None => (s, None),
    };
    let name = PackageName::parse(n).map_err(|_| "a package is publisher/name, as in godspeed/hello")?;
    let version = match v {
        Some(v) => Some(v.parse::<Version>().map_err(|_| "a version is MAJOR.MINOR.PATCH, as in godspeed/hello@0.1.0")?),
        None => None,
    };
    Ok((name, version))
}

/// Run `f` on a session to the registry `ready` names, again on a fresh one when the server closed the last
/// part way, and turn what went wrong into a row.
fn on_registry(ctx: &ServiceContext, r: &mut Rows, ready: &Ready<'_>, roots: &Roots,
               mut f: impl FnMut(&mut dyn Source, &mut Rows) -> Result<(), Why>) {
    let mut list: [&[u8]; crate::MAX_ROOTS] = [&[]; crate::MAX_ROOTS];
    for i in 0..roots.count { list[i] = &roots.store[i][..roots.lens[i]]; }
    let mut attempt = 0u32;
    loop {
        attempt += 1;
        let result = if config::plain(ready.reg.url) {
            let mut p = crate::source::Plain { ctx, host: ready.url.host, port: ready.url.port, timeout: ready.timeout };
            Ok(f(&mut p, r))
        } else {
            https::session(ctx, ready.url.host, ready.url.port, https::Known::Name { roots: &list[..roots.count], now: ready.now }, ready.timeout, |s| f(s, r))
        };
        let why = match result {
            Ok(Ok(())) => return,
            Ok(Err(why)) => why,
            Err(fail) => Why::Net(fail),
        };
        if matches!(why, Why::Net(Fail::Closed)) && attempt < ATTEMPTS {
            continue;
        }
        let (item, text) = why_text(&why, &ready.reg);
        return r.fail(item, ready.url.host, text.as_str());
    }
}

fn why_text(why: &Why, reg: &config::Registry<'_>) -> (&'static str, Cell) {
    match why {
        Why::Net(f) => crate::failure(f, config::DEFAULT_ROOTS, "the clock"),
        Why::Missing { path, status } => ("registry", cell(format_args!("{} answered HTTP {}", path.as_str(), status))),
        Why::TooLarge(what) => ("registry", cell(format_args!("{} is larger than this machine reads", what))),
        Why::NotText(what) => ("registry", cell(format_args!("{} is not text", what))),
        Why::Trust { what, err } => ("trust", cell(format_args!("{}: {} - nothing was kept", what, err))),
        Why::PinMismatch => ("trust", cell(format_args!(
            "the registry's root 1 is not the root {} pins ({}) - nothing from it is trusted", reg.name, reg.pin))),
        Why::PinChanged => ("trust", cell(format_args!(
            "the pin for {} changed since this machine first reached it: `godspeed trust reset {}` to trust the new one",
            reg.name, reg.name))),
        Why::Store(e) => ("trust", cell(format_args!("this machine's record of the registry: {:?}", e))),
    }
}

/// The chain's versions, for a row.
fn chain_row(r: &mut Rows, v: &chain::Verified<'_>) {
    r.row("verified", cell(format_args!("root {}, timestamp {}, snapshot {}, namespaces {}",
        v.root.header.version, v.timestamp.header.version, v.snapshot.version, v.namespaces.header.version)).as_str(),
        if v.first_contact { "first contact: root 1 matched the pin" } else { "against the root this machine already trusts" });
}

/// The chain, as the status note the shell prints under the answer: what was verified, in order, and whether
/// this was first contact. `prefix` comes first (a count), `tail` names what was checked after the chain.
fn chain_note(r: &mut Rows, v: &chain::Verified<'_>, prefix: &str) {
    chain_note_through(r, v, prefix, "");
}

fn chain_note_through(r: &mut Rows, v: &chain::Verified<'_>, prefix: &str, tail: &str) {
    // `kept` when the snapshot the timestamp names is the one already on this machine's disk: not downloaded again.
    r.note(format_args!("{}verified: root {} -> timestamp {} -> snapshot {}{} -> namespaces {}{} ({})", prefix,
        v.root.header.version, v.timestamp.header.version, v.snapshot.version, if v.snapshot.fetched { "" } else { " (kept)" },
        v.namespaces.header.version, tail,
        if v.offline { "checked offline, from the file, as of its own day" }
        else if v.first_contact { "first contact: root 1 matched the pin" } else { "against the root this machine already trusts" }));
}

/// A key as people read it: `ed25519:` and the first and last eight hex digits. `godspeed trust` shows keys whole.
fn short_key(k: &PublicKey) -> Cell {
    let full = cell(format_args!("{}", k));
    let t = full.as_str();
    if t.len() > 30 { cell(format_args!("{}...{}", &t[..16], &t[t.len() - 6..])) } else { full }
}

/// At most `n` characters of `s`, on a character boundary, with `...` when it was cut.
fn clip(s: &str, n: usize) -> Cell {
    if s.chars().count() <= n { return cell(format_args!("{}", s)); }
    let end = s.char_indices().nth(n.saturating_sub(3)).map(|(i, _)| i).unwrap_or(s.len());
    cell(format_args!("{}...", &s[..end]))
}

/// One page of a listing: the packages it describes (latest version, description), two requests each, and an
/// answer holds `REC_MAX_ROWS` rows. The next page is `from` the end of this one, and the note says the command.
pub const PAGE: usize = 40;

/// A listing's page across every registry searched (backlog/fixed/115): each registry's matches follow the last's, and
/// `from` counts through all of them. `registries` is how many are searched; with more than one, each row says
/// which it came from, and the caller writes the note.
pub struct Page<'w> {
    pub word: Option<&'w str>,
    pub from: usize,
    pub registries: usize,
    /// Matches counted, and rows given, by the registries listed so far.
    pub total: usize,
    pub shown: usize,
}

impl Page<'_> {
    /// The count, and the next page's command, for the note.
    pub fn count(&self) -> Cell {
        let (from, np, total) = (self.from, self.shown, self.total);
        let next = from + np;
        if total == 0 {
            cell(format_args!("0 packages  -  "))
        } else if np == 0 {
            cell(format_args!("{} package{}, none from {}  -  ", total, if total == 1 { "" } else { "s" }, from))
        } else if next < total || from > 0 {
            let more = if next < total {
                let cmd = match self.word {
                    Some(w) => cell(format_args!("godspeed search {} from {}", w, next)),
                    None => cell(format_args!("godspeed list available from {}", next)),
                };
                cell(format_args!("; next: `{}`", cmd.as_str()))
            } else { cell(format_args!("")) };
            cell(format_args!("{} packages, {} to {} here{}  -  ", total, from + 1, next, more.as_str()))
        } else {
            cell(format_args!("{} package{}  -  ", total, if total == 1 { "" } else { "s" }))
        }
    }

    /// The columns: a fourth, `registry`, when more than one is searched.
    pub fn columns(&self, r: &mut Rows) {
        if self.registries > 1 {
            r.columns(&["package", "latest", "description", "registry"]);
        } else {
            r.columns(&["package", "latest", "description"]);
        }
    }
}

/// Whether the registry `ready` names publishes `which` (`publisher/name`, any `@version` aside): its chain
/// verified, and its snapshot asked. What finds the one registry a package is fetched from when several are
/// searched (backlog/fixed/115). `None` after a row saying why it could not be asked.
#[inline(never)]
pub fn lists(ctx: &ServiceContext, r: &mut Rows, ready: &Ready<'_>, roots: &Roots, which: &str) -> Option<bool> {
    let (name, _) = match spec(which) {
        Ok(x) => x,
        Err(why) => {
            r.fail("package", which, why);
            return None;
        }
    };
    let full = cell(format_args!("{}", name));
    let mut docs = Docs::new();
    let mut found = None;
    crate::progress(ctx, format_args!("asking {} for {}", ready.reg.name, full.as_str()));
    on_registry(ctx, r, ready, roots, |s, _| {
        let mut iso = [0u8; 20];
        let v = chain::verify(ctx, s, ready.url.base, &ready.reg, chain::iso(ready.now, &mut iso), &mut docs)?;
        found = Some(chain::index_of(ctx, &v, full.as_str())?.is_some());
        Ok(())
    });
    found
}

/// `godspeed search <word>`: the packages the verified snapshot lists whose name holds `word`; with no word
/// (`godspeed list available`), every one. A page of [`PAGE`] at a time, starting `from` that many matches in,
/// counted through every registry searched ([`Page`]). Columns `package latest description`, and `registry`
/// when there are several; the caller sets them. The names come from the snapshot kept on disk, read a line at a time,
/// so the registry's size is the disk's business, not the stack's; the latest version and the description are
/// each listed package's own index and manifest, by the digests the verified snapshot and index name; `fetch`
/// also checks the publisher's signature. The count, the next page and the chain are the status note.
#[inline(never)]
pub fn search(ctx: &ServiceContext, r: &mut Rows, ready: &Ready<'_>, roots: &Roots, page: &mut Page<'_>) {
    let mut docs = Docs::new();
    let base = ready.url.base;
    let word = page.word;
    // Where this registry's matches start in the whole listing, and how many rows are left on the page.
    let (before, room) = (page.total, PAGE - page.shown.min(PAGE));
    on_registry(ctx, r, ready, roots, |s, r| {
        let mut iso = [0u8; 20];
        let v = chain::verify(ctx, s, base, &ready.reg, chain::iso(ready.now, &mut iso), &mut docs)?;
        // This page's names and index digests, from the disk; every match counted, for the note.
        let mut names = [[0u8; 128]; PAGE];
        let mut lens = [0usize; PAGE];
        let mut digests = [godspeed_package::Sha256Digest([0; 32]); PAGE];
        let (mut np, mut total) = (0usize, 0usize);
        chain::each_index(ctx, &v.snapshot, &mut |name, d| {
            if word.is_some_and(|w| !name.contains(w)) { return true; }
            if before + total >= page.from && np < room && name.len() <= 128 {
                names[np][..name.len()].copy_from_slice(name.as_bytes());
                lens[np] = name.len();
                digests[np] = *d;
                np += 1;
            }
            total += 1;
            true
        })?;
        // Every request first, then the rows (a retried command must not say anything twice).
        let mut found: [(Option<Version>, Cell); PAGE] = core::array::from_fn(|_| (None, Cell::new()));
        let mut ibuf = [0u8; INDEX_MAX];
        let mut mbuf = [0u8; MANIFEST_MAX];
        for k in 0..np {
            let name = core::str::from_utf8(&names[k][..lens[k]]).unwrap_or("");
            let (mut latest, mut desc) = (None, Cell::new());
            if let Ok(pn) = PackageName::parse(name) {
                if let Some(text) = index_by_digest(s, base, &pn, &digests[k], &mut ibuf)? {
                    let mut rels = Releases::new();
                    if let Ok(idx) = meta::index(text, &mut rels) {
                        if let Some(rel) = idx.releases.iter().max_by_key(|rel| rel.version).copied() {
                            latest = Some(rel.version);
                            let mut p = registry_dir(&pn, rel.version);
                            p.push("manifest.toml");
                            let ml = chain::required(s, base, p.as_str(), &mut mbuf, "a manifest")?;
                            if godspeed_package::Sha256Digest::of(&mbuf[..ml]) == rel.manifest {
                                let mut arts = Artifacts::new();
                                if let Ok(m) = meta::manifest(chain::text(&mbuf[..ml], "a manifest")?, &mut arts) {
                                    desc = clip(m.manifest.description.unwrap_or(""), 60);
                                }
                            } else {
                                desc = cell(format_args!("(its manifest is not the one its index names)"));
                            }
                        }
                    }
                }
            }
            found[k] = (latest, desc);
        }
        for k in 0..np {
            let name = core::str::from_utf8(&names[k][..lens[k]]).unwrap_or("");
            let (latest, desc) = &found[k];
            let lt = match latest { Some(l) => cell(format_args!("{}", l)), None => cell(format_args!("-")) };
            r.entry(&[C::S(name), C::S(lt.as_str()), C::S(desc.as_str()), C::S(ready.reg.name)]);
        }
        // Counted only now, with nothing left to fail: a retried session must not count twice.
        page.total += total;
        page.shown += np;
        if page.registries == 1 {
            let count = page.count();
            chain_note(r, &v, count.as_str());
        }
        Ok(())
    });
}

/// The package's index, verified against the snapshot kept on disk, or `None` if the registry has never published it.
fn index_text<'b>(ctx: &ServiceContext, s: &mut dyn Source, base: &str, v: &chain::Verified<'_>,
                  name: &PackageName<'_>, buf: &'b mut [u8; INDEX_MAX]) -> Result<Option<&'b str>, Why> {
    let full = cell(format_args!("{}", name));
    match chain::index_of(ctx, v, full.as_str())? {
        None => Ok(None),
        Some(d) => index_by_digest(s, base, name, &d, buf),
    }
}

/// The package's index, which must be exactly the bytes `listed` names.
fn index_by_digest<'b>(s: &mut dyn Source, base: &str, name: &PackageName<'_>,
                       listed: &godspeed_package::Sha256Digest, buf: &'b mut [u8; INDEX_MAX]) -> Result<Option<&'b str>, Why> {
    let mut rel = Path::new();
    rel.push("index/").push(name.publisher()).push("/").push(name.name()).push(".toml");
    let len = chain::required(s, base, rel.as_str(), buf, "the package index")?;
    let text = chain::text(&buf[..len], "the package index")?;
    godspeed_package::trust::verify_index_digest(listed, text)
        .map_err(|err| Why::Trust { what: "the package index", err })?;
    Ok(Some(text))
}

/// The release `wanted`, or the latest. `None` after a row naming the versions that are published.
fn release_of<'i>(idx: &godspeed_package::PackageIndex<'i>, wanted: Option<Version>, r: &mut Rows) -> Option<Release<'i>> {
    match wanted {
        Some(want) => match idx.releases.iter().find(|rel| rel.version == want) {
            Some(rel) => Some(*rel),
            None => {
                let mut all = Cell::new();
                for (i, rel) in idx.releases.iter().enumerate() {
                    let _ = write!(all, "{}{}", if i > 0 { ", " } else { "" }, rel.version);
                }
                r.fail("version", cell(format_args!("{}", want)).as_str(), cell(format_args!("not published; these are: {}", all.as_str())).as_str());
                None
            }
        },
        None => idx.releases.iter().max_by_key(|rel| rel.version).copied(),
    }
}

/// One release's documents, as fetched: the manifest, its signature, the contract.
struct Bufs {
    m: [u8; MANIFEST_MAX],
    s: [u8; MSIG_MAX],
    c: [u8; CONTRACT_MAX],
}

impl Bufs {
    fn new() -> Bufs { Bufs { m: [0; MANIFEST_MAX], s: [0; MSIG_MAX], c: [0; CONTRACT_MAX] } }
}

/// What [`documents`] checked: the lengths in [`Bufs`], and who signed.
#[derive(Clone, Copy)]
struct Checked {
    ml: usize,
    sl: usize,
    cl: usize,
    key: PublicKey,
}

/// `packages/<publisher>/<name>/<version>/` on the registry.
fn registry_dir(name: &PackageName<'_>, version: Version) -> Path {
    let mut pkg = Path::new();
    pkg.push("packages/").push(name.publisher()).push("/").push(name.name()).push("/");
    let vtext = cell(format_args!("{}", version));
    pkg.push(vtext.as_str()).push("/");
    pkg
}

/// A release's manifest by the digest the index names, its signature by a key the namespaces vouch for at
/// the release's publication time, and its contract by the manifest's digest, agreeing with the manifest.
/// `Ok(None)` after a row saying which check failed.
fn documents(s: &mut dyn Source, base: &str, v: &chain::Verified<'_>, name: &PackageName<'_>, which: &str,
             release: &Release<'_>, b: &mut Bufs, r: &mut Rows) -> Result<Option<Checked>, Why> {
    let pkg = registry_dir(name, release.version);
    let mut p = pkg;
    p.push("manifest.toml");
    let ml = chain::required(s, base, p.as_str(), &mut b.m, "the manifest")?;
    if godspeed_package::Sha256Digest::of(&b.m[..ml]) != release.manifest {
        return Err(Why::Trust { what: "the manifest", err: godspeed_package::trust::TrustError::DigestMismatch("the manifest") });
    }
    let mut p = pkg;
    p.push("manifest.sig");
    let sl = chain::required(s, base, p.as_str(), &mut b.s, "the manifest's signature")?;
    let sig_text = chain::text(&b.s[..sl], "the manifest's signature")?;
    let signature = match ManifestSignature::parse(sig_text).and_then(|sig| sig.verify(&b.m[..ml]).map(|()| sig)) {
        Ok(sig) => sig,
        Err(e) => {
            r.fail("signature", which, cell(format_args!("{:?} - the manifest is not the publisher's; nothing was kept", e)).as_str());
            return Ok(None);
        }
    };
    v.trusts_release(name.publisher(), &signature.key, release.published)
        .map_err(|err| Why::Trust { what: "the publisher's key", err })?;
    let mtext = chain::text(&b.m[..ml], "the manifest")?;
    let mut arts = Artifacts::new();
    let m = match meta::manifest(mtext, &mut arts) {
        Ok(m) => m.manifest,
        Err(e) => { r.fail("manifest", which, cell(format_args!("line {}: {}", e.line, e.why)).as_str()); return Ok(None); }
    };
    if m.name != *name || m.version != release.version {
        r.fail("manifest", which, "the signed manifest names another package or version than the index; nothing was kept");
        return Ok(None);
    }
    let mut p = pkg;
    p.push(godspeed_package::CONTRACT_FILE);
    let cl = chain::required(s, base, p.as_str(), &mut b.c, "the contract")?;
    if godspeed_package::Sha256Digest::of(&b.c[..cl]) != m.contract {
        return Err(Why::Trust { what: "the contract", err: godspeed_package::trust::TrustError::DigestMismatch("the contract") });
    }
    let ctext = chain::text(&b.c[..cl], "the contract")?;
    if !contract_identity(ctext).is_some_and(|(cn, cv)| m.validate_against_contract(cn, cv, |_| {})) {
        r.fail("contract", which, "the contract's name or version is not the package's; nothing was kept");
        return Ok(None);
    }
    Ok(Some(Checked { ml, sl, cl, key: signature.key }))
}

/// The key's standing with the publisher, for a row.
fn key_note(v: &chain::Verified<'_>, publisher: &str, key: &PublicKey) -> Cell {
    match v.namespaces.status(publisher, key) {
        Some(KeyStatus::Retired(at)) => cell(format_args!("a retired key of the publisher's, retired {}, published before then", at)),
        Some(KeyStatus::Revoked(at)) => cell(format_args!("REVOKED {}", at)),
        _ => cell(format_args!("an active key of the publisher's")),
    }
}

/// The architectures a manifest ships, and whether this machine's is one of them.
fn arch_cells(m: &godspeed_package::Manifest<'_>) -> (Cell, Cell) {
    let mut list = Cell::new();
    for (i, a) in m.artifacts.iter().enumerate() {
        let _ = write!(list, "{}{}", if i > 0 { ", " } else { "" }, a.arch.as_str());
    }
    let note = match this_arch() {
        Some(here) if m.artifacts.iter().any(|a| a.arch == here) => cell(format_args!("this machine's, {}, is one", here.as_str())),
        Some(here) => cell(format_args!("NOT this machine's, {}: it cannot be fetched here", here.as_str())),
        None => cell(format_args!("this machine's architecture is not one packages name")),
    };
    (list, note)
}

/// The OS release a package was built against, beside this machine's.
fn os_cells(m: &godspeed_package::Manifest<'_>) -> (Cell, Cell) {
    let built = cell(format_args!("{}", m.os_release));
    let note = if built.as_str() == OS_RELEASE {
        cell(format_args!("the release this machine runs"))
    } else {
        cell(format_args!("this machine runs {}: there is no stable interface yet, so another release may not run it", OS_RELEASE))
    };
    (built, note)
}

/// `godspeed info <publisher/name>[@version]`: a CARD about one release - what it is, its licence, the release
/// `godspeed list versions <publisher/name>`: every release the registry's verified index lists, newest first, with
/// when it was published, by whom, and what it is here - installed, fetched, or neither. Columns `version published by
/// state`; the latest is said in the note. Installing one is `godspeed install <name>@<version>`, older or newer.
#[inline(never)]
pub fn versions(ctx: &ServiceContext, r: &mut Rows, ready: &Ready<'_>, roots: &Roots, which: &str) {
    let name = match spec(which) {
        Ok((n, None)) => n,
        Ok((_, Some(_))) => return r.fail("usage", which, "a package, not one version: `godspeed list versions publisher/name`"),
        Err(why) => return r.fail("usage", which, why),
    };
    // What is here, read before the registry is reached: the installed version, and the fetched ones.
    let pkg = cell(format_args!("{}", name));
    let mut iv = [0u8; 24];
    let installed = crate::install::installed_version(ctx, pkg.as_str(), &mut iv);
    let mut all = [Fetched::EMPTY; MAX_FETCHED];
    let mut more = false;
    let n = fetched(ctx, pkg.as_str(), &mut all, &mut more).unwrap_or(0);
    let mut docs = Docs::new();
    let base = ready.url.base;
    on_registry(ctx, r, ready, roots, |s, r| {
        let mut iso = [0u8; 20];
        let v = chain::verify(ctx, s, base, &ready.reg, chain::iso(ready.now, &mut iso), &mut docs)?;
        let mut ibuf = [0u8; INDEX_MAX];
        let Some(text) = index_text(ctx, s, base, &v, &name, &mut ibuf)? else {
            r.fail("package", which, "never published on this registry");
            chain_note(r, &v, "");
            return Ok(());
        };
        let mut rel = Releases::new();
        let idx = match meta::index(text, &mut rel) {
            Ok(i) => i,
            Err(b) => { r.fail("index", which, cell(format_args!("line {}: {}", b.line, b.why)).as_str()); return Ok(()); }
        };
        r.columns(&["version", "published", "by", "state"]);
        let latest = idx.releases.iter().map(|rel| rel.version).max();
        // Newest first: the index is in the order they were published.
        let mut order: [usize; meta::MAX_RELEASES] = [0; meta::MAX_RELEASES];
        let count = idx.releases.len().min(order.len());
        for (i, o) in order.iter_mut().enumerate().take(count) { *o = i; }
        order[..count].sort_unstable_by(|a, b| idx.releases[*b].version.cmp(&idx.releases[*a].version));
        for &i in &order[..count] {
            let rel = idx.releases[i];
            let vt = cell(format_args!("{}", rel.version));
            let is_installed = installed.is_some_and(|l| &iv[..l] == vt.as_str().as_bytes());
            let is_fetched = all.iter().take(n).any(|f| f.publisher() == name.publisher() && f.name() == name.name() && f.version() == vt.as_str());
            let state = if is_installed { "installed" } else if is_fetched { "fetched" } else { "-" };
            r.entry(&[C::S(vt.as_str()), C::S(&rel.published[..rel.published.len().min(10)]), C::S(rel.published_by), C::S(state)]);
        }
        let lt = latest.map(|l| cell(format_args!("{}", l))).unwrap_or_else(Cell::new);
        let how = cell(format_args!("{} version{}, the latest {}; `godspeed install {}@<version>` installs any of them  -  ",
            count, if count == 1 { "" } else { "s" }, lt.as_str(), pkg.as_str()));
        chain_note(r, &v, how.as_str());
        Ok(())
    });
}

/// `godspeed resolve <publisher/name> <range>`: the newest release on the registry in `range`, from its verified
/// index - what a plan fetches for a requirement nothing here satisfies (`docs/developer-services-design.md` 16.3).
/// Columns `key value note`, the version in the `version` row; a range nothing published satisfies fails, naming
/// the newest there is.
#[inline(never)]
pub fn resolve(ctx: &ServiceContext, r: &mut Rows, ready: &Ready<'_>, roots: &Roots, which: &str, range: &str) {
    let name = match spec(which) {
        Ok((n, None)) => n,
        Ok((_, Some(_))) => return r.fail("usage", which, "a package and a range, not one version"),
        Err(why) => return r.fail("usage", which, why),
    };
    let Ok(want) = range.parse::<godspeed_package::VersionReq>() else {
        return r.fail("usage", range, "a version range is ^, = or >= and a whole version: ^1.2.0");
    };
    let mut docs = Docs::new();
    let base = ready.url.base;
    on_registry(ctx, r, ready, roots, |s, r| {
        let mut iso = [0u8; 20];
        let v = chain::verify(ctx, s, base, &ready.reg, chain::iso(ready.now, &mut iso), &mut docs)?;
        let mut ibuf = [0u8; INDEX_MAX];
        let Some(text) = index_text(ctx, s, base, &v, &name, &mut ibuf)? else {
            r.fail("package", which, "never published on this registry");
            return Ok(());
        };
        let mut rel = Releases::new();
        let idx = match meta::index(text, &mut rel) {
            Ok(i) => i,
            Err(b) => { r.fail("index", which, cell(format_args!("line {}: {}", b.line, b.why)).as_str()); return Ok(()); }
        };
        let best = idx.releases.iter().map(|rel| rel.version).filter(|v| want.matches(v)).max();
        let newest = idx.releases.iter().map(|rel| rel.version).max();
        match best {
            Some(b) => {
                r.columns(&["key", "value", "note"]);
                r.row("version", cell(format_args!("{}", b)).as_str(), cell(format_args!("the newest of {} in {}", which, want)).as_str());
                chain_note(r, &v, "");
            }
            None => {
                let n = newest.map(|n| cell(format_args!("the newest is {}", n))).unwrap_or_else(|| cell(format_args!("it has no releases")));
                r.fail("requires", which, cell(format_args!("no release is in {} - {}", want, n.as_str())).as_str());
            }
        }
        Ok(())
    });
}

/// it was built for, what it ships, what its contract requests, who signed it, and every version published -
/// each checked as `fetch` checks it. Columns `key value note`; the shell shows it as a card.
#[inline(never)]
pub fn info(ctx: &ServiceContext, r: &mut Rows, ready: &Ready<'_>, roots: &Roots, which: &str) {
    let (name, wanted) = match spec(which) {
        Ok(x) => x,
        Err(why) => return r.fail("usage", which, why),
    };
    let mut docs = Docs::new();
    let base = ready.url.base;
    on_registry(ctx, r, ready, roots, |s, r| {
        let mut iso = [0u8; 20];
        let v = chain::verify(ctx, s, base, &ready.reg, chain::iso(ready.now, &mut iso), &mut docs)?;
        let mut ibuf = [0u8; INDEX_MAX];
        let Some(text) = index_text(ctx, s, base, &v, &name, &mut ibuf)? else {
            r.fail("package", which, "never published on this registry");
            chain_note(r, &v, "");
            return Ok(());
        };
        let mut rel = Releases::new();
        let idx = match meta::index(text, &mut rel) {
            Ok(i) => i,
            Err(b) => { r.fail("index", which, cell(format_args!("line {}: {}", b.line, b.why)).as_str()); return Ok(()); }
        };
        let Some(release) = release_of(&idx, wanted, r) else { return Ok(()) };
        let mut b = Bufs::new();
        let Some(c) = documents(s, base, &v, &name, which, &release, &mut b, r)? else { return Ok(()) };

        // Every request is made: now the card.
        let latest = idx.releases.iter().map(|rel| rel.version).max();
        let mut arts = Artifacts::new();
        let Ok(read) = meta::manifest(chain::text(&b.m[..c.ml], "the manifest")?, &mut arts) else { return Ok(()) };
        let m = read.manifest;
        r.columns(&["key", "value", "note"]);
        r.row("title", cell(format_args!("{} {}", name, release.version)).as_str(),
              cell(format_args!("{}published {} by {}", if Some(release.version) == latest { "latest; " } else { "" },
                  &release.published[..release.published.len().min(10)], release.published_by)).as_str());
        r.row("about", m.description.unwrap_or("(no description)"), "");
        r.row("licence", m.license.unwrap_or("-"), "not interpreted");
        let (built, os_note) = os_cells(&m);
        r.row("built for", built.as_str(), os_note.as_str());
        let (archs, arch_note) = arch_cells(&m);
        r.row("ships", archs.as_str(), arch_note.as_str());
        let mut req = Cell::new();
        requests(chain::text(&b.c[..c.cl], "the contract")?, &mut req);
        r.row("requests", req.as_str(), "what its contract asks for; fetching grants nothing");
        r.row("signed", short_key(&c.key).as_str(), key_note(&v, name.publisher(), &c.key).as_str());
        let mut vers = Cell::new();
        for (i, rel) in idx.releases.iter().enumerate() {
            let _ = write!(vers, "{}{}", if i > 0 { " " } else { "" }, rel.version);
        }
        r.row("versions", vers.as_str(), "");
        let _ = c.sl;
        chain_note_through(r, &v, "", " -> index -> manifest -> signature -> contract");
        Ok(())
    });
}

/// The capabilities a contract REQUESTS, by name, for the answer: the `[capabilities]` keys.
fn requests(contract: &str, out: &mut Cell) {
    let mut table = "";
    for (_, l) in lines(contract) {
        match l {
            Ok(Line::Table(t)) => table = t,
            Ok(Line::Pair(k, _)) if table == "capabilities" => {
                if out.n > 0 { let _ = out.write_str(", "); }
                let _ = out.write_str(k);
            }
            _ => {}
        }
    }
    if out.n == 0 { let _ = out.write_str("nothing"); }
}

/// The contract's own `name` and `version`, top level.
fn contract_identity(contract: &str) -> Option<(&str, &str)> {
    let (mut name, mut version) = (None, None);
    for (_, l) in lines(contract) {
        match l {
            Ok(Line::Table(_)) | Ok(Line::ArrayTable(_)) => break,
            Ok(Line::Pair("name", Val::Str(s))) => name = Some(s),
            Ok(Line::Pair("version", Val::Str(s))) => version = Some(s),
            _ => {}
        }
    }
    Some((name?, version?))
}

/// `/system/packages/<publisher>/<name>/<version>`.
fn local_dir(name: &PackageName<'_>, version: &str) -> Path {
    let mut dest = Path::new();
    dest.push(DIR).push(name.publisher()).push("/").push(name.name()).push("/").push(version);
    dest
}

/// `godspeed fetch <publisher/name>[@version]`: verify everything, and keep it.
#[inline(never)]
pub fn fetch(ctx: &ServiceContext, r: &mut Rows, ready: &Ready<'_>, roots: &Roots, which: &str, save: Option<&str>) {
    fetch_or_inspect(ctx, r, ready, roots, which, save, false);
}

/// `godspeed inspect <publisher/name>[@version]`: everything `fetch` checks, against the registry, with the binary
/// for this machine streamed through its digest - and nothing kept. What `info` cannot say: that it would verify.
#[inline(never)]
pub fn inspect(ctx: &ServiceContext, r: &mut Rows, ready: &Ready<'_>, roots: &Roots, which: &str) {
    fetch_or_inspect(ctx, r, ready, roots, which, None, true);
}

#[inline(never)]
fn fetch_or_inspect(ctx: &ServiceContext, r: &mut Rows, ready: &Ready<'_>, roots: &Roots, which: &str, save: Option<&str>,
                    inspect: bool) {
    // `save <folder>`: where the file goes, a full path; the shell sends the folder `godspeed fetch ... offline` was
    // typed in. The file is named from the release, `<name>-<version>.gsp`, once the release is known.
    let save = match save {
        None => None,
        Some(d) if d.starts_with('/') && d.len() < 120 && !d.contains("..") => Some(d.trim_end_matches('/')),
        Some(d) => return r.fail("usage", d, "a package file for a machine with no network goes in a folder: `godspeed fetch <publisher/name> offline`"),
    };
    let (name, wanted) = match spec(which) {
        Ok(x) => x,
        Err(why) => return r.fail("usage", which, why),
    };
    let Some(arch) = this_arch() else {
        return r.fail("arch", env!("GODSPEED_PM_TARGET"), "no package architecture is named for this machine's target");
    };
    let mut docs = Docs::new();
    let mut iso = [0u8; 20];
    let now = chain::iso(ready.now, &mut iso);
    let how = Keep { reg: &ready.reg, base: ready.url.base, now, max_bytes: ready.max_bytes, offline: None, inspect };
    let Some(dir) = save else {
        return on_registry(ctx, r, ready, roots, |s, r| keep(ctx, s, r, &how, &name, wanted, which, arch, &mut docs).map(|_| ()));
    };
    on_registry(ctx, r, ready, roots, |s, r| {
        // EVERY DOCUMENT THE FETCH READS IS KEPT, and the file is made only after all of them verified.
        let mut rec = match Recorder::new(ctx, s) {
            Ok(rec) => rec,
            Err(e) => { r.fail("save", dir, e.text()); return Ok(()); }
        };
        let Some(version) = keep(ctx, &mut rec, r, &how, &name, wanted, which, arch, &mut docs)? else { return Ok(()) };
        let leaf = cell(format_args!("{}-{}.gsp", name.name(), version));
        let out = cell(format_args!("{}/{}", dir, leaf.as_str()));
        let (leaf, out) = (leaf.as_str(), out.as_str());
        // What a fetch need not read again, this machine already holds, verified: every root from root 1 (a machine
        // that has never been online trusts only that one), the snapshot kept, a binary fetched before.
        let mut n = 1u64;
        loop {
            let mut rel = Path::new();
            rel.push("trust/root/").num(n).push(".toml");
            let mut buf = [0u8; chain::ROOT_MAX];
            if chain::doc(&mut rec, how.base, rel.as_str(), &mut buf, "a root")?.is_none() { break; }
            let mut sig = Path::new();
            sig.push("trust/root/").num(n).push(".sig");
            let mut sbuf = [0u8; chain::SIG_MAX];
            chain::required(&mut rec, how.base, sig.as_str(), &mut sbuf, "a root's signatures")?;
            n += 1;
            if n > 32 { break; }
        }
        let snap = cell(format_args!("/system/services/godspeed/trust/{}/snapshot.toml", how.reg.name));
        if !rec.has("trust/snapshot.toml") {
            if let Err(e) = rec.add_file("trust/snapshot.toml", snap.as_str()) { r.fail("save", out, e.text()); return Ok(()); }
        }
        let vtext = cell(format_args!("{}", version));
        let mut bin_rel = registry_dir(&name, version);
        bin_rel.push(arch.artifact_file());
        if !rec.has(bin_rel.as_str()) {
            let mut kept = local_dir(&name, vtext.as_str());
            kept.push("/").push(arch.artifact_file());
            if let Err(e) = rec.add_file(bin_rel.as_str(), kept.as_str()) { r.fail("save", out, e.text()); return Ok(()); }
        }
        let partial_leaf = cell(format_args!("{}.partial", leaf));
        let partial = cell(format_args!("{}/{}", dir, partial_leaf.as_str()));
        match rec.write(partial.as_str(), leaf, out) {
            Ok(size) => r.row("saved", out, cell(format_args!("{}, for {}: `godspeed install {}` installs it with no network",
                size_text(size).as_str(), arch.as_str(), leaf)).as_str()),
            Err(e) => r.fail("save", out, e.text()),
        }
        Ok(())
    });
}

/// An `origin` record being written, at most `check.rs`'s `ORIGIN_MAX` - what it reads back: whole, or marked `over` and not written at all.
struct Origin { b: [u8; ORIGIN_MAX], n: usize, over: bool }

impl core::fmt::Write for Origin {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        if self.n + s.len() > self.b.len() { self.over = true; return Err(core::fmt::Error); }
        self.b[self.n..self.n + s.len()].copy_from_slice(s.as_bytes());
        self.n += s.len();
        Ok(())
    }
}

/// How a release is kept: from which registry, as of when, and - for a `.gsp` - what the file is and how old it
/// may be.
pub struct Keep<'a> {
    pub reg: &'a config::Registry<'a>,
    pub base: &'a str,
    /// The time to record it fetched at: the clock, or `unknown` where it is not set.
    pub now: &'a str,
    pub max_bytes: u64,
    pub offline: Option<Offline<'a>>,
    /// `godspeed inspect`: every check, this machine's binary against its digest included, and nothing kept -
    /// for a release on the registry and for one in a file alike.
    pub inspect: bool,
}

/// A `.gsp`: where it is, this machine's clock (None where it is not set), how old a file installs without the
/// question, and whether the operator has accepted an older one.
pub struct Offline<'a> {
    pub file: &'a str,
    pub clock: Option<u64>,
    pub max_age_days: u64,
    pub accept_old: bool,
}

/// Days since 1970-01-01 of `YYYY-MM-DD...`, the date trust metadata is dated in.
fn epoch_days(iso: &str) -> Option<u64> {
    let y: i64 = iso.get(0..4)?.parse().ok()?;
    let m: i64 = iso.get(5..7)?.parse().ok()?;
    let d: i64 = iso.get(8..10)?.parse().ok()?;
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    u64::try_from(era * 146_097 + doe - 719_468).ok()
}

/// Verify a release through the whole chain from `s` and keep it in `/system/packages/`: what `fetch` does with
/// the registry and what a `.gsp` does with its file. The version kept, or `None` after a row saying why not.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn keep(ctx: &ServiceContext, s: &mut dyn Source, r: &mut Rows, how: &Keep<'_>, name: &PackageName<'_>,
        wanted: Option<Version>, which: &str, arch: godspeed_package::Arch, docs: &mut Docs<'_>) -> Result<Option<Version>, Why> {
        let (base, now) = (how.base, how.now);
        crate::progress(ctx, format_args!("  checking {}: root - timestamp - snapshot - namespaces", how.reg.name));
        let v = chain::verify(ctx, s, base, how.reg, now, docs)?;
        // FRESHNESS, the one thing about a file the operator may choose to accept (15.3): its chain is as of the
        // day its timestamp ran out, and a key revoked since would not show. Everything else was checked above.
        let mut fresh = Cell::new();
        if let Some(off) = &how.offline {
            let expires = v.timestamp.header.expires;
            let date = expires.get(..10).unwrap_or(expires);
            let age = match (off.clock, epoch_days(expires)) {
                (Some(now), Some(then)) => Some((now / 86_400).saturating_sub(then)),
                _ => None,
            };
            let old = age.is_none_or(|a| a > off.max_age_days);
            if old && !off.accept_old && !how.inspect {
                r.columns(&["key", "value", "note"]);
                let title = match wanted { Some(w) => cell(format_args!("{} {}", name, w)), None => cell(format_args!("{}", name)) };
                r.row("title", title.as_str(), "from a package file, checked offline");
                let q = match age {
                    Some(a) => cell(format_args!("its registry check ran out on {}, {} days ago. A key revoked since then would not show", date, a)),
                    None => cell(format_args!("its registry check ran out on {}, and this machine's clock is not set, so how old that is cannot be told. A key revoked since then would not show", date)),
                };
                r.row("question", "accept-old", q.as_str());
                r.note(format_args!("nothing was kept: `godspeed install {} accept-old` installs it anyway", off.file));
                return Ok(None);
            }
            fresh = match (age, old) {
                (Some(a), true) if how.inspect => cell(format_args!(
                    "offline, as of {} ({} days ago) - installing it would ask, older than offline-max-age-days", date, a)),
                (None, _) if how.inspect => cell(format_args!(
                    "offline, as of {} - installing it would ask, as this machine's clock is not set", date)),
                (Some(a), false) => cell(format_args!("offline, as of {} ({} days ago)", date, a)),
                (Some(a), true) => cell(format_args!("offline, as of {} ({} days ago) - accepted although old", date, a)),
                (None, _) => cell(format_args!("offline, as of {} - accepted with the clock not set", date)),
            };
        }
        crate::progress(ctx, format_args!("  checking {}: index - manifest - signature - contract", name));
        let mut ibuf = [0u8; INDEX_MAX];
        let Some(text) = index_text(ctx, s, base, &v, name, &mut ibuf)? else {
            r.fail("package", which, "never published on this registry");
            return Ok(None);
        };
        let mut rels = Releases::new();
        let idx = match meta::index(text, &mut rels) {
            Ok(i) => i,
            Err(b) => { r.fail("index", which, cell(format_args!("line {}: {}", b.line, b.why)).as_str()); return Ok(None); }
        };
        let Some(release) = release_of(&idx, wanted, r) else { return Ok(None) };
        let mut b = Bufs::new();
        let Some(c) = documents(s, base, &v, name, which, &release, &mut b, r)? else { return Ok(None) };
        let mut arts = Artifacts::new();
        let Ok(read) = meta::manifest(chain::text(&b.m[..c.ml], "the manifest")?, &mut arts) else { return Ok(None) };
        let m = read.manifest;
        let Some(artifact) = m.artifacts.iter().find(|a| a.arch == arch).copied() else {
            r.fail("arch", arch.as_str(), "the package has no binary for this machine");
            return Ok(None);
        };
        if artifact.size > how.max_bytes {
            r.fail("size", cell(format_args!("{} bytes", artifact.size)).as_str(), "larger than max-package-mib allows");
            return Ok(None);
        }
        let vtext = cell(format_args!("{}", release.version));
        let dest = local_dir(name, vtext.as_str());
        let mut fs = gs::fs::Fs::new(ctx);
        let key = cell(format_args!("{}", c.key));
        let key_status = key_note(&v, name.publisher(), &c.key);
        let mut req = Cell::new();
        requests(chain::text(&b.c[..c.cl], "the contract")?, &mut req);
        // INSPECTED, not kept: this machine's binary is checked against the manifest as it is read, and nothing
        // is written anywhere.
        let inspect = how.inspect;
        if inspect {
            let mut bin_rel = registry_dir(name, release.version);
            bin_rel.push(arch.artifact_file());
            let mut path = Path::new();
            path.push(base).push(bin_rel.as_str());
            let mut verifier = ArtifactVerifier::new(artifact);
            let mut bad = false;
            let head = s.get(path.as_str(), &mut |bytes: &[u8]| {
                if verifier.update(bytes).is_err() { bad = true; return false; }
                true
            });
            if bad || head.map(|h| h.status != 200).unwrap_or(true) || verifier.finish().is_err() {
                r.fail("binary", cell(format_args!("for {}", arch.as_str())).as_str(),
                       "the file does not hold this machine's binary as the signed manifest names it");
                return Ok(None);
            }
        }
        let kept = if inspect { Kept::No } else { kept_here(ctx, &mut fs, dest, arch, &b.m[..c.ml])? };
        if kept == Kept::Registrys { two_releases(r, which); return Ok(None); }
        if kept == Kept::Older && installed_as(ctx, name, cell(format_args!("{}", release.version)).as_str()) {
            r.fail("installed", which, "a file of your own of this version is installed, and this is not the same: `godspeed uninstall` it first");
            return Ok(None);
        }
        let already = kept == Kept::Same;
        if !already && !inspect {
            // WHERE IT CAME FROM, whole. This was built in a 200-byte path buffer, which a registry line, a key and
            // a date already fill: `published` was cut off every copy, and with it the retired-key rule the boot check
            // applies. A text that does not fit is now refused, never cut.
            let mut origin = Origin { b: [0; ORIGIN_MAX], n: 0, over: false };
            let _ = write!(origin, "registry {} {}\nfetched {}\narch {}\nsigned-by {}\npublished {}\n",
                           how.reg.name, how.reg.url, now, arch.as_str(), key.as_str(), release.published);
            // A copy from a file says so, with the date its chain was valid until and whether that was accepted
            // as old: the next look at the registry checks these again (15.3).
            if let Some(off) = &how.offline {
                let _ = write!(origin, "from-file {}\nchecked-as-of {}\nchecked {}\n",
                               off.file, v.timestamp.header.expires, fresh.as_str());
            }
            if origin.over {
                r.fail("origin", which, "where it came from does not fit the record kept beside it; nothing was kept");
                return Ok(None);
            }
            let docs = [(&b"manifest.toml"[..], &b.m[..c.ml]), (&b"manifest.sig"[..], &b.s[..c.sl]),
                        (godspeed_package::CONTRACT_FILE.as_bytes(), &b.c[..c.cl])];
            if !store(ctx, s, r, base, name, release.version, arch, artifact, dest, vtext.as_str(), &docs, &origin.b[..origin.n])? {
                return Ok(None);
            }
        }
        r.columns(&["key", "value", "note"]);
        r.row("title", cell(format_args!("{} {}", name, release.version)).as_str(),
              cell(format_args!("{} from {}", if inspect { "inspected" } else if already { "already fetched" } else if how.offline.is_some() { "unpacked" } else { "fetched" },
                  if how.offline.is_some() { "a package file" } else { how.reg.name })).as_str());
        match &how.offline {
            Some(off) if inspect => r.row("about", off.file, "verified offline: nothing was kept, nothing installed"),
            None if inspect => r.row("about", how.reg.url, "verified against the registry: nothing was kept, nothing installed"),
            _ => r.row("about", dest.as_str(), "verified: kept here, not installed"),
        }
        r.row("binary", cell(format_args!("{}, {}", arch.as_str(), size_text(artifact.size).as_str())).as_str(), "its size and digest the manifest's");
        let (built, os_note) = os_cells(&m);
        r.row("built for", built.as_str(), os_note.as_str());
        r.row("requests", req.as_str(), "what its contract asks for; fetching grants nothing");
        r.row("signed", short_key(&c.key).as_str(), key_status.as_str());
        r.row("installed", "no", match m.kind {
            godspeed_package::Kind::Utility => "a utility: `godspeed install` makes it a command, run when typed",
            godspeed_package::Kind::App => "an app: `godspeed install` makes it a command that has the screen while it runs",
            godspeed_package::Kind::Driver => "a driver: `godspeed install` starts it with its device, and at every boot",
            _ => "`godspeed install` starts it, and at every boot",
        });
        let _ = key;
        if how.offline.is_some() {
            r.row("checked", fresh.as_str(), "from a package file; checked again the next time this machine reaches the registry");
        }
        chain_note_through(r, &v, "", " -> index -> manifest -> signature -> contract -> binary");
        Ok(Some(release.version))
}

/// `godspeed install <file>.gsp`, its first half: check the package file through the whole chain, offline, and
/// unpack it into `/system/packages/` exactly as a fetch would leave it (`docs/developer-services-design.md` 15).
/// A file older than `max_age_days`, or any file where the clock is not set, is not kept until the operator
/// accepts that (`accept_old`); the shell asks. Installing it is then what installing a fetched package always
/// is, so this answers with the release it kept, for the shell to ask about.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub fn unpack(ctx: &ServiceContext, r: &mut Rows, by_pin: &mut dyn FnMut(&str) -> Option<config::Reg>, max_bytes: u64,
              clock: Option<u64>, max_age_days: u64, file: &str, accept_old: bool, inspect: bool, replace: bool) {
    let Some(arch) = this_arch() else {
        return r.fail("arch", env!("GODSPEED_PM_TARGET"), "no package architecture is named for this machine's target");
    };
    let mut src = match GspSource::open(ctx, file) {
        Ok(s) => s,
        Err(e) => return r.fail("file", file, e.text()),
    };
    // WHICH PACKAGE: a package file holds one index and one release. Its name and version come from the paths,
    // and are then checked like any other request - the index must list the version, the signed manifest must
    // name both.
    let (mut nb, mut nl, mut indexes) = ([0u8; 160], 0usize, 0usize);
    let (mut vb, mut vl, mut releases) = ([0u8; 32], 0usize, 0usize);
    // The release's own path, `publisher/name/version`: what names an UNPUBLISHED file, which has no index.
    let (mut rb, mut rl) = ([0u8; 200], 0usize);
    src.each_path(&mut |p, _| {
        if let Some(n) = p.strip_prefix("index/").and_then(|n| n.strip_suffix(".toml")) {
            indexes += 1;
            if n.len() <= nb.len() { nb[..n.len()].copy_from_slice(n.as_bytes()); nl = n.len(); }
        }
        if let Some(rest) = p.strip_prefix("packages/").and_then(|x| x.strip_suffix("/manifest.toml")) {
            releases += 1;
            if rest.len() <= rb.len() { rb[..rest.len()].copy_from_slice(rest.as_bytes()); rl = rest.len(); }
            if let Some(v) = rest.rsplit('/').next().filter(|v| v.len() <= vb.len()) {
                vb[..v.len()].copy_from_slice(v.as_bytes());
                vl = v.len();
            }
        }
    });
    let unpublished = !src.has("trust/timestamp.toml");
    if releases != 1 || (indexes != 1 && !(unpublished && indexes == 0)) {
        return r.fail("file", file, cell(format_args!("it holds {} package(s) and {} release(s); a package file holds one of each",
            indexes, releases)).as_str());
    }
    if unpublished && indexes == 0 {
        // `publisher/name/version`: the name is all but the last part.
        let rest = core::str::from_utf8(&rb[..rl]).unwrap_or("");
        let n = rest.rsplit_once('/').map_or("", |(n, _)| n);
        nb[..n.len()].copy_from_slice(n.as_bytes());
        nl = n.len();
    }
    let name_text = core::str::from_utf8(&nb[..nl]).unwrap_or("");
    let Ok(name) = PackageName::parse(name_text) else { return r.fail("file", file, "the package it holds has no valid name") };
    let Ok(version) = core::str::from_utf8(&vb[..vl]).unwrap_or("").parse::<Version>() else {
        return r.fail("file", file, "the release it holds has no valid version");
    };
    let mut iso = [0u8; 20];
    let now = match clock { Some(c) => chain::iso(c, &mut iso), None => "unknown" };
    // UNPUBLISHED: no registry documents at all, so nothing but this machine's operator can vouch for its key.
    if unpublished {
        let none = config::Registry { name: "", url: "", pin: "" };
        let mut kept = LocalKeep { name: &name, version, arch, file, now, max_bytes, inspect, replace };
        if let Err(why) = keep_local(ctx, &mut src, r, &mut kept) {
            let (item, text) = match why {
                Why::Net(_) => ("file", cell(format_args!("it could not be read to the end - copy it again"))),
                w => why_text(&w, &none),
            };
            r.fail(item, file, text.as_str());
        }
        return;
    }
    // WHICH REGISTRY: the one whose pin is the root this file carries, whatever else is searched (backlog/fixed/115).
    let found = {
        let mut root = [0u8; chain::ROOT_MAX];
        let n = match chain::required(&mut src, "", "trust/root/1.toml", &mut root, "root 1") {
            Ok(n) => n,
            Err(_) => return r.fail("file", file, "it holds no readable root 1 (trust/root/1.toml), which a published file carries"),
        };
        let pin = cell(format_args!("{}", godspeed_package::Sha256Digest::of(&root[..n])));
        match by_pin(pin.as_str()) {
            Some(f) => f,
            None => return r.fail("registry", pin.as_str(), cell(format_args!(
                "the root this file is signed under is no registry's in {}: add that registry's line", config::PATH)).as_str()),
        }
    };
    let reg = &found.get();
    let how = Keep { reg, base: "", now, max_bytes, offline: Some(Offline { file, clock, max_age_days, accept_old }), inspect };
    let mut record = [0u8; chain::NAMESPACES_MAX];
    let mut docs = Docs::with_record(&mut record);
    match keep(ctx, &mut src, r, &how, &name, Some(version), file, arch, &mut docs) {
        Ok(_) => {}
        // Nothing here was a network: a read that stopped part way is the file, or the disk under it.
        Err(Why::Net(_)) => r.fail("file", file, "it could not be read to the end - copy it again"),
        Err(why) => {
            let (item, text) = why_text(&why, reg);
            r.fail(item, file, text.as_str());
        }
    }
}

/// Whether the copy already kept at `dest` is one this machine can run: its folder holds THIS machine's binary. A
/// copy holds one machine's binary alone (`store`), and a disk moves between machines - the VisionFive's USB stick
/// booted on a Pi 4 (2026-10-24) held `riscv64.elf`, was taken as already fetched, and `godspeed install` stopped at
/// "its aarch64 binary is missing" with nothing to say how to go on. A copy for another machine is not this one's: it
/// is taken away here, said, and kept again from the registry or the file, which hold every machine's.
///
/// Nor is a copy with another manifest the same release because it has the same version: a developer changes a program and packages
/// it again. That was called already fetched too, and the OLD program ran (`backlog/fixed/188`).
fn kept_here(ctx: &ServiceContext, fs: &mut gs::fs::Fs<'_>, dest: Path, arch: godspeed_package::Arch, manifest: &[u8]) -> Result<Kept, Why> {
    if !fs.exists(dest.as_str()).unwrap_or(false) {
        return Ok(Kept::No);
    }
    let mut bin = dest;
    bin.push("/").push(arch.artifact_file());
    if fs.exists(bin.as_str()).unwrap_or(false) {
        let mut at = dest;
        at.push("/manifest.toml");
        if same_bytes(fs, at.as_str(), manifest).map_err(Why::Store)? { return Ok(Kept::Same); }
        // An origin's first line is under this for an operator's own file (`keep_local`).
        const OPERATOR: &[u8] = b"trusted operator\n";
        let mut at = dest;
        at.push("/origin");
        let mut first = [0u8; OPERATOR.len()];
        let n = fs.read_at(at.as_str(), 0, &mut first).map_err(Why::Store)?;
        return Ok(if &first[..n] == OPERATOR { Kept::Older } else { Kept::Registrys });
    }
    let _ = fs.delete_all(dest.as_str());
    ctx.log_fmt(format_args!(
        "godspeed: {} held another machine's binary and not this one's ({}) - replaced from the source",
        dest.as_str(), arch.artifact_file()));
    Ok(Kept::No)
}

/// What is kept already of the version that is about to be.
#[derive(Clone, Copy, PartialEq)]
enum Kept {
    No,
    /// This very release.
    Same,
    /// The operator's own file, of the same version and with something else in it. The one asked for now takes its place.
    Older,
    /// A registry's, of the same version and not the same release. A release never changes, so two of them is a mistake
    /// or worse, and it is not settled here.
    Registrys,
}

/// Does the file hold exactly these bytes? Read a little at a time: a manifest's worth more of stack is not there to spend.
fn same_bytes(fs: &mut gs::fs::Fs<'_>, file: &str, want: &[u8]) -> Result<bool, gs::Error> {
    let mut b = [0u8; 256];
    let mut at = 0;
    loop {
        let n = fs.read_at(file, at as u64, &mut b)?;
        if n == 0 { return Ok(at == want.len()); }
        if want.get(at..at + n) != Some(&b[..n]) { return Ok(false); }
        at += n;
    }
}

/// Is this version of the package the installed one?
fn installed_as(ctx: &ServiceContext, name: &PackageName<'_>, version: &str) -> bool {
    let mut iv = [0u8; 24];
    crate::install::installed_version(ctx, cell(format_args!("{}", name)).as_str(), &mut iv)
        .is_some_and(|n| &iv[..n] == version.as_bytes())
}

/// The refusal of a second, different release of one version.
fn two_releases(r: &mut Rows, which: &str) {
    r.fail("version", which, "another release of this version is here, from a registry, and this is not the same; nothing was kept - give yours another version");
}

/// Keep a checked release in `dest`: its binary for `arch` streamed from `s` into a staging folder and checked
/// against `artifact` as it arrives (never held, never kept unverified), `docs` written beside it - the manifest, its
/// signature and the contract, already checked - and `origin`, then the folder renamed into place. False after a row
/// saying why nothing was kept. One function whether the release came from the registry, a package file, or a file
/// whose key this machine's operator trusts, so they cannot be kept differently.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn store(ctx: &ServiceContext, s: &mut dyn Source, r: &mut Rows, base: &str, name: &PackageName<'_>, version: Version,
         arch: godspeed_package::Arch, artifact: godspeed_package::Artifact, dest: Path, vtext: &str,
         docs: &[(&[u8], &[u8]); 3], origin: &[u8]) -> Result<bool, Why> {
        let mut fs = gs::fs::Fs::new(ctx);
        let mut staging = dest;
        staging.push(".partial");
        let _ = fs.delete_all(staging.as_str());
        fs.create_dir_all(staging.as_str()).map_err(Why::Store)?;

        // The binary, streamed to disk and checked as it arrives: never held, never kept unverified.
        let mut bin_rel = registry_dir(name, version);
        bin_rel.push(arch.artifact_file());
        let mut bin = staging;
        bin.push("/").push(arch.artifact_file());
        let mark = fs.mark().map_err(Why::Store)?;
        fs.create_sized(bin.as_str(), artifact.size).map_err(Why::Store)?;
        let mut verifier = ArtifactVerifier::new(artifact);
        let mut chunk = [0u8; gs::fs::IO_CHUNK];
        let (mut held, mut written) = (0usize, 0u64);
        let mut store_err: Option<gs::Error> = None;
        let mut bad_bytes = false;
        let mut path = Path::new();
        path.push(base).push(bin_rel.as_str());
        let mut got = 0u64;
        let mut shown = u64::MAX;
        // Said as the PACKAGE, not the file: `x86_64.elf` is how it is stored, not what is being fetched. And not
        // its arch: a machine fetches only its own, the card after says which, and the line has to fit a screen
        // (the shell draws the bar on its own line, `split_bar`, and cuts the words at the console's width).
        let what = cell(format_args!("{} {}", name, version));
        // From a package file nothing is downloaded: it is copied out of the file, and said so.
        let verb = if s.offline() { "unpacking" } else { "downloading" };
        let total = artifact.size;
        let t0 = gs::task::uptime_secs(ctx);
        let t0_ms = gs::driver::wait::counter_ms(ctx);
        let mut shown_secs = -1i64;
        let head = s.get(path.as_str(), &mut |bytes: &[u8]| {
            if verifier.update(bytes).is_err() { bad_bytes = true; return false; }
            got += bytes.len() as u64;
            // The bar, redrawn when it moves by a twenty-eighth, when a second passes (so a slow link still shows
            // time going by), and at the end - never per record.
            let step = got * 28 / total.max(1);
            let secs = gs::task::uptime_secs(ctx) - t0;
            if step != shown || secs != shown_secs || got == total {
                shown = step;
                shown_secs = secs;
                let ms = gs::driver::wait::counter_ms(ctx).saturating_sub(t0_ms);
                crate::progress(ctx, format_args!("  {} {}  [{}]  {}%  {}  {}  {}{}", verb, what.as_str(), bar(step as usize, 28).as_str(),
                    got * 100 / total.max(1), of_text(got, total).as_str(), rate_text(got, ms).as_str(),
                    time_text(secs, got, total).as_str(), if got == total { "" } else { "   [q] quit" }));
            }
            let mut rest = bytes;
            while !rest.is_empty() {
                let take = rest.len().min(chunk.len() - held);
                chunk[held..held + take].copy_from_slice(&rest[..take]);
                held += take;
                rest = &rest[take..];
                if held == chunk.len() {
                    if let Err(e) = fs.write_at(bin.as_str(), written, &chunk) { store_err = Some(e); return false; }
                    written += held as u64;
                    held = 0;
                }
            }
            true
        });
        if bad_bytes {
            let _ = fs.delete_all(staging.as_str());
            r.fail("binary", cell(format_args!("for {}", arch.as_str())).as_str(), "its bytes are not the ones the manifest names; nothing was kept");
            return Ok(false);
        }
        if let Some(e) = store_err {
            let _ = fs.delete_all(staging.as_str());
            return Err(Why::Store(e));
        }
        let head = head.map_err(|e| { let _ = fs.delete_all(staging.as_str()); Why::Net(e) })?;
        if head.status != 200 {
            let _ = fs.delete_all(staging.as_str());
            return Err(Why::Missing { path: bin_rel, status: head.status });
        }
        if held > 0 {
            fs.write_at(bin.as_str(), written, &chunk[..held]).map_err(Why::Store)?;
        }
        if let Err(e) = fs.settle(mark) {
            let _ = fs.delete_all(staging.as_str());
            return Err(Why::Store(e));
        }
        if verifier.finish().is_err() {
            let _ = fs.delete_all(staging.as_str());
            r.fail("binary", cell(format_args!("for {}", arch.as_str())).as_str(), "it is not the size or digest the manifest names; nothing was kept");
            return Ok(false);
        }

        // The documents that prove it, beside it, and where it came from.
        for (file, bytes) in docs {
            let mut p = staging;
            p.push("/").push(core::str::from_utf8(file).unwrap_or(""));
            fs.write(p.as_str(), bytes).map_err(Why::Store)?;
        }
        let mut op = staging;
        op.push("/origin");
        fs.write(op.as_str(), origin).map_err(Why::Store)?;
        // An older file of the operator's own, of the same version, is taken away only now, when the new one is whole and checked.
        if fs.exists(dest.as_str()).map_err(Why::Store)? { fs.delete_all(dest.as_str()).map_err(Why::Store)?; }
        fs.rename(staging.as_str(), vtext).map_err(Why::Store)?;
        Ok(true)
}

/// An unpublished package file being kept: what it holds and how.
struct LocalKeep<'a> {
    name: &'a PackageName<'a>,
    version: Version,
    arch: godspeed_package::Arch,
    file: &'a str,
    now: &'a str,
    max_bytes: u64,
    inspect: bool,
    /// The operator agreed that it takes the place of an INSTALLED copy.
    replace: bool,
}

/// An UNPUBLISHED package file (`godspeed package --gsp`): no registry has vouched for it, so its signature must be by
/// a key this machine's operator trusts for its publisher (`godspeed trust add`). Then everything else is checked as
/// for any release - the manifest names it, the contract is the one the manifest names, this machine's binary is the
/// one it names - and it is kept by the same `store` a fetch uses, its origin saying who vouched for it.
#[inline(never)]
fn keep_local(ctx: &ServiceContext, s: &mut dyn Source, r: &mut Rows, k: &mut LocalKeep<'_>) -> Result<(), Why> {
    let (name, version, arch, file) = (k.name, k.version, k.arch, k.file);
    let pkg = registry_dir(name, version);
    let mut b = Bufs::new();
    let mut p = pkg;
    p.push("manifest.toml");
    let ml = chain::required(s, "", p.as_str(), &mut b.m, "the manifest")?;
    let mut p = pkg;
    p.push("manifest.sig");
    let sl = chain::required(s, "", p.as_str(), &mut b.s, "the manifest's signature")?;
    let sig_text = chain::text(&b.s[..sl], "the manifest's signature")?;
    let signature = match ManifestSignature::parse(sig_text).and_then(|g| g.verify(&b.m[..ml]).map(|()| g)) {
        Ok(g) => g,
        Err(e) => {
            r.fail("signature", file, cell(format_args!("{:?} - the manifest is not the one its signer signed; nothing was kept", e)).as_str());
            return Ok(());
        }
    };
    let key = cell(format_args!("{}", signature.key));
    match check::operator_trusts(&mut gs::fs::Fs::new(ctx), name.publisher(), key.as_str()) {
        Ok(true) => {}
        Ok(false) => {
            r.fail("trust", file, cell(format_args!(
                "an unpublished package signed by {}, which this machine's operator does not trust for {}/ - `godspeed trust add {} {}` trusts it, if you know whose it is",
                short_key(&signature.key).as_str(), name.publisher(), name.publisher(), key.as_str())).as_str());
            return Ok(());
        }
        Err(e) => return Err(Why::Store(e)),
    }
    let mtext = chain::text(&b.m[..ml], "the manifest")?;
    let mut arts = Artifacts::new();
    let m = match meta::manifest(mtext, &mut arts) {
        Ok(m) => m.manifest,
        Err(e) => { r.fail("manifest", file, cell(format_args!("line {}: {}", e.line, e.why)).as_str()); return Ok(()); }
    };
    if m.name != *name || m.version != version {
        r.fail("manifest", file, "the signed manifest names another package or version than the file's paths; nothing was kept");
        return Ok(());
    }
    let mut p = pkg;
    p.push(godspeed_package::CONTRACT_FILE);
    let cl = chain::required(s, "", p.as_str(), &mut b.c, "the contract")?;
    if godspeed_package::Sha256Digest::of(&b.c[..cl]) != m.contract {
        r.fail("contract", file, "it is not the contract the signed manifest names; nothing was kept");
        return Ok(());
    }
    let ctext = chain::text(&b.c[..cl], "the contract")?;
    if !contract_identity(ctext).is_some_and(|(cn, cv)| m.validate_against_contract(cn, cv, |_| {})) {
        r.fail("contract", file, "the contract's name or version is not the package's; nothing was kept");
        return Ok(());
    }
    let Some(artifact) = m.artifacts.iter().find(|a| a.arch == arch).copied() else {
        r.fail("arch", arch.as_str(), "the package has no binary for this machine");
        return Ok(());
    };
    if artifact.size > k.max_bytes {
        r.fail("size", cell(format_args!("{} bytes", artifact.size)).as_str(), "larger than max-package-mib allows");
        return Ok(());
    }
    let vtext = cell(format_args!("{}", version));
    let dest = local_dir(name, vtext.as_str());
    let mut fs = gs::fs::Fs::new(ctx);
    let kept = if k.inspect { Kept::No } else { kept_here(ctx, &mut fs, dest, arch, &b.m[..ml])? };
    if kept == Kept::Registrys { two_releases(r, file); return Ok(()); }
    // THE COPY THAT IS INSTALLED is the one the supervisor starts, with what its operator approved. Another takes its place, and has
    // no approval yet, only when that is agreed to: nothing is touched before.
    if kept == Kept::Older && !k.replace && installed_as(ctx, name, vtext.as_str()) {
        r.columns(&["key", "value", "note"]);
        r.row("title", cell(format_args!("{} {}", name, version)).as_str(), "is installed, and this file is another program of the same version");
        r.row("replaces", "yes", "nothing was changed");
        r.note(format_args!("nothing was kept: the installed copy is replaced only when that is agreed to"));
        return Ok(());
    }
    let already = kept == Kept::Same;
    if k.inspect {
        let mut bin = pkg;
        bin.push(arch.artifact_file());
        let mut verifier = ArtifactVerifier::new(artifact);
        let mut bad = false;
        let head = s.get(bin.as_str(), &mut |bytes: &[u8]| {
            if verifier.update(bytes).is_err() { bad = true; return false; }
            true
        });
        if bad || head.map(|h| h.status != 200).unwrap_or(true) || verifier.finish().is_err() {
            r.fail("binary", cell(format_args!("for {}", arch.as_str())).as_str(),
                   "the file does not hold this machine's binary as the signed manifest names it");
            return Ok(());
        }
    } else if !already {
        let mut origin = Origin { b: [0; ORIGIN_MAX], n: 0, over: false };
        let _ = write!(origin, "trusted operator\nfetched {}\narch {}\nsigned-by {}\nfrom-file {}\n",
                       k.now, arch.as_str(), key.as_str(), file);
        if origin.over {
            r.fail("origin", file, "where it came from does not fit the record kept beside it; nothing was kept");
            return Ok(());
        }
        let docs = [(&b"manifest.toml"[..], &b.m[..ml]), (&b"manifest.sig"[..], &b.s[..sl]),
                    (godspeed_package::CONTRACT_FILE.as_bytes(), &b.c[..cl])];
        if !store(ctx, s, r, "", name, version, arch, artifact, dest, vtext.as_str(), &docs, &origin.b[..origin.n])? {
            return Ok(());
        }
    }
    let mut req = Cell::new();
    requests(ctext, &mut req);
    r.columns(&["key", "value", "note"]);
    r.row("title", cell(format_args!("{} {}", name, version)).as_str(),
          if k.inspect { "inspected from an UNPUBLISHED package file" } else if already { "already fetched, and the same" }
          else if kept == Kept::Older { "unpacked from an UNPUBLISHED package file, in place of the one that was here" }
          else { "unpacked from an UNPUBLISHED package file" });
    r.row("about", if k.inspect { file } else { dest.as_str() },
          if k.inspect { "verified: nothing was kept, nothing installed" } else { "verified: kept here, not installed" });
    r.row("binary", cell(format_args!("{}, {}", arch.as_str(), size_text(artifact.size).as_str())).as_str(), "its size and digest the manifest's");
    let (built, os_note) = os_cells(&m);
    r.row("built for", built.as_str(), os_note.as_str());
    r.row("requests", req.as_str(), "what its contract asks for; fetching grants nothing");
    r.row("signed", short_key(&signature.key).as_str(), "a key this machine's OPERATOR trusts for the publisher - no registry vouches for it");
    r.row("installed", "no", match m.kind {
        godspeed_package::Kind::Utility => "a utility: `godspeed install` makes it a command, run when typed",
        godspeed_package::Kind::App => "an app: `godspeed install` makes it a command that has the screen while it runs",
        godspeed_package::Kind::Driver => "a driver: `godspeed install` starts it with its device, and at every boot",
        _ => "`godspeed install` starts it, and at every boot",
    });
    r.note(format_args!("verified: signature (a key the operator trusts) -> manifest -> contract -> binary; nothing tells this machine if that key leaks"));
    Ok(())
}

// ---- what is fetched here --------------------------------------------------------------------------------

/// One fetched version, read from its folder.
#[derive(Clone, Copy)]
pub struct Fetched {
    publisher: [u8; 64], pl: usize,
    name: [u8; 64], nl: usize,
    version: [u8; 32], vl: usize,
    registry: [u8; 32], rl: usize,
    pub bytes: u64,
}

impl Fetched {
    /// An empty slot, for a caller's array.
    pub const EMPTY_PUB: Fetched = Fetched::EMPTY;
    const EMPTY: Fetched = Fetched { publisher: [0; 64], pl: 0, name: [0; 64], nl: 0, version: [0; 32], vl: 0, registry: [0; 32], rl: 0, bytes: 0 };
    fn s(b: &[u8]) -> &str { core::str::from_utf8(b).unwrap_or("?") }
    pub fn publisher(&self) -> &str { Self::s(&self.publisher[..self.pl]) }
    pub fn name(&self) -> &str { Self::s(&self.name[..self.nl]) }
    pub fn version(&self) -> &str { Self::s(&self.version[..self.vl]) }
    pub fn registry(&self) -> &str { Self::s(&self.registry[..self.rl]) }
    fn dir(&self) -> Path {
        let mut p = Path::new();
        p.push(DIR).push(self.publisher()).push("/").push(self.name()).push("/").push(self.version());
        p
    }
}

fn copy_into(dst: &mut [u8], src: &[u8]) -> usize {
    let n = src.len().min(dst.len());
    dst[..n].copy_from_slice(&src[..n]);
    n
}

/// Where the fetched copies of a package came from (backlog/fixed/117).
pub enum CameFrom {
    /// Nothing of it is fetched here.
    Nowhere,
    /// Every copy came from this registry, or from a file the operator trusts (`check::OPERATOR`).
    One(Cell),
    /// Copies came from two places: which is meant is not guessed.
    Two(Cell, Cell),
}

/// Where the fetched copies of `pkg` (`publisher/name`) came from. A package fetched here is asked of, updated from
/// and given its requirements by that registry and no other, so a package of the same name on another registry,
/// signed by another key, never takes its place (`utilities/61_godspeed.md` 2).
#[inline(never)]
pub fn origin(ctx: &ServiceContext, pkg: &str) -> Result<CameFrom, Cell> {
    // The package's OWN folder, not the shared list `fetched` builds: that list stops at fixed counts, and a package
    // past them would read as fetched nowhere - which means "ask every registry", the open search this rule exists to
    // close. So every doubt fails closed: a folder that cannot be listed, more versions than are read, and an
    // origin record that names no registry (`?`, which no settings line names) are all refusals, not "nowhere".
    const VERSIONS: usize = 16;
    let mut fs = gs::fs::Fs::new(ctx);
    let mut dir = Path::new();
    dir.push(DIR).push(pkg);
    let mut vers = [[0u8; 32]; VERSIONS];
    let mut vlen = [0usize; VERSIONS];
    let mut nv = 0usize;
    let mut over = false;
    match fs.list_dir(dir.as_str(), |e| {
        if e.is_dir { if nv < VERSIONS { vlen[nv] = copy_into(&mut vers[nv], e.name); nv += 1; } else { over = true; } }
        true
    }) {
        Ok(_) => {}
        Err(gs::Error::NotFound) => return Ok(CameFrom::Nowhere),
        Err(e) => return Err(cell(format_args!("{} could not be listed: {:?}", dir.as_str(), e))),
    }
    if over {
        return Err(cell(format_args!("{} holds more than {} versions, so where it came from is not read: `godspeed remove` some",
            pkg, VERSIONS)));
    }
    let mut one: Option<Cell> = None;
    for k in 0..nv {
        let version = Fetched::s(&vers[k][..vlen[k]]);
        if version.ends_with(".partial") { continue; }
        let mut op = dir;
        op.push("/").push(version).push("/origin");
        let mut ob = [0u8; ORIGIN_MAX];
        let got = fs.read_into(op.as_str(), &mut ob).unwrap_or(0);
        let text = core::str::from_utf8(&ob[..got]).unwrap_or("");
        let operator = text.lines().any(|l| l == "trusted operator");
        let reg = text.lines().find_map(|l| l.strip_prefix("registry ")).and_then(|l| l.split_whitespace().next())
            .unwrap_or(if operator { check::OPERATOR } else { "?" });
        if reg == "?" {
            return Err(cell(format_args!("{} {} has no readable origin record ({}), so where it came from is not known",
                pkg, version, op.as_str())));
        }
        match one {
            None => one = Some(cell(format_args!("{}", reg))),
            Some(a) if a.as_str() == reg => {}
            Some(a) => return Ok(CameFrom::Two(a, cell(format_args!("{}", reg)))),
        }
    }
    Ok(one.map_or(CameFrom::Nowhere, CameFrom::One))
}

/// The versions of one package (`publisher/name`) fetched here, in folder order. `Ok(n)` with the first `n` of `out` filled; `more` is set when
/// there were more than `out` holds.
pub fn fetched(ctx: &ServiceContext, pkg: &str, out: &mut [Fetched; MAX_FETCHED], more: &mut bool) -> Result<usize, gs::Error> {
    let mut n = 0;
    each_fetched(ctx, Some(pkg), more, &mut |f| if let Some(slot) = out.get_mut(n) { *slot = *f; n += 1; })?;
    Ok(n)
}

/// The newest version fetched of each package, from each registry it came from.
pub fn newest(ctx: &ServiceContext, out: &mut [Fetched; MAX_PACKAGES], more: &mut bool) -> Result<usize, gs::Error> {
    let (mut n, mut over) = (0, false);
    each_fetched(ctx, None, more, &mut |f| {
        let same = |o: &Fetched| o.publisher() == f.publisher() && o.name() == f.name() && o.registry() == f.registry();
        match out[..n].iter().position(same) {
            Some(i) => if f.version().parse::<Version>().ok() > out[i].version().parse::<Version>().ok() { out[i] = *f; },
            None if n < MAX_PACKAGES => { out[n] = *f; n += 1; }
            None => over = true,
        }
    })?;
    *more |= over;
    Ok(n)
}

/// Every version fetched here, in folder order, one at a time: each with the registry it came from and its size on disk. `only` a package
/// (`publisher/name`) reads that one's alone (backlog/fixed/198). One at a time because a list of them all has to end somewhere, and what was past
/// its end was not verified, updated or cleaned (backlog/fixed/238).
fn each_fetched(ctx: &ServiceContext, only: Option<&str>, more: &mut bool, each: &mut dyn FnMut(&Fetched)) -> Result<(), gs::Error> {
    let only = only.map(|p| p.split_once('/').unwrap_or((p, "")));
    let mut fs = gs::fs::Fs::new(ctx);
    let mut pubs = [[0u8; 64]; 16];
    let mut pl = [0usize; 16];
    let mut npubs = 0usize;
    match fs.list_dir(DIR, |e| { if e.is_dir { if npubs < 16 { pl[npubs] = copy_into(&mut pubs[npubs], e.name); npubs += 1; } else { *more = true; } } true }) {
        Ok(_) => {}
        Err(gs::Error::NotFound) => return Ok(()),
        Err(e) => return Err(e),
    }
    for i in 0..npubs {
        let publisher = Fetched::s(&pubs[i][..pl[i]]);
        if only.is_some_and(|(p, _)| p != publisher) { continue; }
        let mut dir = Path::new();
        dir.push(DIR).push(publisher);
        let mut names = [[0u8; 64]; MAX_FETCHED];
        let mut nlen = [0usize; MAX_FETCHED];
        let mut nn = 0usize;
        let _ = fs.list_dir(dir.as_str(), |e| { if e.is_dir { if nn < MAX_FETCHED { nlen[nn] = copy_into(&mut names[nn], e.name); nn += 1; } else { *more = true; } } true });
        for j in 0..nn {
            let name = Fetched::s(&names[j][..nlen[j]]);
            if only.is_some_and(|(_, n)| n != name) { continue; }
            let mut d2 = dir;
            d2.push("/").push(name);
            let mut vers = [[0u8; 32]; MAX_FETCHED];
            let mut vlen = [0usize; MAX_FETCHED];
            let mut nv = 0usize;
            let _ = fs.list_dir(d2.as_str(), |e| {
                if !e.is_dir { return true; }
                if nv == MAX_FETCHED { *more = true; return false; }
                vlen[nv] = copy_into(&mut vers[nv], e.name);
                nv += 1;
                true
            });
            for k in 0..nv {
                let version = Fetched::s(&vers[k][..vlen[k]]);
                if version.ends_with(".partial") { continue; }
                let mut f = Fetched::EMPTY;
                f.pl = copy_into(&mut f.publisher, publisher.as_bytes());
                f.nl = copy_into(&mut f.name, name.as_bytes());
                f.vl = copy_into(&mut f.version, version.as_bytes());
                let mut vdir = d2;
                vdir.push("/").push(version);
                let mut bytes = 0u64;
                let _ = fs.list_dir(vdir.as_str(), |e| { bytes += e.size; true });
                f.bytes = bytes;
                let mut op = vdir;
                op.push("/origin");
                let mut ob = [0u8; ORIGIN_MAX];
                let got = fs.read_into(op.as_str(), &mut ob).unwrap_or(0);
                let text = core::str::from_utf8(&ob[..got]).unwrap_or("");
                let operator = text.lines().any(|l| l == "trusted operator");
                let reg = text.lines().find_map(|l| l.strip_prefix("registry ")).and_then(|l| l.split_whitespace().next())
                    .unwrap_or(if operator { check::OPERATOR } else { "?" });
                f.rl = copy_into(&mut f.registry, reg.as_bytes());
                each(&f);
            }
        }
    }
    Ok(())
}

pub(crate) fn size_text(bytes: u64) -> Cell {
    if bytes < 1024 { cell(format_args!("{} B", bytes)) }
    else if bytes < 1024 * 1024 { cell(format_args!("{}.{} KiB", bytes / 1024, bytes % 1024 * 10 / 1024)) }
    else { cell(format_args!("{}.{} MiB", bytes >> 20, (bytes & 0xfffff) * 10 >> 20)) }
}

/// How much of how much, the unit said once when both share it: `2.0 / 9.5 MiB`, `780 B / 9.5 MiB`.
pub(crate) fn of_text(got: u64, total: u64) -> Cell {
    let (g, t) = (size_text(got), size_text(total));
    match (g.as_str().rsplit_once(' '), t.as_str().rsplit_once(' ')) {
        (Some((gn, gu)), Some((_, tu))) if gu == tu => cell(format_args!("{} / {}", gn, t.as_str())),
        _ => cell(format_args!("{} / {}", g.as_str(), t.as_str())),
    }
}

/// `godspeed list fetched`: what has been fetched here. Columns `package version from size state`, `size` in
/// bytes so a pipe can compare it; the count and total are the status note. None is no rows.
pub fn list_fetched(ctx: &ServiceContext, r: &mut Rows) {
    r.columns(&["package", "version", "from", "size", "state"]);
    let (mut n, mut total, mut more) = (0usize, 0u64, false);
    let got = each_fetched(ctx, None, &mut more, &mut |f| {
        let pkg = cell(format_args!("{}/{}", f.publisher(), f.name()));
        let mut iv = [0u8; 24];
        let installed = crate::install::installed_version(ctx, pkg.as_str(), &mut iv).is_some_and(|n| &iv[..n] == f.version().as_bytes());
        r.entry(&[C::S(pkg.as_str()), C::S(f.version()), C::S(f.registry()), C::N(f.bytes),
                  C::S(if installed { "installed" } else { "fetched, not installed" })]);
        n += 1;
        total += f.bytes;
    });
    if let Err(e) = got { return r.fail("fetched", DIR, cell(format_args!("could not be listed: {:?}", e)).as_str()); }
    if n == 0 {
        r.note(format_args!("`godspeed fetch <publisher/name>` fetches and verifies one"));
    } else {
        r.note(format_args!("{} package{}, {}{}", n, if n == 1 { "" } else { "s" }, size_text(total).as_str(),
            if more { MORE } else { "" }));
    }
}

/// `MAJOR.MINOR.PATCH` as numbers, for ordering; anything else orders first.
fn semver(v: &str) -> (u64, u64, u64) {
    let mut it = v.split('.').map(|p| p.parse::<u64>().unwrap_or(0));
    (it.next().unwrap_or(0), it.next().unwrap_or(0), it.next().unwrap_or(0))
}

/// `godspeed cleanup`: what the package manager keeps that nothing uses, listed - and with `delete`, deleted. It
/// cleans ONLY its own store: every fetched copy that is not the installed version of something installed (left by
/// `uninstall`, fetched and never installed, or older than an upgrade), and what an interrupted fetch or save left
/// behind (`.partial` folders, the staging folder of `fetch ... offline`). It never touches the installed version, a
/// `.gsp` file wherever it is - those are the operator's - the registries' trust records, or the settings. The shell
/// lists first and asks; `delete` is sent only after the answer.
#[inline(never)]
pub fn cleanup(ctx: &ServiceContext, r: &mut Rows, delete: bool) {
    let mut more = false;
    let mut fs = gs::fs::Fs::new(ctx);
    r.columns(&["package", "version", "why", "size"]);
    let (mut count, mut total, mut failed) = (0usize, 0u64, 0usize);
    let got = each_fetched(ctx, None, &mut more, &mut |f| {
        let pkg = cell(format_args!("{}/{}", f.publisher(), f.name()));
        let mut iv = [0u8; 24];
        let why = match crate::install::installed_version(ctx, pkg.as_str(), &mut iv) {
            Some(l) if &iv[..l] == f.version().as_bytes() => return,
            Some(l) => {
                let have = core::str::from_utf8(&iv[..l]).unwrap_or("?");
                if semver(f.version()) < semver(have) { cell(format_args!("older than the installed {}", have)) }
                else { cell(format_args!("not the installed version ({})", have)) }
            }
            None => cell(format_args!("not installed")),
        };
        let mut dir = Path::new();
        dir.push(DIR).push(f.publisher()).push("/").push(f.name()).push("/").push(f.version());
        if delete {
            if let Err(e) = fs.delete_all(dir.as_str()) {
                failed += 1;
                r.entry(&[C::S(pkg.as_str()), C::S(f.version()), C::S(cell(format_args!("NOT deleted: {:?}", e)).as_str()), C::N(f.bytes)]);
                return;
            }
        }
        r.entry(&[C::S(pkg.as_str()), C::S(f.version()), C::S(why.as_str()), C::N(f.bytes)]);
        count += 1;
        total += f.bytes;
    });
    if let Err(e) = got { return r.fail("fetched", DIR, cell(format_args!("could not be listed: {:?}", e)).as_str()); }
    // What an interrupted fetch or save left: a `.partial` beside a version, and the staging folder of a save.
    let mut leftovers = 0usize;
    let mut pubs = [[0u8; 64]; 16];
    let mut pl = [0usize; 16];
    let mut np = 0usize;
    let _ = fs.list_dir(DIR, |e| { if e.is_dir && np < 16 { pl[np] = copy_into(&mut pubs[np], e.name); np += 1; } true });
    for i in 0..np {
        let mut d1 = Path::new();
        d1.push(DIR).push(Fetched::s(&pubs[i][..pl[i]]));
        let mut names = [[0u8; 64]; 32];
        let mut nl = [0usize; 32];
        let mut nn = 0usize;
        let _ = fs.list_dir(d1.as_str(), |e| { if e.is_dir && nn < 32 { nl[nn] = copy_into(&mut names[nn], e.name); nn += 1; } true });
        for j in 0..nn {
            let mut d2 = d1;
            d2.push("/").push(Fetched::s(&names[j][..nl[j]]));
            let mut parts = [[0u8; 48]; 8];
            let mut ql = [0usize; 8];
            let mut nq = 0usize;
            let _ = fs.list_dir(d2.as_str(), |e| {
                if e.is_dir && e.name.ends_with(b".partial") && nq < 8 { ql[nq] = copy_into(&mut parts[nq], e.name); nq += 1; }
                true
            });
            for k in 0..nq {
                let mut d3 = d2;
                d3.push("/").push(Fetched::s(&parts[k][..ql[k]]));
                if !delete || fs.delete_all(d3.as_str()).is_ok() {
                    leftovers += 1;
                    r.entry(&[C::S(d3.as_str()), C::S("-"), C::S("left by an interrupted fetch"), C::N(0)]);
                }
            }
        }
    }
    if fs.exists(crate::source::STAGING).unwrap_or(false) && (!delete || fs.delete_all(crate::source::STAGING).is_ok()) {
        leftovers += 1;
        r.entry(&[C::S(crate::source::STAGING), C::S("-"), C::S("left by an interrupted `fetch ... offline`"), C::N(0)]);
    }
    if delete && failed > 0 {
        return r.fail("cleanup", DIR, cell(format_args!("{} copy(ies) could not be deleted; the rest were", failed)).as_str());
    }
    if count == 0 && leftovers == 0 {
        return r.note(format_args!("nothing to clean up: every fetched copy is the installed version. Package files (.gsp) are never touched"));
    }
    r.note(format_args!("{} {} fetched cop{}, {}{}{}. Package files (.gsp) are not touched",
        if delete { "deleted" } else { "would delete" }, count, if count == 1 { "y" } else { "ies" }, size_text(total).as_str(),
        if leftovers > 0 { cell(format_args!(", and {} leftover(s) of an interrupted fetch", leftovers)) } else { Cell::new() }.as_str(),
        if more { "; more are fetched than were read - run it again after" } else { "" }));
}

/// How long a transfer has taken, or about how long is left: `1 s`, then `about 4 s left`, then `done in 7 s`.
/// The estimate is the rate so far, and only once a whole second has passed - a guess from the first chunk would
/// be noise. Seconds, because that is the clock a program is given and the unit a download is felt in. While it
/// runs only the time LEFT is said, so the words stay short on a narrow console - with both times the bar had no
/// room on the T630's 102 columns (2026-10-19), and the shell has drawn it on its own line since; the time taken
/// is said once, at the end.
pub(crate) fn time_text(secs: i64, got: u64, total: u64) -> Cell {
    let secs = secs.max(0) as u64;
    if got >= total { return cell(format_args!("done in {}", duration_text(secs).as_str())); }
    if secs == 0 || got == 0 { return duration_text(secs); }
    let left = secs * (total - got) / got;
    cell(format_args!("about {} left", duration_text(left.max(1)).as_str()))
}

/// A duration as a person reads one: `45 s`, `2 min 5 s`, `1 h 3 min`. `1162 s` was the operator's example of
/// what not to show (2026-10-19).
pub(crate) fn duration_text(secs: u64) -> Cell {
    if secs < 60 { cell(format_args!("{} s", secs)) }
    else if secs < 3600 {
        if secs % 60 == 0 { cell(format_args!("{} min", secs / 60)) } else { cell(format_args!("{} min {} s", secs / 60, secs % 60)) }
    } else { cell(format_args!("{} h {} min", secs / 3600, secs % 3600 / 60)) }
}

/// How fast, in the units the sizes beside it use: `830 KiB/s`, `4.2 MiB/s`. `bytes` in `ms` milliseconds; empty
/// until there is something to divide.
pub(crate) fn rate_text(bytes: u64, ms: u64) -> Cell {
    if ms == 0 || bytes == 0 { return Cell::new(); }
    let per_s = bytes * 1000 / ms;
    if per_s < 1024 { cell(format_args!("{} B/s", per_s)) }
    else if per_s < 1024 * 1024 { cell(format_args!("{} KiB/s", per_s / 1024)) }
    else { cell(format_args!("{}.{} MiB/s", per_s >> 20, (per_s & 0xfffff) * 10 >> 20)) }
}

/// A bar of `width` cells, `filled` of them `#`.
pub(crate) fn bar(filled: usize, width: usize) -> Cell {
    let mut c = Cell::new();
    for i in 0..width { let _ = c.write_str(if i < filled { "#" } else { "-" }); }
    c
}


/// `godspeed verify [<publisher/name>[@version]]`: check fetched copies again from what is on disk, with no
/// network - the signature over the manifest, the manifest against its folder, the contract and the binary
/// against the manifest's digests and sizes. Whether the registry still vouches for the key needs the network
/// (`godspeed list updates` asks it); this is about the bytes on this disk.
#[inline(never)]
pub fn verify(ctx: &ServiceContext, r: &mut Rows, which: Option<&str>) {
    let (only, version) = match which.map(spec) {
        None => (None, None),
        Some(Ok((n, v))) => (Some(cell(format_args!("{}", n))), v.map(|v| cell(format_args!("{}", v)))),
        Some(Err(why)) => return r.fail("usage", which.unwrap_or(""), why),
    };
    let mut more = false;
    let mut checked = 0u32;
    let mut damaged = 0u32;
    r.columns(&["package", "version", "status", "detail"]);
    let got = each_fetched(ctx, only.as_ref().map(|p| p.as_str()), &mut more, &mut |f| {
        if version.as_ref().is_some_and(|v| v.as_str() != f.version()) { return; }
        checked += 1;
        let pkg = cell(format_args!("{}/{}", f.publisher(), f.name()));
        match verify_one(ctx, f) {
            Ok(arch) => r.entry(&[C::S(pkg.as_str()), C::S(f.version()), C::S("intact"), C::S(cell(format_args!(
                "signature, contract and {} binary", arch)).as_str())]),
            Err(why) => { damaged += 1; r.entry(&[C::S(pkg.as_str()), C::S(f.version()), C::S("DAMAGED"), C::S(why.as_str())]); }
        }
    });
    if let Err(e) = got { return r.fail("fetched", DIR, cell(format_args!("could not be listed: {:?}", e)).as_str()); }
    // A damaged copy fails the command, in the list's own shape: the rows say which.
    if damaged > 0 { r.failed_in_place(); }
    if checked == 0 {
        if which.is_some() {
            return r.fail("fetched", which.unwrap_or(""), "not fetched here: `godspeed list fetched` says what is");
        }
        r.note(format_args!("nothing is fetched here"));
        return;
    }
    r.note(format_args!("{} checked, {} damaged; from the disk alone - `godspeed fetch` again replaces a damaged copy once it is removed{}",
        checked, damaged, if more { MORE } else { "" }));
}

/// One fetched version, checked from disk. The architecture of its binary, or what is wrong.
fn verify_one(ctx: &ServiceContext, f: &Fetched) -> Result<&'static str, Cell> {
    crate::check::package(ctx, f.publisher(), f.name(), f.version(), None, &mut |_, _| true)
        .map(|c| c.arch)
        .map_err(|why| cell(format_args!("{}", why.as_str())))
}

/// `godspeed list updates`, for the fetched packages from one registry: the newest version each has there,
/// against the newest fetched here. Rows only for packages from `ready`'s registry; the caller runs this
/// once per registry the fetched packages came from.
#[inline(never)]
pub fn updates(ctx: &ServiceContext, r: &mut Rows, ready: &Ready<'_>, roots: &Roots, all: &[Fetched]) {
    let all = &all[..all.len().min(MAX_PACKAGES)];
    let mut docs = Docs::new();
    let base = ready.url.base;
    on_registry(ctx, r, ready, roots, |s, r| {
        let mut iso = [0u8; 20];
        let v = chain::verify(ctx, s, base, &ready.reg, chain::iso(ready.now, &mut iso), &mut docs)?;
        let mut answers: [(usize, Option<Version>, u8); MAX_PACKAGES] = [(0, None, 0); MAX_PACKAGES];
        let mut na = 0usize;
        for i in 0..all.len() {
            if all[i].registry() != ready.reg.name { continue; }
            let full = cell(format_args!("{}/{}", all[i].publisher(), all[i].name()));
            let Ok(name) = PackageName::parse(full.as_str()) else { continue };
            let mut ibuf = [0u8; INDEX_MAX];
            let (latest, state) = match index_text(ctx, s, base, &v, &name, &mut ibuf)? {
                None => (None, 1u8),
                Some(text) => {
                    let mut rels = Releases::new();
                    match meta::index(text, &mut rels) {
                        Ok(idx) => (idx.latest().map(|l| l.version), 0u8),
                        Err(_) => (None, 2u8),
                    }
                }
            };
            answers[na] = (i, latest, state);
            na += 1;
        }
        r.columns(&["package", "have", "latest", "status"]);
        for &(i, latest, state) in answers.iter().take(na) {
            let f = &all[i];
            let label = cell(format_args!("{}/{}", f.publisher(), f.name()));
            match (state, latest) {
                (1, _) => r.entry(&[C::S(label.as_str()), C::S(f.version()), C::S("-"),
                    C::S(cell(format_args!("{} no longer lists it", ready.reg.name)).as_str())]),
                (2, _) | (_, None) => r.entry(&[C::S(label.as_str()), C::S(f.version()), C::S("-"), C::S("its index on the registry does not read")]),
                (_, Some(l)) => {
                    let lt = cell(format_args!("{}", l));
                    let newer = f.version().parse::<Version>().map(|h| l > h).unwrap_or(false);
                    let st = if newer {
                        cell(format_args!("newer on {}: `godspeed fetch {}`", ready.reg.name, label.as_str()))
                    } else {
                        cell(format_args!("up to date on {}", ready.reg.name))
                    };
                    r.entry(&[C::S(label.as_str()), C::S(f.version()), C::S(lt.as_str()), C::S(st.as_str())]);
                }
            }
        }
        chain_note(r, &v, "");
        Ok(())
    });
}

/// `godspeed remove <publisher/name>[@version]`: delete a fetched copy, one version or every one. Nothing of
/// the package's own data is touched: a fetched package has run nowhere, so it has none.
/// `godspeed uninstall <pkg> purge`, after the uninstall: every fetched version deleted. None fetched is not a
/// failure here - nothing is left, which is what was asked.
pub fn purge_fetched(ctx: &ServiceContext, r: &mut Rows, pkg: &str) {
    let Ok((name, _)) = spec(pkg) else { return r.fail("usage", pkg, "a package is publisher/name") };
    let mut dir = Path::new();
    dir.push(DIR).push(name.publisher()).push("/").push(name.name());
    match gs::fs::Fs::new(ctx).exists(dir.as_str()) {
        Ok(true) => remove(ctx, r, pkg),
        Ok(false) => r.row("removed", "nothing", "no fetched copy was here"),
        Err(e) => r.fail("fetched", pkg, cell(format_args!("could not be checked: {:?}", e)).as_str()),
    }
}

pub fn remove(ctx: &ServiceContext, r: &mut Rows, which: &str) {
    let (name, version) = match spec(which) {
        Ok(x) => x,
        Err(why) => return r.fail("usage", which, why),
    };
    let mut fs = gs::fs::Fs::new(ctx);
    let mut dir = Path::new();
    dir.push(DIR).push(name.publisher()).push("/").push(name.name());
    let mut target = dir;
    if let Some(v) = version {
        let vt = cell(format_args!("{}", v));
        target.push("/").push(vt.as_str());
    }
    // An installed copy is the one the supervisor starts at boot: uninstall it first.
    let mut iv = [0u8; 24];
    let pkg = cell(format_args!("{}", name));
    if let Some(n) = crate::install::installed_version(ctx, pkg.as_str(), &mut iv) {
        let vt = version.map(|v| cell(format_args!("{}", v)));
        if vt.as_ref().is_none_or(|v| v.as_str().as_bytes() == &iv[..n]) {
            return r.fail("installed", which, "it is installed: `godspeed uninstall` it first");
        }
    }
    match fs.exists(target.as_str()) {
        Ok(true) => {}
        Ok(false) => return r.fail("fetched", which, "not fetched here: `godspeed list fetched` says what is"),
        Err(e) => return r.fail("fetched", which, cell(format_args!("could not be checked: {:?}", e)).as_str()),
    }
    if let Err(e) = fs.delete_all(target.as_str()) {
        return r.fail("removed", target.as_str(), cell(format_args!("{:?} - {}", e, fs.reason())).as_str());
    }
    // Empty folders above it go too, so a listing shows only what is there.
    let empty = |p: &str, fs: &mut gs::fs::Fs<'_>| {
        let mut any = false;
        let _ = fs.list_dir(p, |_| { any = true; false });
        if !any { let _ = fs.delete(p); }
    };
    if version.is_some() { empty(dir.as_str(), &mut fs); }
    let mut pubdir = Path::new();
    pubdir.push(DIR).push(name.publisher());
    empty(pubdir.as_str(), &mut fs);
    r.row("removed", target.as_str(), "the fetched copy, and nothing else: a package's own data is not kept here");
}
