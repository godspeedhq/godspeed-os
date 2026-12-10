// SPDX-License-Identifier: GPL-2.0-only
//! Installing a delivered message's capabilities in its receiver (MISCIS-Lean `Step.transfer` and
//! `Step.transferDrop`), apart from the scheduler's per-task tables, so `tests/host-ipc` runs it as it ships.
//!
//! A capability the receiver cannot take is DROPPED, never kept half-installed: its sender gave it up when the
//! message was sent (CLAUDE.md 8.5), so a drop is said, once per capability, by the caller's `said`.

use super::message::Message;
use crate::capability::cap::Capability;

/// What installing needs of the receiving task: its capability table and its list of received capabilities it
/// has not yet claimed (`TakePendingCap`).
pub trait Receiver {
    /// Put `cap` in a free slot of the table; `None` when the table is full.
    fn insert(&mut self, cap: Capability) -> Option<usize>;
    /// Record `slot` as received and unclaimed; `false` when that list is full.
    fn note_unclaimed(&mut self, slot: usize) -> bool;
    /// Clear `slot` again.
    fn remove(&mut self, slot: usize);
}

/// Why a received capability was dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dropped {
    /// The receiver's capability table had no free slot.
    TableFull,
    /// The receiver already held the most unclaimed received capabilities; the slot it was given is cleared, so
    /// nothing sits in its table that it could not learn of.
    TooManyUnclaimed,
}

/// Install each capability `msg` carries, in order. Every one ends either in the table AND on the unclaimed list,
/// or in neither, with `said` told why.
pub fn install(msg: &Message, rx: &mut impl Receiver, mut said: impl FnMut(Dropped)) {
    let n = msg.cap_count.min(msg.caps.len());
    for cap in msg.caps[..n].iter().flatten() {
        match rx.insert(*cap) {
            Some(slot) => {
                if !rx.note_unclaimed(slot) {
                    rx.remove(slot);
                    said(Dropped::TooManyUnclaimed);
                }
            }
            None => said(Dropped::TableFull),
        }
    }
}
