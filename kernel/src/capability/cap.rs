// SPDX-License-Identifier: GPL-2.0-only
//! Capability structure and validation - §7.2, §7.3, §7.5.

use super::generation::Generation;
use super::rights::Rights;

/// Unique identifier for a kernel-managed resource
/// (endpoint, memory region, MMIO range, service handle).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(creusot, derive(creusot_std::model::DeepModel))]
pub struct ResourceId(pub u64);

/// An unforgeable capability token: `ResourceId + Rights + Generation` (§7.2).
///
/// Only the kernel constructs valid capabilities (§7.3 - Unforgeable).
/// User-mode cannot fabricate a `Capability`; it only receives opaque handles
/// that the kernel resolves against the per-task cap table on each syscall.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(creusot, derive(creusot_std::model::DeepModel))]
pub struct Capability {
    pub resource_id: ResourceId,
    pub rights: Rights,
    pub generation: Generation,
    /// The call this cap is the reply cap of, or 0 for every other cap. Set by the kernel alone, when
    /// `Call` embeds the caller's one-shot reply cap (`syscall/dispatch.rs`, `do_call`), from the caller's
    /// endpoint's own counter (`ipc::routing::begin_call`). A send on the cap carries the number, and the
    /// caller takes as its reply only the message carrying the number it awaits - so a late reply, or any
    /// other message from the server, is never taken as the answer, and a reply sent by a worker the cap
    /// was moved to is (CLAUDE.md 8.2; `docs/reply-design.md`). Kept by every copy and move; a `ONCE` cap
    /// cannot be copied, so one holder carries it.
    pub call: u32,
}

impl Capability {
    /// Validate this capability against the kernel's current resource state.
    ///
    /// Returns `Ok(())` if the cap is held, the generation matches, and the
    /// requested right is present. Otherwise returns the specific error (§7.7).
    pub fn validate(&self, required_right: Rights, current_gen: Generation) -> Result<(), CapError> {
        if !self.generation.matches(current_gen) {
            // Caller must distinguish CapRevoked vs EndpointDead based on
            // whether the resource was explicitly revoked or just died.
            return Err(CapError::GenerationMismatch);
        }
        if !self.rights.contains(required_right) {
            return Err(CapError::CapInsufficientRights);
        }
        Ok(())
    }

    /// Does this capability still name the resource `id` in its life `gen`? What `ResourceHeld` (CLAUDE.md 7.10)
    /// counts as "a capability to it exists". An id is reused at a higher generation, so a capability to an EARLIER
    /// life is not one, and neither is a spent one-shot, which keeps its slot with no right left (8.2).
    pub fn names(&self, id: ResourceId, gen: Generation) -> bool {
        self.resource_id == id && self.generation == gen && self.rights.0 & !Rights::ONCE.0 != 0
    }

    /// Produce a narrowed copy of this cap for a GRANT transfer (§7.4): the mask, plus this cap's `ONCE`,
    /// which `Rights::narrow` keeps (backlog/90 D5). Panics in debug builds if `mask` would widen rights.
    ///
    /// Proved by Creusot (`tests/creusot`): the copy names the same resource at the same generation, keeps the
    /// call number a reply cap carries (MISCIS-Lean `ReplyTag.move`: a moved reply cap still answers its call),
    /// and holds no right the original lacks.
    #[cfg_attr(creusot, creusot_std::macros::bitwise_proof)]
    #[cfg_attr(creusot, creusot_std::macros::requires(mask.0 & !self.rights.0 == 0u8))]
    #[cfg_attr(creusot, creusot_std::macros::ensures(result.call == self.call))]
    #[cfg_attr(creusot, creusot_std::macros::ensures(result.resource_id.0 == self.resource_id.0))]
    #[cfg_attr(creusot, creusot_std::macros::ensures(result.generation.0 == self.generation.0))]
    #[cfg_attr(creusot, creusot_std::macros::ensures(result.rights.0 & !self.rights.0 == 0u8))]
    pub fn narrow_for_grant(&self, mask: Rights) -> Self {
        // Every bit in mask must already be in self.rights - no widening.
        debug_assert!(
            self.rights.contains(mask),
            "narrow_for_grant must not widen rights"
        );
        Capability {
            resource_id: self.resource_id,
            rights: self.rights.narrow(mask),
            generation: self.generation,
            call: self.call,
        }
    }

    /// A copy of this cap with the GRANT right stripped (SEC-7). Never widens. Used when installing an
    /// embedded DELEGATED-resource cap (a file/socket, §7.10) into a receiver: the owning service
    /// mints it with GRANT only so it can transfer it (§8.5 rule 1 - an embedded cap must be
    /// grantable), but the recipient only *uses* it (invokes); it must not re-delegate it - the owner
    /// controls delegation by minting fresh caps.
    ///
    /// Proved by Creusot (`tests/creusot`): the same resource, generation and call number, no right the original
    /// lacks, and no GRANT.
    #[cfg_attr(creusot, creusot_std::macros::bitwise_proof)]
    #[cfg_attr(creusot, creusot_std::macros::ensures(result.call == self.call))]
    #[cfg_attr(creusot, creusot_std::macros::ensures(result.resource_id.0 == self.resource_id.0))]
    #[cfg_attr(creusot, creusot_std::macros::ensures(result.generation.0 == self.generation.0))]
    #[cfg_attr(creusot, creusot_std::macros::ensures(result.rights.0 & !self.rights.0 == 0u8))]
    #[cfg_attr(creusot, creusot_std::macros::ensures(result.rights.0 & 16u8 == 0u8))]
    pub fn without_grant(&self) -> Self {
        Capability {
            resource_id: self.resource_id,
            rights: self.rights.without(Rights::GRANT),
            generation: self.generation,
            call: self.call,
        }
    }

    /// The copy `DeriveCap` (13) installs, with `ONCE` added when `once` asks for it; `None` for a cap that is
    /// itself `ONCE`, since a copy of a one-shot cap would be a second shot (CLAUDE.md 8.2). The syscall's gate,
    /// that the original holds GRANT, is the caller's (`dispatch::handle_derive_cap`).
    ///
    /// Proved by Creusot (`tests/creusot`), and it is MISCIS-Lean's `Step.derive`: refused exactly when the
    /// original is `ONCE`; otherwise the same resource, generation and call number, the same rights but for `ONCE`,
    /// which is set exactly when asked for. Adding `ONCE` only removes authority, so this never widens (7.3).
    #[cfg_attr(creusot, creusot_std::macros::bitwise_proof)]
    #[cfg_attr(creusot, creusot_std::macros::ensures(match result {
        None => self.rights.0 & 64u8 != 0u8,
        Some(d) => self.rights.0 & 64u8 == 0u8
            && d.resource_id.0 == self.resource_id.0
            && d.generation.0 == self.generation.0
            && d.call == self.call
            && d.rights.0 & 191u8 == self.rights.0 & 191u8
            && (d.rights.0 & 64u8 != 0u8) == once,
    }))]
    pub fn derived(&self, once: bool) -> Option<Self> {
        if self.rights.contains(Rights::ONCE) {
            return None;
        }
        let mut d = *self;
        if once {
            d.rights = self.rights.union(Rights::ONCE);
        }
        Some(d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derived_refuses_a_once_cap_and_adds_once_only_when_asked() {
        let base = Capability { resource_id: ResourceId(7), rights: Rights::SEND | Rights::GRANT,
                                generation: Generation(3), call: 9 };
        assert_eq!(base.derived(false), Some(base));
        let once = base.derived(true).unwrap();
        assert_eq!(once.rights, base.rights | Rights::ONCE);
        assert_eq!((once.resource_id, once.generation, once.call), (base.resource_id, base.generation, base.call));
        assert_eq!(once.derived(false), None);
        assert_eq!(once.derived(true), None);
    }
    use proptest::prelude::*;

    fn make_cap(rights: Rights, gen: u32) -> Capability {
        Capability {
            resource_id: ResourceId(1),
            rights,
            generation: Generation(gen),
            call: 0,
        }
    }

    #[test]
    fn validate_ok_with_matching_gen_and_right() {
        let cap = make_cap(Rights::SEND, 3);
        assert!(cap.validate(Rights::SEND, Generation(3)).is_ok());
    }

    #[test]
    fn validate_fails_on_generation_mismatch() {
        let cap = make_cap(Rights::SEND, 1);
        let err = cap.validate(Rights::SEND, Generation(2)).unwrap_err();
        assert_eq!(err, CapError::GenerationMismatch);
    }

    #[test]
    fn validate_fails_on_insufficient_rights() {
        let cap = make_cap(Rights::READ, 0);
        let err = cap.validate(Rights::WRITE, Generation(0)).unwrap_err();
        assert_eq!(err, CapError::CapInsufficientRights);
    }

    #[test]
    fn validate_checks_gen_before_rights() {
        // If both gen mismatch and wrong right, gen mismatch is returned first.
        let cap = make_cap(Rights::READ, 1);
        let err = cap.validate(Rights::WRITE, Generation(99)).unwrap_err();
        assert_eq!(err, CapError::GenerationMismatch);
    }

    #[test]
    fn narrow_for_grant_reduces_rights() {
        let cap = make_cap(Rights::READ | Rights::WRITE | Rights::GRANT, 0);
        let narrowed = cap.narrow_for_grant(Rights::READ);
        assert!(narrowed.rights.contains(Rights::READ));
        assert!(!narrowed.rights.contains(Rights::WRITE));
        assert!(!narrowed.rights.contains(Rights::GRANT));
    }

    #[test]
    fn narrow_for_grant_keeps_once() {
        let cap = make_cap(Rights::SEND | Rights::GRANT | Rights::ONCE, 0);
        let narrowed = cap.narrow_for_grant(Rights::SEND);
        assert!(narrowed.rights.contains(Rights::SEND));
        assert!(narrowed.rights.contains(Rights::ONCE));
        assert!(!narrowed.rights.contains(Rights::GRANT));
    }

    #[test]
    fn narrow_for_grant_preserves_resource_and_gen() {
        let cap = make_cap(Rights::READ | Rights::WRITE, 7);
        let narrowed = cap.narrow_for_grant(Rights::READ);
        assert_eq!(narrowed.resource_id, cap.resource_id);
        assert_eq!(narrowed.generation, cap.generation);
    }

    #[test]
    fn validate_subset_right_passes() {
        // Cap has READ|WRITE; validate requires only READ - should pass.
        let cap = make_cap(Rights::READ | Rights::WRITE, 0);
        assert!(cap.validate(Rights::READ, Generation(0)).is_ok());
    }

    // --- property tests (§22 P1, P3, P9) ------------------------------------

    proptest! {
        /// Any generation mismatch returns GenerationMismatch, regardless of rights (§7.5, P9).
        #[test]
        fn gen_mismatch_always_returns_error(
            cap_gen    in any::<u32>(),
            current    in any::<u32>(),
            rights_bits in 0u8..=0b0011_1111u8,
        ) {
            prop_assume!(cap_gen != current);
            let cap = make_cap(Rights(rights_bits), cap_gen);
            let err = cap.validate(Rights(rights_bits), Generation(current)).unwrap_err();
            prop_assert_eq!(err, CapError::GenerationMismatch);
        }

        /// Matching gen + held right always succeeds (positive path, P1).
        #[test]
        fn matching_gen_and_held_right_passes(
            gen        in any::<u32>(),
            rights_bits in 1u8..=0b0011_1111u8,
        ) {
            // required = lowest set bit in rights_bits (always a strict subset)
            let required = Rights(rights_bits & rights_bits.wrapping_neg());
            let cap = make_cap(Rights(rights_bits), gen);
            prop_assert!(cap.validate(required, Generation(gen)).is_ok());
        }

        /// narrow_for_grant never widens rights - result is always a subset of original (P3).
        #[test]
        fn narrow_for_grant_never_widens(
            rights_bits in 0u8..=0b0011_1111u8,
            mask_extra  in 0u8..=0b0011_1111u8,
        ) {
            // Constrain mask to bits already held so the non-escalation debug_assert passes.
            let mask = Rights(mask_extra & rights_bits);
            let cap  = make_cap(Rights(rights_bits), 0);
            let narrowed = cap.narrow_for_grant(mask);
            prop_assert_eq!(narrowed.rights.0, mask_extra & rights_bits,
                "narrowed={:06b} original={:06b}", narrowed.rights.0, rights_bits);
        }
    }
}

/// Errors returned by capability validation (§7.7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(creusot, derive(creusot_std::model::DeepModel))]
pub enum CapError {
    /// Cap not in the calling task's table.
    CapNotHeld,
    /// Cap held but lacks the required right.
    CapInsufficientRights,
    /// Cap embedded in a message without the GRANT right.
    CapNotGrantable,
    /// Cap targets a different resource than the action requires.
    CapWrongScope,
    /// Authority was explicitly revoked.
    CapRevoked,
    /// The endpoint/service this cap targeted has terminated.
    EndpointDead,
    /// Internal: generation mismatch; caller maps to CapRevoked or EndpointDead.
    GenerationMismatch,
}
