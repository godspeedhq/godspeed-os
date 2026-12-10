// SPDX-License-Identifier: GPL-2.0-only
//! t16: installing a delivered message's capabilities, `ipc::receive::install`, as it ships.
//!
//! MISCIS-Lean's `Step.transferDrop`: a capability the receiver cannot take is dropped, and dropped WHOLE - never
//! left in its table where it could not learn of it, never on its unclaimed list without a slot behind it. Every
//! capability ends in both places or in neither, and each drop is said. The receiver here is a model of the
//! scheduler's two per-task tables: a table of `slots` and an unclaimed list of `pending` (the kernel's 64 and 4).

use host_ipc::capability::cap::{Capability, ResourceId};
use host_ipc::capability::generation::Generation;
use host_ipc::capability::rights::Rights;
use host_ipc::ipc::message::Message;
use host_ipc::ipc::receive::{install, Dropped, Receiver};

struct Rx {
    table: Vec<Option<Capability>>,
    unclaimed: Vec<usize>,
    pending: usize,
}

impl Rx {
    fn new(slots: usize, pending: usize) -> Self { Rx { table: vec![None; slots], unclaimed: vec![], pending } }
    fn held(&self) -> Vec<usize> { (0..self.table.len()).filter(|&i| self.table[i].is_some()).collect() }
}

impl Receiver for Rx {
    fn insert(&mut self, cap: Capability) -> Option<usize> {
        let i = self.table.iter().position(|s| s.is_none())?;
        self.table[i] = Some(cap);
        Some(i)
    }
    fn note_unclaimed(&mut self, slot: usize) -> bool {
        if self.unclaimed.len() == self.pending { return false; }
        self.unclaimed.push(slot);
        true
    }
    fn remove(&mut self, slot: usize) { self.table[slot] = None; }
}

fn cap(id: u64) -> Capability {
    Capability { resource_id: ResourceId(id), rights: Rights::SEND, generation: Generation(0), call: 0 }
}

fn msg(ids: &[u64]) -> Message {
    let mut m = Message::new(b"x").unwrap();
    for (i, &id) in ids.iter().enumerate() { m.caps[i] = Some(cap(id)); }
    m.cap_count = ids.len();
    m
}

/// Run one delivery and check the whole-or-nothing rule: every slot held is on the unclaimed list exactly once,
/// and every one sent is either held or said dropped.
fn deliver(rx: &mut Rx, ids: &[u64]) -> Vec<Dropped> {
    let before = rx.held().len();
    let mut said = vec![];
    install(&msg(ids), rx, |d| said.push(d));
    let mut held = rx.held();
    let mut listed = rx.unclaimed.clone();
    held.sort();
    listed.sort();
    assert_eq!(held, listed, "a slot held but not listed, or listed but not held");
    assert_eq!(held.len() - before + said.len(), ids.len(), "a capability neither installed nor said dropped");
    said
}

#[test]
fn t16_all_fit() {
    let mut rx = Rx::new(64, 4);
    assert!(deliver(&mut rx, &[100, 101, 102]).is_empty());
    let got: Vec<u64> = rx.unclaimed.iter().map(|&s| rx.table[s].unwrap().resource_id.0).collect();
    assert_eq!(got, vec![100, 101, 102], "installed in the order sent");
}

#[test]
fn t16_too_many_unclaimed_is_cleared_from_the_table() {
    let mut rx = Rx::new(64, 4);
    assert!(deliver(&mut rx, &[100, 101, 102]).is_empty());
    // Two more: one fits the list, the other is given a slot, then the slot is cleared.
    assert_eq!(deliver(&mut rx, &[103, 104]), vec![Dropped::TooManyUnclaimed]);
    assert_eq!(rx.held().len(), 4);
    assert!(rx.table.iter().flatten().all(|c| c.resource_id.0 != 104), "the dropped cap stayed in the table");
}

#[test]
fn t16_table_full() {
    let mut rx = Rx::new(2, 4);
    assert_eq!(deliver(&mut rx, &[100, 101, 102, 103]), vec![Dropped::TableFull, Dropped::TableFull]);
    assert_eq!(rx.held().len(), 2);
}

#[test]
fn t16_count_bounds_what_is_read() {
    // A cap past `cap_count` is not part of the message and is not installed.
    let mut rx = Rx::new(64, 4);
    let mut m = msg(&[100, 101]);
    m.caps[2] = Some(cap(999));
    install(&m, &mut rx, |_| panic!("nothing should drop"));
    assert_eq!(rx.held().len(), 2);
    // And a count larger than the array is clamped, not trusted.
    let mut m = msg(&[100]);
    m.cap_count = usize::MAX;
    let mut rx = Rx::new(64, 4);
    install(&m, &mut rx, |_| panic!("nothing should drop"));
    assert_eq!(rx.held().len(), 1);
}
