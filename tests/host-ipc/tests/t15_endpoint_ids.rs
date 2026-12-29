// SPDX-License-Identifier: GPL-2.0-only
//! t15: the endpoint-id allocator, `ipc::alloc_endpoint_id` and `free_endpoint_id`, as they ship.
//!
//! MISCIS-Lean models it (`MISCIS/Proofs/Bounds.lean`): ids start at 100, a freed id is reused before the counter
//! moves (last freed, first reused), reserved ids and the delegated band are never put on the free list, and a
//! free list of 128 drops what does not fit. From that it proves the counter stays within `100 + L` when at most
//! `L` ids are out at once (`endpoint_ids_bounded`, so the panic at 4096 cannot be reached) and that nothing is
//! dropped while `L <= 128` (`never_drops`). This runs the real code through the same steps.
//!
//! The counter and the free list are process-wide, so the scenarios run in sequence in one test.

use host_ipc::ipc::{alloc_endpoint_id, free_endpoint_id, EndpointId};

fn alloc() -> u64 { alloc_endpoint_id().0 }
fn free(id: u64) { free_endpoint_id(EndpointId(id)) }

#[test]
fn t15_endpoint_ids() {
    // a. The counter starts at 100 and climbs while the list is empty.
    assert_eq!(alloc(), 100);
    assert_eq!(alloc(), 101);
    assert_eq!(alloc(), 102);

    // b. A freed id comes back before the counter moves, the last freed first (`reuse`).
    free(101);
    free(100);
    assert_eq!(alloc(), 100);
    assert_eq!(alloc(), 101);
    assert_eq!(alloc(), 103, "with the list empty again, the counter moves on");

    // c. A reserved id (below 100) and a delegated one (4096 and up) are never put on the list.
    free(5);
    free(99);
    free(4096);
    free(5000);
    assert_eq!(alloc(), 104, "none of them came back");

    // Hand everything back: 100..=104 are out.
    for id in 100..=104 { free(id); }

    // d. `endpoint_ids_bounded`: churn with at most L ids out. L = 96, the routing table's size.
    const L: usize = 96;
    let mut out: Vec<u64> = Vec::new();
    let mut seen_max = 0u64;
    let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
    for _ in 0..20_000 {
        x ^= x << 13; x ^= x >> 7; x ^= x << 17; // xorshift: allocate or free, by turns of chance
        if out.is_empty() || (out.len() < L && x % 2 == 0) {
            let id = alloc();
            assert!(!out.contains(&id), "id {id} handed out twice");
            seen_max = seen_max.max(id);
            out.push(id);
        } else {
            let k = (x as usize / 2) % out.len();
            free(out.swap_remove(k));
        }
    }
    assert!(seen_max < 100 + L as u64, "the counter reached {seen_max}, past 100 + L");
    for id in out.drain(..) { free(id); }

    // e. `never_drops`: 128 out, all freed, all reused - no fresh id. The counter only climbs, so an id above every
    // id seen so far is a fresh one.
    let mut max_seen = seen_max.max(104);
    let ids: Vec<u64> = (0..128).map(|_| alloc()).collect();
    max_seen = max_seen.max(*ids.iter().max().unwrap());
    for &id in &ids { free(id); }
    let again: Vec<u64> = (0..128).map(|_| alloc()).collect();
    assert!(again.iter().all(|id| *id <= max_seen), "128 frees, 128 reuses, no fresh id");
    for &id in &again { free(id); }

    // And past the proof's bound: with 129 out, the 129th freed has no room and is dropped (the model's `drop`
    // step). It is not lost for good - the counter hands out a fresh id instead - but the list holds 128.
    let ids: Vec<u64> = (0..129).map(|_| alloc()).collect();
    max_seen = max_seen.max(*ids.iter().max().unwrap());
    for &id in &ids { free(id); }
    let again: Vec<u64> = (0..129).map(|_| alloc()).collect();
    assert_eq!(again.iter().filter(|id| **id > max_seen).count(), 1, "exactly one fresh id: one free was dropped");
}

/// `Ipc.init`, MISCIS-Lean's boot state: no endpoint live, every queue empty, no task blocked sending or awaiting
/// a reply. The kernel's routing table is a zeroed static (`routing::init` does nothing), so this is what zero
/// means to the code that reads it.
#[test]
fn t15_routing_boots_empty() {
    use host_ipc::ipc::routing;
    use host_ipc::task::scheduler::MAX_TASKS;
    routing::init();
    assert_eq!(routing::count_live_endpoints(), 0);
    for id in [0u64, 1, 100, 101, 4095] {
        assert_eq!(routing::endpoint_queue_depth(EndpointId(id)), 0, "endpoint {id} has a queue at boot");
        assert!(host_ipc::by_value::enqueue(EndpointId(id), host_ipc::msg(1, 300), host_ipc::g(0), None).is_err(),
                "endpoint {id} took a message at boot");
    }
    for slot in 0..MAX_TASKS {
        assert!(!routing::is_blocked_sending(slot), "slot {slot} blocked sending at boot");
        assert_eq!(routing::call_await_endpoint(slot), 0, "slot {slot} awaiting a reply at boot");
    }
}
