// SPDX-License-Identifier: Apache-2.0
//! `osdev service-file <service> --board <board>`: one built-in service, built and packed as a signed `.gsp` for
//! `restart <service> with <file>.gsp` on a development image (CLAUDE.md 14.1, backlog/fixed/149).
//!
//! The binary is trimmed exactly as the supervisor's build script trims the one it embeds, and the contract is the
//! service's own from this tree. The key is the DEVELOPMENT key, a file outside the repository that signs nothing
//! else: `GODSPEED_DEVELOPMENT_KEY_FILE`, or `godspeed-development/godspeed/signing-key.toml` under the user's
//! configuration folder.

use std::path::{Path, PathBuf};

use godspeed_package::{gsp, Arch, ManifestSignature, Sha256Digest};

include!("trim_elf.rs");

/// The publisher a replacement names (`BUILT_IN`, services/godspeed-pm/src/check.rs).
const PUBLISHER: &str = "built-in";
/// The largest image the supervisor holds (`IMAGE_MAX`, services/supervisor/src/installed.rs).
const IMAGE_MAX: usize = 2 * 1024 * 1024;
/// The longest contract the supervisor reads from one (`BUILT_IN_CONTRACT_MAX`, services/godspeed-pm/src/check.rs).
const CONTRACT_MAX: usize = 8 * 1024;

fn fail(why: String) -> ! {
    eprintln!("service-file: {why}");
    std::process::exit(1)
}

fn key_file(var: &str, folder: &str) -> PathBuf {
    if let Some(p) = std::env::var_os(var) { return p.into(); }
    let base = std::env::var_os("APPDATA").or_else(|| std::env::var_os("XDG_CONFIG_HOME")).map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| Path::new(&h).join(".config")))
        .unwrap_or_else(|| fail(format!("no configuration folder: set {var}")));
    base.join(folder).join("godspeed").join("signing-key.toml")
}

/// The secret half. Never printed, and an error names the file and not what is in it.
fn seed() -> [u8; 32] { seed_in("GODSPEED_DEVELOPMENT_KEY_FILE", "godspeed-development") }

fn seed_in(var: &str, folder: &str) -> [u8; 32] {
    let path = key_file(var, folder);
    let bad = || -> ! { fail(format!("{} is not a signing key file", path.display())) };
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| fail(format!("no key at {} ({e}) - utilities/12_restart.md says how to make one for development, and utilities/74_os.md one for system releases", path.display())));
    let table: toml::Table = text.parse().unwrap_or_else(|_| bad());
    let hex = table.get("secret").and_then(|v| v.as_str()).unwrap_or_else(|| bad());
    if hex.len() != 64 || !hex.is_ascii() { bad() }
    let mut out = [0u8; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap_or_else(|_| bad());
    }
    out
}

/// A `.gsp` holding `image` as the built-in `service`, signed with `seed`.
pub fn pack(seed: &[u8; 32], service: &str, version: &str, contract: &[u8], arch: Arch, image: &[u8]) -> Vec<u8> {
    let manifest = format!(
        "format = 1\n\n[package]\nname = \"{PUBLISHER}/{service}\"\nversion = \"{version}\"\nkind = \"service\"\n\n\
         [os]\nrelease = \"{}\"\n\n[contract]\ndigest = \"{}\"\n\n[[artifact]]\narch = \"{}\"\nsize = {}\ndigest = \"{}\"\n",
        env!("CARGO_PKG_VERSION"), Sha256Digest::of(contract), arch.as_str(), image.len(), Sha256Digest::of(image));
    let mut sig = String::new();
    ManifestSignature::sign(seed, manifest.as_bytes()).write(&mut sig).unwrap_or_else(|e| fail(format!("the signature: {e}")));

    let dir = format!("packages/{PUBLISHER}/{service}/{version}/");
    let names = ["manifest.toml", "manifest.sig", godspeed_package::CONTRACT_FILE, arch.artifact_file()].map(|f| format!("{dir}{f}"));
    let mut out = Vec::new();
    gsp::write(&mut out, &[(&names[0], manifest.as_bytes()), (&names[1], sig.as_bytes()), (&names[2], contract), (&names[3], image)])
        .unwrap_or_else(|e| fail(format!("the file: {e}")));
    out
}

/// What a system built from this tree calls itself: the release, and the commit.
pub fn system_version() -> String {
    let sha = std::process::Command::new("git").args(["rev-parse", "--short=8", "HEAD"]).output().ok().filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_else(|| fail("git does not say which commit this is".into()));
    format!("{}+{sha}", env!("CARGO_PKG_VERSION"))
}

/// A `.gsp` holding the system `image`, signed with `seed`.
pub fn pack_system(seed: &[u8; 32], version: &str, arch: &str, image: &[u8]) -> Vec<u8> {
    use godspeed_bootvol::release::{Release, IMAGE, MANIFEST, SIGNATURE};
    let version = godspeed_bootvol::Version::new(version).unwrap_or_else(|| fail(format!("a drive's menu cannot show the version {version}")));
    let arch = ["x86_64", "aarch64", "armv7a", "riscv64"].into_iter().find(|a| *a == arch).unwrap_or_else(|| fail(format!("no system is for {arch}")));
    let (mut manifest, mut sig) = (String::new(), String::new());
    Release { version, arch, bytes: image.len() as u32, digest: Sha256Digest::of(image).0 }.write(&mut manifest).expect("a text");
    ManifestSignature::sign(seed, manifest.as_bytes()).write(&mut sig).unwrap_or_else(|e| fail(format!("the signature: {e}")));
    let mut out = Vec::new();
    gsp::write(&mut out, &[(MANIFEST, manifest.as_bytes()), (SIGNATURE, sig.as_bytes()), (IMAGE, image)]).unwrap_or_else(|e| fail(format!("the file: {e}")));
    out
}

/// `osdev system-file <kernel>`. The key is the SYSTEM key, which signs nothing else: `GODSPEED_SYSTEM_KEY_FILE`, or
/// `godspeed-system/godspeed/signing-key.toml` under the user's configuration folder.
pub fn system_cmd(kernel: &str, out: &str, development: bool, registry: Option<&str>) {
    let image = std::fs::read(kernel).unwrap_or_else(|e| fail(format!("{kernel}: {e}")));
    let arch = godspeed_bootvol::release::arch_of(&image).unwrap_or_else(|| fail(format!("{kernel} is not a system for any machine")));
    let version = system_version();
    // A file that was built from another commit would be signed as something it is not.
    if !image.windows(version.len()).any(|w| w == version.as_bytes()) { fail(format!("{kernel} does not say that it is {version}: build it again from this commit")) }
    // Words that only the development shell holds (`scripts/board.py` looks for the same).
    const MARK: &[u8] = b"development image - every service is this image's own";
    if !development && image.windows(MARK.len()).any(|w| w == MARK) { fail(format!("{kernel} is a development image, whose services can be replaced: build it without --development, or sign it with --development to try it")) }
    let file = pack_system(&seed_in("GODSPEED_SYSTEM_KEY_FILE", "godspeed-system"), &version, arch, &image);
    std::fs::write(out, &file).unwrap_or_else(|e| fail(format!("{out}: {e}")));
    println!("system-file: {out} ({} bytes), GodspeedOS {version} for {arch}", file.len());
    if let Some(r) = registry {
        let at = publish_system(std::path::Path::new(r), &version, arch, &file).unwrap_or_else(|e| fail(format!("{r}: {e}")));
        println!("system-file: {at} is the newest in {r}");
    }
}

/// Puts a system file in a registry's folder: `system/<arch>/<version>.gsp`, with a `-` for the `+`, and then `latest`, one line, so that it never names
/// a file that is not there. Gives the file's name.
pub fn publish_system(registry: &std::path::Path, version: &str, arch: &str, file: &[u8]) -> std::io::Result<String> {
    let folder = registry.join("system").join(arch);
    std::fs::create_dir_all(&folder)?;
    let name = format!("{}.gsp", version.replace('+', "-"));
    std::fs::write(folder.join(&name), file)?;
    std::fs::write(folder.join("latest"), format!("{version}\n"))?;
    Ok(format!("system/{arch}/{name}"))
}

/// What `tests/stuck` can do in a service's place (`HOW` there).
pub const STUCK: [&str; 4] = ["deaf", "mute", "wrong", "late"];

/// The one stand-in that is the service itself: `net-stack` built to spoil frames both ways (its `badnet.rs`).
const BAD_NETWORK: &str = "bad-network";

/// `stuck`: pack `tests/stuck` under the service's name and contract instead of the service, misbehaving that way.
pub fn cmd(service: &str, board: &str, stuck: Option<&str>) -> PathBuf {
    let bad_network = stuck == Some(BAD_NETWORK) && service == "net-stack";
    if let Some(how) = stuck.filter(|h| !STUCK.contains(h) && !bad_network) {
        fail(format!("--stuck takes one of {}, or {BAD_NETWORK} for net-stack, not `{how}`", STUCK.join(", ")))
    }
    let krate = if stuck.is_some() && !bad_network { "stuck" } else { service };
    let (arch, triple) = match board {
        "x86" => ("x86_64", "x86_64-unknown-none"),
        "pi2" => ("armv7a", "armv7a-none-eabi"),
        "pi4" => ("aarch64", "aarch64-unknown-none"),
        "visionfive" => ("riscv64", "riscv64imac-unknown-none-elf"),
        _ => fail(format!("unknown board `{board}`: x86, pi2, pi4 or visionfive")),
    };
    let arch = Arch::ALL.into_iter().find(|a| triple.starts_with(a.as_str()))
        .unwrap_or_else(|| fail(format!("the package format names no {arch}")));
    let contract_path = ["services", "examples"].iter()
        .map(|d| Path::new(d).join(service).join("contracts").join(format!("{service}.toml")))
        .find(|p| p.exists())
        .unwrap_or_else(|| fail(format!("no contract for `{service}` under services/ or examples/ - run this in the repository, for a built-in service")));
    let contract = std::fs::read(&contract_path).unwrap_or_else(|e| fail(format!("{}: {e}", contract_path.display())));
    if contract.len() > CONTRACT_MAX { fail(format!("{} is {} bytes, and the supervisor reads at most {CONTRACT_MAX}", contract_path.display(), contract.len())) }
    let table: toml::Table = String::from_utf8_lossy(&contract).parse().unwrap_or_else(|e| fail(format!("{}: {e}", contract_path.display())));
    let version = table.get("version").and_then(|v| v.as_str()).unwrap_or_else(|| fail("the contract has no version".into()));

    // The key goes to the build as well: a shell built without it would come up with no command to replace it again.
    let seed = seed();
    let public = ManifestSignature::public_key(&seed).to_string();
    let ok = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", krate, "--target", triple])
        .args(if bad_network { &["--features", BAD_NETWORK][..] } else { &[] })
        .env("GODSPEED_STUCK", stuck.unwrap_or("mute"))
        .env("GODSPEED_DEVELOPMENT_KEY", &public)
        .status().unwrap_or_else(|e| fail(format!("cargo did not run: {e}"))).success();
    if !ok { fail(format!("{krate} did not build")) }
    let elf = Path::new("target").join(triple).join("release").join(krate);
    let bytes = std::fs::read(&elf).unwrap_or_else(|e| fail(format!("{}: {e}", elf.display())));
    let image = trim_elf(&bytes).unwrap_or_else(|why| fail(format!("{}: {why}", elf.display())));
    if image.len() > IMAGE_MAX { fail(format!("{service} is {} bytes, and the supervisor holds at most {IMAGE_MAX}", image.len())) }

    let out = pack(&seed, service, version, &contract, arch, &image);
    let file = match stuck { Some(how) => format!("{service}-{how}.gsp"), None => format!("{service}.gsp") };
    let to = Path::new("build").join("services").join(board).join(&file);
    std::fs::create_dir_all(to.parent().unwrap()).and_then(|()| std::fs::write(&to, &out))
        .unwrap_or_else(|e| fail(format!("{}: {e}", to.display())));
    println!("service-file: {} ({} bytes), for {board}", to.display(), out.len());
    println!("  on the board:  restart {service} with {file}");
    to
}

#[cfg(test)]
mod trim_tests {
    use super::trim_elf;

    /// A linked program's shape, in the class asked for: two loaded segments, each on a page of the file, a loaded one
    /// with no bytes (BSS), a note about the second one's middle, and a stack marker about nothing.
    fn sample(wide: bool) -> Vec<u8> {
        let (ehdr, phdr) = if wide { (64usize, 56usize) } else { (52, 32) };
        let mut b = vec![0u8; 0x2000 + 700];
        b[..6].copy_from_slice(&[0x7f, b'E', b'L', b'F', if wide { 2 } else { 1 }, 1]);
        let word = |b: &mut Vec<u8>, at: usize, v: u64| { let n = if wide { 8 } else { 4 }; b[at..at + n].copy_from_slice(&v.to_le_bytes()[..n]); };
        word(&mut b, if wide { 0x20 } else { 0x1C }, ehdr as u64);
        word(&mut b, if wide { 0x28 } else { 0x20 }, 0x2222);
        let sizes = if wide { 0x36 } else { 0x2A };
        b[sizes] = phdr as u8;
        b[sizes + 2] = 5;
        for (i, (kind, off, size)) in [(1u8, 0x1000u64, 900u64), (1, 0x2000, 600), (1, 0x2258, 0), (4, 0x2010, 16), (7, 0x9000, 0)].into_iter().enumerate() {
            let ph = ehdr + i * phdr;
            b[ph] = kind;
            word(&mut b, ph + if wide { 8 } else { 4 }, off);
            word(&mut b, ph + if wide { 0x20 } else { 0x10 }, size);
            word(&mut b, ph + if wide { 0x30 } else { 0x1C }, 0x1000);
        }
        for i in 0..900 { b[0x1000 + i] = (i % 251) as u8; }
        for i in 0..600 { b[0x2000 + i] = (i % 241) as u8 ^ 0x80; }
        b
    }

    fn segments(b: &[u8], wide: bool) -> Vec<Vec<u8>> {
        let (ehdr, phdr) = if wide { (64usize, 56usize) } else { (52, 32) };
        let word = |at: usize| { let n = if wide { 8 } else { 4 }; let mut v = [0u8; 8]; v[..n].copy_from_slice(&b[at..at + n]); u64::from_le_bytes(v) as usize };
        (0..5).map(|i| {
            let ph = ehdr + i * phdr;
            let (off, size) = (word(ph + if wide { 8 } else { 4 }), word(ph + if wide { 0x20 } else { 0x10 }));
            if size == 0 { Vec::new() } else { b[off..off + size].to_vec() }
        }).collect()
    }

    #[test]
    fn every_segment_keeps_its_bytes_and_the_gaps_go() {
        for wide in [false, true] {
            let whole = sample(wide);
            let slim = trim_elf(&whole).unwrap();
            assert_eq!(segments(&slim, wide), segments(&whole, wide));
            let headers = if wide { 64 + 5 * 56 } else { 52 + 5 * 32 };
            assert_eq!(slim.len(), headers + 900 + 600);
            assert_eq!(trim_elf(&slim).unwrap(), slim, "trimming twice changes nothing");
        }
    }

    #[test]
    fn a_segment_past_the_end_is_refused() {
        for wide in [false, true] {
            let whole = sample(wide);
            assert!(trim_elf(&whole[..0x2100]).is_err());
            assert!(trim_elf(&whole[..80]).is_err());
        }
    }
}
