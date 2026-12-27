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
const IMAGE_MAX: usize = 1024 * 1024;
/// The longest contract the supervisor reads from one (`BUILT_IN_CONTRACT_MAX`, services/godspeed-pm/src/check.rs).
const CONTRACT_MAX: usize = 8 * 1024;

fn fail(why: String) -> ! {
    eprintln!("service-file: {why}");
    std::process::exit(1)
}

fn key_file() -> PathBuf {
    if let Some(p) = std::env::var_os("GODSPEED_DEVELOPMENT_KEY_FILE") { return p.into(); }
    let base = std::env::var_os("APPDATA").or_else(|| std::env::var_os("XDG_CONFIG_HOME")).map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| Path::new(&h).join(".config")))
        .unwrap_or_else(|| fail("no configuration folder: set GODSPEED_DEVELOPMENT_KEY_FILE".into()));
    base.join("godspeed-development").join("godspeed").join("signing-key.toml")
}

/// The secret half. Never printed, and an error names the file and not what is in it.
fn seed() -> [u8; 32] {
    let path = key_file();
    let bad = || -> ! { fail(format!("{} is not a signing key file", path.display())) };
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| fail(format!("no development key at {} ({e}) - utilities/12_restart.md says how to make one", path.display())));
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
