// SPDX-License-Identifier: GPL-2.0-only
// The REAL name directory when it is full (kernel/src/ipc/names.rs). Its own process, because the
// directory is one global table and a full one would starve every other test sharing it.
use host_ipc::ipc::endpoint::EndpointId;
use host_ipc::ipc::names;

fn ep(n: u64) -> EndpointId { EndpointId(n) }

#[test]
fn a_full_directory_keeps_what_it_holds() {
    let held: Vec<String> = (0..128).map(|i| format!("z-{i}")).collect();
    for (i, n) in held.iter().enumerate() {
        assert!(names::register(n, ep(7000 + i as u64)), "{n} was refused by a directory with room");
        assert!(names::lookup(n).is_some(), "{n} did not fit in an empty directory of 128");
    }
    // A refusal is SAID to the caller, which refuses the spawn rather than run a service nobody can find.
    assert!(!names::register("z-overflow", ep(7999)), "the 129th name was reported as registered");
    assert_eq!(names::lookup("z-overflow"), None, "the 129th name has no room");
    // Re-pointing a name already held needs no new entry, so a full directory still allows it (a respawn).
    assert!(names::register("z-5", ep(7500)), "a respawn could not re-point its own name in a full directory");
    assert_eq!(names::lookup("z-5"), Some(ep(7500)));
    for n in &held { assert!(names::lookup(n).is_some(), "a full table lost {n}"); }
    // ...and a freed entry is reused.
    names::unregister("z-0");
    assert!(names::register("z-overflow", ep(7999)));
    assert_eq!(names::lookup("z-overflow"), Some(ep(7999)));
}
