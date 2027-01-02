// SPDX-License-Identifier: Apache-2.0
fn main() {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    // services/fs -> services/ -> workspace root
    let workspace = std::path::Path::new(&manifest)
        .parent().unwrap()
        .parent().unwrap();
    let ld = workspace.join("services").join("user.ld");
    println!("cargo:rustc-link-arg=-T{}", ld.display());
    println!("cargo:rerun-if-changed={}", ld.display());
    println!("cargo:rustc-link-arg=--entry=service_main");

    // The public half of the key that system releases are signed with (`os upgrade`). Without it a build takes none.
    println!("cargo:rerun-if-env-changed=GODSPEED_SYSTEM_KEY");
    // What the running system is called in a drive's menu: the commit that the shell shows, stamped the same way (`services/shell/build.rs`).
    let sha = std::process::Command::new("git").args(["rev-parse", "--short=8", "HEAD"]).current_dir(workspace).output().ok()
        .filter(|o| o.status.success()).and_then(|o| String::from_utf8(o.stdout).ok()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_string());
    println!("cargo:rustc-env=GODSPEED_GIT_SHA={sha}");
    println!("cargo:rerun-if-changed={}", workspace.join(".git/logs/HEAD").display());
}
