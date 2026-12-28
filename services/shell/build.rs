// SPDX-License-Identifier: Apache-2.0
fn main() {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let workspace = std::path::Path::new(&manifest)
        .parent().unwrap()
        .parent().unwrap();
    let ld = workspace.join("services").join("user.ld");
    println!("cargo:rustc-link-arg=-T{}", ld.display());
    println!("cargo:rerun-if-changed={}", ld.display());
    println!("cargo:rustc-link-arg=--entry=service_main");

    // A DEVELOPMENT IMAGE (CLAUDE.md 14.1, backlog/fixed/149): the public half of the developer's key, and with it the
    // commands that replace a built-in. Given by `scripts/board.py --development`; without it neither is compiled.
    println!("cargo:rerun-if-env-changed=GODSPEED_DEVELOPMENT_KEY");
    println!("cargo::rustc-check-cfg=cfg(development, values(none()))");
    if std::env::var("GODSPEED_DEVELOPMENT_KEY").is_ok_and(|k| !k.is_empty()) {
        println!("cargo:rustc-cfg=development");
    }

    // Stamp the short git commit SHA into the build so the `version` command can report the exact
    // build (e.g. "GodspeedOS 0.3.0 (a1b2c3d)"). Best-effort: a checkout with no git, or a build
    // from a tarball, reports "unknown". `.git/logs/HEAD` is appended on every commit/checkout, so
    // watching it re-runs this and refreshes the SHA when HEAD moves.
    //
    // `--short=8` with the length spelled out, and the kernel's stamp (`kernel/build.rs`) matches.
    // A bare `--short` auto-sizes to the shortest prefix unambiguous in the repository it runs
    // against, so the width follows the CLONE rather than the commit: a shallow CI checkout prints
    // 7, a full clone prints 8. `version` and the kernel's boot line are meant to be the same fact
    // stated twice, so neither may vary by how the tree was fetched.
    let sha = std::process::Command::new("git")
        .args(["rev-parse", "--short=8", "HEAD"])
        .current_dir(workspace)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_string());
    println!("cargo:rustc-env=GODSPEED_GIT_SHA={}", sha);

    // THE PROJECT'S NAME FOR THIS ARCHITECTURE, derived rather than listed.
    //
    // `CARGO_CFG_TARGET_ARCH` is already the answer for every target that exists or ever will, so
    // there is no arch list here and a new port needs no edit - it reports its real name the day it
    // first builds. One rename: Rust calls 32-bit ARMv7 `arm`, and this project calls it **arm32**
    // everywhere else - 95 boot lines in `kernel/src/arch/arm/` print `arm32:`, plus
    // `docs/multi-arch.md`, `docs/arm32-status.md` and the README.
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_else(|_| "unknown".into());
    let arch = if arch == "arm" { "arm32".to_string() } else { arch };
    println!("cargo:rustc-env=GODSPEED_ARCH={arch}");

    // A HARDWARE TEST'S STEPS, as one command. `board.py <board> --card <script>` names a gsh script, and that image
    // alone has a `card` command that runs it (`library_script`), so nobody types the steps on a board. Every other
    // build bakes an empty file, and has no such command.
    println!("cargo:rerun-if-env-changed=GODSPEED_CARD");
    let card = match std::env::var("GODSPEED_CARD") {
        Ok(path) if !path.is_empty() => {
            println!("cargo:rerun-if-changed={path}");
            std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("GODSPEED_CARD={path}: {e}"))
        }
        _ => String::new(),
    };
    std::fs::write(std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("card.gsh"), card).unwrap();

    // WHAT THIS IMAGE IS MADE OF (`about sbom`): this architecture's lines of `sbom.txt`, which `scripts/sbom.py` makes
    // and every build checks. What only a `--remote` image holds is kept only in one.
    println!("cargo:rerun-if-changed=sbom.txt");
    println!("cargo:rerun-if-env-changed=GODSPEED_REMOTE");
    let remote = std::env::var("GODSPEED_REMOTE").is_ok_and(|v| !v.is_empty());
    let target = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap();
    let mut parts = String::new();
    for line in std::fs::read_to_string("sbom.txt").expect("services/shell/sbom.txt").lines() {
        if line.starts_with('#') { continue; }
        let f: Vec<&str> = line.splitn(6, '|').collect();
        let [name, version, licence, kind, arches, notice] = f[..] else { panic!("sbom.txt: not six fields: {line}") };
        let (arches, only_remote) = match arches.strip_suffix("+remote") { Some(a) => (a, true), None => (arches, false) };
        if arches.split(',').any(|a| a == target) && (remote || !only_remote) {
            parts.push_str(&format!("{name}|{version}|{licence}|{kind}|{notice}\n"));
        }
    }
    std::fs::write(std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("sbom.txt"), parts).unwrap();
    let git_log = workspace.join(".git").join("logs").join("HEAD");
    if git_log.exists() {
        println!("cargo:rerun-if-changed={}", git_log.display());
    }
}
