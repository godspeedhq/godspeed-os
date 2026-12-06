// SPDX-License-Identifier: GPL-2.0-only
fn main() {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    // services/block-driver -> services/ -> workspace root
    let workspace = std::path::Path::new(&manifest)
        .parent().unwrap()
        .parent().unwrap();
    let ld = workspace.join("services").join("user.ld");
    println!("cargo:rustc-link-arg=-T{}", ld.display());
    println!("cargo:rerun-if-changed={}", ld.display());
    println!("cargo:rustc-link-arg=--entry=service_main");

    // (WHICH STORAGE THIS BOARD HAS was answered here until 2026-12-06, from the instruction set: a USB stick
    // behind `dwc2` on arm, behind `xhci` on aarch64 and riscv64, AHCI on x86 - a cfg and a host name compiled in.
    // The service now decides at run time by what it was GRANTED: a SATA controller's registers, or a USB host the
    // supervisor gives it while that host reports a disk (`src/main.rs`, `service_main`). No board word is left.)
}
