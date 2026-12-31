#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""The orders the kernel's proofs rest on, held in the source.

MISCIS-Lean proves the switch-in handshake safe under exactly the choices the kernel makes (`Handshake.lean`,
`Code.kernel`), and D37 and the kill path rest on the order of a few calls. No tool here interleaves threads (Kani
cannot), so nothing stopped one of those orders being swapped in an edit that compiles and passes every test. This
check reads `kernel/src/task/scheduler.rs`, `kernel/src/syscall/dispatch.rs`, `kernel/src/memory/allocator.rs`,
`kernel/src/task/mod.rs`, `kernel/src/interrupt/route.rs` and `kernel/src/ipc/routing.rs`, and fails if one is no
longer there:

  leavingFirst   core_release_current stores CORE_LEAVING, then CORE_CURRENT, both SeqCst.
  curFirst       core_still_using loads CORE_CURRENT, then CORE_LEAVING, both SeqCst.
  abortPrev      core_abort_claim claims leaving `prev`, then releases CURRENT to IDLE; no abort names `next`.
  recheck        every `core_release_current(cid, next)` is followed by a SeqCst fence and a re-read of
                 TASK_STATE[next] with `claimed_is_ours`.
  killOrder      kill_task_by_slot stores Dead (SeqCst) before it waits on core_still_using; ends a task's
                 interrupt routes before its endpoint dies; kills an endpoint before freeing its id.
  reuseClears    reserve_task_slot clears the slot's call record and blocked send (D37).

and in dispatch.rs:

  chargeFirst    handle_alloc_mem charges the budget before it maps a page (MISCIS-Lean finding 3, `allocMem`).
  deliverOrder   deliver refuses an oversized message whole, then copies it out, then records the badge and
                 installs the capabilities, so a refusal or a failed copy leaves the receiver as it was (D27).
  callEnds       do_call ends its call (`end_call`) on every exit after `begin_call` numbers it, and after the
                 reply loop, so nothing is awaited once Call returns (MISCIS-Lean ReplyTag, `TStep.timeout`, `ret`).
  callOnce       do_call embeds a COPY of the reply cap, numbered with the call and made one-shot (`ONCE`), not
                 the caller's own cap (CLAUDE.md 8.2; the model's `Step.transfer` with `once`).
  mintExact      handle_resource_mint masks the rights to READ, WRITE and GRANT (the model's
                 `m &&& (READ ||| WRITE ||| GRANT)`), and releases the id it allocated when the caller has died
                 or its table is full, so a refused mint leaves no owned resource behind (`resourceMint`).
  capMoves       handle_send_with_cap and do_call take the sent cap out of the sender's table on each arm where
                 `enqueue` accepted the message (delivered, queued, or queue full and the sender now blocks),
                 and on no other: a refused send leaves it, for the sender to reclaim (CLAUDE.md 8.5; the
                 model's `Step.transfer`, ReplyTag `move`).

  heldOrder      handle_resource_held asks who owns the resource, then looks in the messages on their way
                 (`in_flight`), then in the tables (`any_task_holds`). A capability only travels that way, so one that
                 moves during the look is met later; the other order could answer "none" while it exists (CLAUDE.md
                 7.10; the model's `Gone`, which reads both at once).
  heldLands      hand_over delivers a message and only then says it landed (`landed`), and every receive path goes
                 through it: nothing else calls `deliver`.

and in memory/allocator.rs:

  zeroFirst      alloc_zeroed_placed takes a free frame, zeroes it, and only then hands it to `place` (the
                 mapping); a failed placement returns the frame (the model's `allocPage` and `allocMem`: free,
                 zeroed, then mapped; D27's leak).

and in task/mod.rs:

  privMint       a spawn mints each privilege as the resource it was checked against: every field
                 spawn_service_with_image decodes from the request's bits names a bit with a PRIVILEGE_CHECKS row,
                 its `if privs.<field>` block mints exactly that row's resource, and every row is decoded
                 (RESOURCE_MINT by its own flag). The rows themselves are held to `privbits::KNOWN` by a
                 compile-time assertion beside them (MISCIS-Lean `PrivsOK`).

and in interrupt/route.rs:

  releaseMasks   unregister_endpoint clears each route naming the endpoint, then masks every line it released
                 (MISCIS-Lean `IrqLife.release`: a dying task's routes go and their lines close). With killOrder's
                 routes-before-endpoint, no route ever names a dead endpoint (`RoutesLive`).

and in arch/x86_64/device_port.rs, with killOrder's claim before a dead task's device is given up:

  portTurn       an access to the memory sticks' bus and its release each hold one lock, and the access looks whether its task is dead
                 inside it, so a task being killed cannot take the bus after the kill gave it back.

and in ipc/routing.rs, the mark that makes the look's answer safe between a dequeue and the install:

  landSet        dequeue_locked and call_dequeue set `landing` in the same hold of the table lock that takes the
                 message out, so no look can find it in neither.
  landEnds       an endpoint's death and both registrations clear `landing`, so a receiver that died before its
                 delivery ended does not answer "held" for ever.
  landRead       in_flight reads the mark, the queue and the reply place of an endpoint in one hold of the lock.

Like syscall_gate_check, it runs its own mutants every time: each rule is applied to a copy of the source with its
order broken, and must fail there, so a rule that no longer matches anything cannot pass quietly.

The text is what is checked, not the compiled order: a compiler or CPU reordering is the SeqCst's to prevent, and
the proofs assume sequential consistency (MISCIS-Lean limitation 23).
"""
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SCHED = os.path.join(ROOT, "kernel", "src", "task", "scheduler.rs")
DISPATCH = os.path.join(ROOT, "kernel", "src", "syscall", "dispatch.rs")
ALLOCATOR = os.path.join(ROOT, "kernel", "src", "memory", "allocator.rs")
TASKMOD = os.path.join(ROOT, "kernel", "src", "task", "mod.rs")
PORT = os.path.join(ROOT, "kernel", "src", "arch", "x86_64", "device_port.rs")
ROUTE = os.path.join(ROOT, "kernel", "src", "interrupt", "route.rs")
ROUTING = os.path.join(ROOT, "kernel", "src", "ipc", "routing.rs")


def body(src, name):
    """The text of `fn name`, from its signature to the matching closing brace, or None."""
    m = re.search(r"\bfn " + re.escape(name) + r"\b[^{]*\{", src)
    if not m:
        return None
    depth, i = 1, m.end()
    while i < len(src) and depth:
        depth += {"{": 1, "}": -1}.get(src[i], 0)
        i += 1
    return src[m.start():i]


def code_only(text):
    """Drop `//` comments, so a comment that names a call does not stand in for it."""
    return "\n".join(line.split("//", 1)[0] for line in text.split("\n"))


def in_order(text, anchors):
    """None if every anchor appears, each after the one before; else what is missing or out of order."""
    at = 0
    for a in anchors:
        j = text.find(a, at)
        if j < 0:
            return f"`{a}` missing" + (" or before the previous step" if text.find(a) >= 0 else "")
        at = j + len(a)
    return None


def rule_ordered(fn, anchors):
    def check(src):
        b = body(src, fn)
        if b is None:
            return f"fn {fn} not found"
        why = in_order(code_only(b), anchors)
        return f"fn {fn}: {why}" if why else None
    return check


def rule_recheck(src):
    code = code_only(src)
    sites = [m.start() for m in re.finditer(r"core_release_current\(cid, next\);", code)]
    if len(sites) < 4:
        return f"expected the four switch-in sites of core_release_current(cid, next), found {len(sites)}"
    for s in sites:
        window = code[s:s + 400]
        why = in_order(window, ["core_release_current(cid, next);", "fence(Ordering::SeqCst)",
                                "TASK_STATE[next].load(Ordering::SeqCst)", "claimed_is_ours(next, cid)"])
        if why:
            line = code.count("\n", 0, s) + 1
            return f"switch-in at line {line}: {why}"
    return None


def rule_no_abort_of_next(src):
    if re.search(r"core_abort_claim\(\s*cid\s*,\s*next\s*\)", code_only(src)):
        return "a core_abort_claim names `next`: the core is still on `prev` (D7)"
    return None


RULES = [
    ("leavingFirst", rule_ordered("core_release_current", [
        "CORE_LEAVING.get(cid).0.store(leaving as u64, Ordering::SeqCst)",
        "CORE_CURRENT.get(cid).store(to, Ordering::SeqCst)"])),
    ("curFirst", rule_ordered("core_still_using", [
        "CORE_CURRENT.get(cid).load(Ordering::SeqCst)",
        "CORE_LEAVING.get(cid).0.load(Ordering::SeqCst)"])),
    ("abortPrev", rule_ordered("core_abort_claim", [
        "CORE_LEAVING.get(cid).0.store(prev as u64, Ordering::SeqCst)",
        "CORE_CURRENT.get(cid).store(IDLE, Ordering::SeqCst)"])),
    ("abortPrev (sites)", rule_no_abort_of_next),
    ("recheck", rule_recheck),
    ("killOrder (claim, then wait)", rule_ordered("kill_task_by_slot", [
        "TASK_STATE[slot].store(TaskState::Dead as u8, Ordering::SeqCst)",
        "core_still_using(cid, slot)"])),
    ("killOrder (claim, then device)", rule_ordered("kill_task_by_slot", [
        "TASK_STATE[slot].store(TaskState::Dead as u8, Ordering::SeqCst)",
        "quiesce_device_of(slot, take_task_hw_bdf(slot))"])),
    ("killOrder (routes, then endpoint)", rule_ordered("kill_task_by_slot", [
        "crate::interrupt::route::unregister_endpoint(ep)",
        "crate::ipc::routing::kill_endpoint(ep_id)",
        "crate::ipc::free_endpoint_id(ep_id)"])),
    ("reuseClears", rule_ordered("reserve_task_slot", [
        "crate::ipc::routing::clear_call_await(slot)",
        "crate::ipc::routing::forget_blocked_sender(slot)"])),
]

def rule_call_ends(src):
    b = body(src, "do_call")
    if b is None:
        return "fn do_call not found"
    code = code_only(b)
    start = code.find("crate::ipc::routing::begin_call(")
    if start < 0:
        return "do_call no longer calls begin_call"
    after = code.find("};", start)           # the end of the `match begin_call(..)`, whose Err has no call to end
    lines = code[after:].split("\n")
    for i, line in enumerate(lines):
        if re.search(r"\breturn\b", line):
            window = "\n".join(lines[max(0, i - 3):i + 1])
            if "end_call(recv_ep)" not in window:
                return f"a return after begin_call does not end the call: `{line.strip()}`"
    why = in_order(code[after:], ["call_dequeue(", "crate::ipc::routing::end_call(recv_ep);", "\n    result\n}"])
    return f"the reply path: {why}" if why else None


def rule_cap_moves(fn, slot, full="Err(IpcError::QueueFull) =>"):
    remove = f"scheduler::current_task_remove_cap({slot})"

    def check(src):
        b = body(src, fn)
        if b is None:
            return f"fn {fn} not found"
        code = code_only(b)
        at = code.find("crate::ipc::routing::enqueue(")
        if at < 0:
            return f"fn {fn} no longer calls enqueue"
        why = in_order(code[at:], ["Ok(Some(receiver_slot)) =>", remove, "Ok(None) =>", remove,
                                   full, remove])
        if why:
            return f"fn {fn}: an accepted send does not move the cap: {why}"
        if code.count(remove) != 3:
            return f"fn {fn}: `{remove}` appears {code.count(remove)} times; a refused send must leave the cap"
        return None
    return check


# The same, in dispatch.rs.
DISPATCH_RULES = [
    ("chargeFirst", rule_ordered("handle_alloc_mem", [
        "scheduler::current_task_claim_alloc(size)",
        "alloc_zeroed_placed("])),
    ("deliverOrder", rule_ordered("deliver", [
        "refuse_oversized(path, payload.len(), buf_len)",
        "copy_out(out_buf, payload)",
        "scheduler::set_last_recv_badge(msg.badge_id, msg.badge_right, msg.sender_controls, msg.sender_packages)",
        "install_received_caps(msg)"])),
    ("callEnds", rule_call_ends),
    ("callOnce", rule_ordered("do_call", [
        "let mut numbered = reply_cap;",
        "numbered.call = call_no;",
        "numbered.rights = numbered.rights | Rights::ONCE;",
        "msg.caps[0]   = Some(numbered);"])),
    ("mintExact", rule_ordered("handle_resource_mint", [
        "let allowed = Rights::READ | Rights::WRITE | Rights::GRANT;",
        "let rights = Rights((rights_bits as u8) & allowed.0);",
        "delegated::allocate_for(owner, owner_gen)",
        "scheduler::current_task_is_dead()",
        "delegated::release(id);",
        "mint_cap(id, rights)",
        "scheduler::current_task_insert_cap(cap)",
        "delegated::release(id); return -1;"])),
    ("capMoves (send)", rule_cap_moves("handle_send_with_cap", "grant_slot", "Err(IpcError::QueueFull) if !no_wait =>")),
    ("capMoves (call)", rule_cap_moves("do_call", "reply_slot")),
]

# Each mutant breaks one rule's order in a copy of the source; the rule must then fail.
MUTANTS = [
    ("killOrder (claim, then device)", "            quiesce_device_of(slot, take_task_hw_bdf(slot));\n", ""),
    ("leavingFirst",
     "    CORE_LEAVING.get(cid).0.store(leaving as u64, Ordering::SeqCst);\n    CORE_CURRENT.get(cid).store(to, Ordering::SeqCst);",
     "    CORE_CURRENT.get(cid).store(to, Ordering::SeqCst);\n    CORE_LEAVING.get(cid).0.store(leaving as u64, Ordering::SeqCst);"),
    ("curFirst",
     "    CORE_CURRENT.get(cid).load(Ordering::SeqCst) == slot\n        || CORE_LEAVING.get(cid).0.load(Ordering::SeqCst) == slot as u64",
     "    CORE_LEAVING.get(cid).0.load(Ordering::SeqCst) == slot as u64\n        || CORE_CURRENT.get(cid).load(Ordering::SeqCst) == slot"),
    ("abortPrev", "CORE_LEAVING.get(cid).0.store(prev as u64, Ordering::SeqCst)",
     "CORE_LEAVING.get(cid).0.store(IDLE as u64, Ordering::SeqCst)"),
    ("abortPrev (sites)", "core_abort_claim(cid, prev);", "core_abort_claim(cid, next);"),
    ("recheck", "core_release_current(cid, next);\n            core::sync::atomic::fence(Ordering::SeqCst);",
     "core_release_current(cid, next);"),
    ("killOrder (claim, then wait)", "TASK_STATE[slot].store(TaskState::Dead as u8, Ordering::SeqCst)",
     "TASK_STATE[slot].store(TaskState::Dead as u8, Ordering::Relaxed)"),
    ("killOrder (routes, then endpoint)", "crate::ipc::free_endpoint_id(ep_id);", "let _ = ep_id;"),
    ("reuseClears", "    crate::ipc::routing::clear_call_await(slot);\n    crate::ipc::routing::forget_blocked_sender(slot);\n    Some(slot)",
     "    Some(slot)"),
]

# And in memory/allocator.rs.
ALLOC_RULES = [
    ("zeroFirst", rule_ordered("alloc_zeroed_placed", [
        "let frame = alloc_frame()?;",
        "zero_frame(phys);",
        "match place(phys)",
        "Err(e) =>",
        "free_frame(frame)"])),
]

ALLOC_MUTANTS = [
    ("zeroFirst", "    zero_frame(phys);" + chr(10) + "    match place(phys) {",
     "    match place(phys) {"),
    ("zeroFirst", "unsafe { free_frame(frame) };", "let _ = frame;"),
]

def rule_priv_mint(src):
    code = code_only(src)
    rows = dict(re.findall(r"\(privbits::(\w+),\s*(\w+_RESOURCE),\s*\"", code))
    if len(rows) < 12:
        return f"found {len(rows)} PRIVILEGE_CHECKS rows, expected 12 (the rule no longer matches the table)"
    fn = body(code, "spawn_service_with_image")
    if fn is None:
        return "spawn_service_with_image not found"
    decoded = re.findall(r"(\w+):\s*bits & privbits::(\w+)\s*!= 0", fn)
    if not decoded:
        return "no privilege field is decoded from the request's bits (the rule no longer matches the code)"
    for field, bit in decoded:
        if bit not in rows:
            return f"`{field}` is decoded from privbits::{bit}, which has no PRIVILEGE_CHECKS row"
        m = re.search(r"if privs\." + field + r" \{(.*?)\n    \}", fn, re.S)
        if not m:
            return f"no `if privs.{field}` block mints the {bit} privilege"
        mint = re.search(r"mint_cap\((\w+),", m.group(1))
        if not mint or mint.group(1) != rows[bit]:
            got = mint.group(1) if mint else "nothing"
            return f"`privs.{field}` mints {got}, but privbits::{bit} is checked against {rows[bit]}"
    if not re.search(r"bits & privbits::RESOURCE_MINT != 0", fn) or \
            not re.search(r"mint_cap\(" + rows.get("RESOURCE_MINT", "?") + ",", fn):
        return "RESOURCE_MINT is not decoded from the request's bits and minted as its row's resource"
    missing = sorted(set(rows) - {b for _, b in decoded} - {"RESOURCE_MINT"})
    if missing:
        return f"no field is decoded from privbits::{missing[0]}: a checked privilege is never minted"
    return None


TASK_RULES = [("privMint", rule_priv_mint)]

TASK_MUTANTS = [
    ("privMint", "let po_cap = mint_cap(POWER_OFF_RESOURCE, Rights::WRITE);",
     "let po_cap = mint_cap(CPU_CLOCK_RESOURCE, Rights::WRITE);"),
    ("privMint", "power_off:       bits & privbits::POWER_OFF       != 0,",
     "power_off:       bits & privbits::CPU_CLOCK       != 0,"),
    ("privMint", "            gpio:            bits & privbits::GPIO            != 0,\n", ""),
]

PORT_RULES = [
    ("portTurn (access)", rule_ordered("stick_access", [
        "STICK_LOCK.lock_irq()", "scheduler::current_task_is_dead()", "memory_sticks(op, val)"])),
    ("portTurn (release)", rule_ordered("release", ["STICK_LOCK.lock_irq()", "memory_sticks(3, 2)"])),
    ("portTurn (way in)", rule_ordered("access", ["return stick_access(op, val);"])),
]

PORT_MUTANTS = [
    ("portTurn (access)", "    if scheduler::current_task_is_dead() { return PortAnswer::Unanswered; }\n", ""),
    ("portTurn (release)", "        let _turn = STICK_LOCK.lock_irq();\n", ""),
    ("portTurn (way in)", "return stick_access(op, val);", "return memory_sticks(op, val);"),
]

ROUTE_RULES = [
    ("releaseMasks", rule_ordered("unregister_endpoint", [
        "if *slot == Some(endpoint) {",
        "*slot = None;",
        "irqs[released] = irq as u8;",
        "for irq in irqs.iter().take(released) {",
        "crate::arch::imp::ioapic::mask_vector(*irq);"])),
]

ROUTE_MUTANTS = [
    ("releaseMasks", "        crate::arch::imp::ioapic::mask_vector(*irq);\n", ""),
    ("releaseMasks", "                irqs[released] = irq as u8;\n", ""),
]



def rule_held_lands(src):
    why = rule_ordered("hand_over", ["deliver(path, msg, out_buf, buf_len)", "routing::landed(ep)"])(src)
    if why:
        return why
    calls = len(re.findall(r"(?<!fn )\bdeliver\(", code_only(src)))
    return None if calls == 1 else f"`deliver` is called from {calls} places; only `hand_over` may call it"


DISPATCH_RULES += [
    ("heldOrder", rule_ordered("handle_resource_held", [
        "delegated::owned_life(id, owner)", "crate::ipc::routing::in_flight(id, life)",
        "scheduler::any_task_holds(id, life)"])),
    ("heldLands", rule_held_lands),
]


def rule_land_ends(src):
    for fn in ("register", "try_register", "kill_endpoint"):
        if not re.search(r"\.landing\s*= false;", code_only(body(src, fn) or "")):
            return f"{fn} no longer clears `landing`"
    return None


ROUTING_RULES = [
    ("landSet", rule_ordered("dequeue_locked", [
        "table[idx].queue.dequeue(out)", "table[idx].landing = lands(out);", "Ok(sender_slot)"])),
    ("landSet (call)", rule_ordered("call_dequeue", [
        "let mut table = TABLE.lock_irq();", "core::mem::take(&mut table[mine].replied)", "out.copy_from(&table[mine].reply);",
        "table[mine].landing = lands(out);", "return Ok(());"])),
    ("landEnds", rule_land_ends),
    ("landRead", rule_ordered("in_flight", [
        "let table = TABLE.lock_irq();", "e.landing", "e.queue.carries(id, gen)", "e.replied && e.reply.carries(id, gen)"])),
]

ROUTING_MUTANTS = [
    ("landSet", "    table[idx].landing = lands(out);\n", ""),
    ("landSet (call)", "        table[mine].landing = lands(out);\n", ""),
    ("landEnds", "    table[idx].landing = false;\n    table[idx].awaited_call = 0;\n", "    table[idx].awaited_call = 0;\n"),
    ("landEnds", "            entry.landing          = false;\n", ""),
    ("landRead", "e.valid && (e.landing || ", "e.valid && ("),
]

DISPATCH_MUTANTS = [
    ("heldOrder", "    if crate::ipc::routing::in_flight(id, life) { return 1; }\n    scheduler::any_task_holds(id, life) as i64",
     "    if scheduler::any_task_holds(id, life) { return 1; }\n    crate::ipc::routing::in_flight(id, life) as i64"),
    ("heldLands", "    if crate::ipc::routing::lands(msg) { crate::ipc::routing::landed(ep); }\n", ""),
    ("heldLands", 'hand_over("try_recv", endpoint_id, &msg', 'deliver("try_recv", &msg'),
    ("chargeFirst", "    let base_va = match scheduler::current_task_claim_alloc(size) {",
     "    let base_va = match Some(0u64) {"),
    ("deliverOrder",
     "    scheduler::set_last_recv_badge(msg.badge_id, msg.badge_right, msg.sender_controls, msg.sender_packages);\n    // Its capabilities, into the receiver's table and the pending list `TakePendingCap` (12) reads.\n    install_received_caps(msg);",
     "    install_received_caps(msg);\n    scheduler::set_last_recv_badge(msg.badge_id, msg.badge_right, msg.sender_controls, msg.sender_packages);"),
    ("callEnds", "crate::ipc::routing::end_call(recv_ep);\n                            return RECV_TIMED_OUT;",
     "return RECV_TIMED_OUT;"),
    ("callEnds", "\n    crate::ipc::routing::end_call(recv_ep);\n", "\n"),
    ("callOnce", "    numbered.rights = numbered.rights | Rights::ONCE;\n", ""),
    ("mintExact", "let allowed = Rights::READ | Rights::WRITE | Rights::GRANT;",
     "let allowed = Rights::READ | Rights::WRITE | Rights::GRANT | Rights::REVOKE;"),
    ("mintExact", "Err(_) => { delegated::release(id); return -1; }", "Err(_) => { return -1; }"),
    # Asked not to wait, a full queue is a refusal: taking the cap on that arm would lose it.
    ("capMoves (send)", "Err(IpcError::QueueFull) if !no_wait =>", "Err(IpcError::QueueFull) =>"),
    ("capMoves (send)", "        Ok(None) => {\n            scheduler::current_task_remove_cap(grant_slot);\n",
     "        Ok(None) => {\n"),
    ("capMoves (send)", "        Err(e) => ipc_err_to_i64(e), // failure before delivery - cap stays",
     "        Err(e) => { scheduler::current_task_remove_cap(grant_slot); ipc_err_to_i64(e) }"),
    ("capMoves (call)", "        Ok(None) => {\n            scheduler::current_task_remove_cap(reply_slot);\n",
     "        Ok(None) => {\n"),
]


def run(src, rules=None):
    return [(name, why) for name, rule in (RULES if rules is None else rules) for why in [rule(src)] if why]


def main():
    files = [("scheduler.rs", SCHED, RULES, MUTANTS), ("dispatch.rs", DISPATCH, DISPATCH_RULES, DISPATCH_MUTANTS),
             ("allocator.rs", ALLOCATOR, ALLOC_RULES, ALLOC_MUTANTS),
             ("task/mod.rs", TASKMOD, TASK_RULES, TASK_MUTANTS),
             ("interrupt/route.rs", ROUTE, ROUTE_RULES, ROUTE_MUTANTS),
             ("arch/x86_64/device_port.rs", PORT, PORT_RULES, PORT_MUTANTS),
             ("ipc/routing.rs", ROUTING, ROUTING_RULES, ROUTING_MUTANTS)]
    bad, dead = [], []
    for fname, path, rules, mutants in files:
        src = open(path, encoding="utf-8").read().replace("\r\n", "\n")
        bad += run(src, rules)
        for name, old, new in mutants:
            if src.count(old) < 1:
                dead.append(f"{name}: the mutant's text is not in {fname} (update the mutant with the code)")
                continue
            broken = src.replace(old, new, 1)
            if not any(n == name for n, _ in run(broken, rules)):
                dead.append(f"{name}: the rule did not fail on its mutant")
    for name, why in bad:
        print(f"SOURCE ORDER: {name}: {why}")
    for d in dead:
        print(f"SOURCE ORDER (self-test): {d}")
    if bad or dead:
        print("The orders above are the ones MISCIS-Lean's handshake and lifecycle proofs assume. Restore the order,"
              " or, if it changed deliberately, change the model and this check together.")
        return 1
    print(f"source order: {len(RULES)} orders hold in scheduler.rs, {len(DISPATCH_RULES)} in dispatch.rs, "
          f"{len(ALLOC_RULES)} in allocator.rs, {len(TASK_RULES)} in task/mod.rs, {len(ROUTE_RULES)} in "
          f"interrupt/route.rs, {len(PORT_RULES)} in arch/x86_64/device_port.rs and {len(ROUTING_RULES)} in ipc/routing.rs, and each fails on its mutant")
    return 0


if __name__ == "__main__":
    sys.exit(main())
