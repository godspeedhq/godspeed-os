// SPDX-License-Identifier: GPL-2.0-only
//! Syscall entry point and dispatch - §8.2, §7.5.
//!
//! Every syscall validates the supplied capability before performing any
//! privileged action. No capability → no action; no exceptions (§3.1).
//!
//! Syscall numbers are fixed; adding a syscall requires a new number and a
//! capability that authorises it.

use crate::arch::imp::{read_user_bytes, validate_user_ptr, write_user_bytes, read_cycle_counter};
use crate::arch::imp::page_tables::{map_in_active_tables, PageFlags};
use crate::capability::cap::{CapError, Capability};
use crate::capability::rights::Rights;
use crate::ipc::endpoint::EndpointId;
use crate::ipc::message::{IpcError, Message, MAX_MESSAGE_SIZE};
use crate::memory::allocator::alloc_zeroed_placed;
use crate::task::scheduler;
use crate::task::state::TaskState;

/// Syscall numbers. Stable ABI.
#[repr(u64)]
pub enum SyscallNumber {
    Send           = 1,
    Recv           = 2,
    TrySend        = 3,
    Yield          = 4,
    Log            = 5,
    AllocMem       = 6,
    // 7 = removed. Was `Spawn`, by name from the kernel catalogue, which holds `supervisor` alone
    //     since step C - so it could only answer NotFound or AlreadyRunning. `SpawnImage` (52) is how a
    //     service starts. Number 7 now falls through to UnknownSyscall (backlog/fixed/80 K14).
    Kill           = 8,
    // 9 = removed. Was `Abort`: an UNGATED syscall any task could fire to panic the kernel - the §3.1
    //     hole found by the syscall audit. A service that hits a fatal error dies and is restarted by
    //     the supervisor; it does not get to abort the kernel. Number 9 now falls through to
    //     UnknownSyscall. (`init`, its only caller, was removed in Phase 5.)
    AcquireSendCap = 10,
    SendWithCap    = 11,
    TakePendingCap = 12,
    InspectKernel  = 13,
    QueryCapRights = 14,
    RemoveCap      = 15,
    TaskStat       = 16,
    ConsoleRead    = 17,
    Reboot         = 18,
    // 19 = removed (SpawnPipe), for the same reason as 7 (backlog/fixed/80 K14).
    ConsolePush    = 20,
    Park           = 21,
    Print          = 22,
    ConsoleWrite   = 23,
    TryConsoleRead = 24,
    ConsoleEcho    = 25,
    ConsoleBootComplete = 26,
    SignalInputReady    = 27,
    TaskCaps            = 28,
    DeriveCap           = 29,
    ResourceMint        = 30,
    ResourceInvoke      = 31,
    ResourceRevoke      = 32,
    LastRecvBadge       = 33,
    TryRecv             = 34,
    RecvTimeout         = 35,
    IrqUnmask           = 36,
    Sleep               = 37,
    // 38, 39 = removed (SpawnReturningEndpoint, SpawnWithCaps), for the same reason as 7
    //     (backlog/fixed/80 K14). `SpawnImage` returns the endpoint cap and carries the installs.
    ConsoleForeground      = 40,
    Call                   = 41,
    /// `Call` with a DEADLINE. Same reply-cap semantics, bounded wait.
    ///
    /// The SDK had a deadline variant already, hand-rolled as send + `RecvTimeout` on the endpoint -
    /// and `RecvTimeout` takes whatever is next, so a service awaiting its reply would consume an
    /// unrelated CLIENT REQUEST, discard it for having the wrong tag, and lose it. That is what left
    /// `fs` clients waiting forever and desynced the block protocol on both boards. `Call` never had
    /// that flaw because it dequeues the reply specifically (`call_dequeue`); it simply could not be
    /// bounded. This is `Call` with the bound, so the correct primitive is also the usable one.
    CallDeadline           = 50,
    // 42-44 were NetFrameTx, NetFrameRx and NetInfo (an in-kernel network device), and 46-49
    // UsbDiskInfo, UsbDiskRead, UsbDiskWrite and UsbDiskFlush (an in-kernel USB disk). No port has had
    // either device since the USB stacks and GENET became services, nothing held their capabilities,
    // and the SDK had no caller; removed with their resources (backlog/fixed/21). The numbers are not
    // reused, so a stale caller gets an unknown syscall, never a different one.
    FireIrq                = 51,
    Gpio                   = 45,
    /// Spawn a task from an image the CALLER supplies, described by a `SpawnRequest` in its own
    /// memory (step C, `docs/service-ownership.md`). The kernel stops holding a catalogue of what
    /// each service IS; it loads what it is handed, and enforces what the request may ask for.
    SpawnImage             = 52,
    /// One complete PCI configuration read: select and fetch, indivisibly. Gated by `PCI_CFG`.
    ///
    /// ONE syscall rather than a select/read pair, because the pair is stateful: split, two callers
    /// (or a caller and the KERNEL, which uses the same registers on the spawn and kill paths) read
    /// whichever register the other selected. Atomic here, that window does not exist - and a caller
    /// can no longer WRITE anything at all, which is strictly less authority than the pair carried.
    PciCfgRead             = 53,
    /// Cut (`arg0 = 0`) or restore (`arg0 = 1`) the power of the one device whose fixed peripheral
    /// window the caller holds. Gated by `DEVICE_POWER`, which only the holder of such a window is
    /// minted. The kernel resolves the device behind the caller's grant in `arch/` and drives its
    /// power there; it learns nothing about what the device is or why the holder asked. Mechanism:
    /// the grant the kernel made at spawn, made renewable (§12.3 amendment 2026-10-01).
    DevicePower            = 54,
    /// Set the Arm cores to the platform's minimum (`arg0 = 0`) or maximum (`arg0 = 1`) clock, and return
    /// the rate they read back in Hz. Gated by `CPU_CLOCK`, which the `power` service alone is spawned
    /// with. The kernel learns two rates and nothing about why one is wanted (`docs/power.md`).
    CpuClock               = 55,
    /// Turn the machine off - now, or at a deadline the kernel holds - or, where the hardware cannot cut its
    /// own power, halt every core so it is safe to switch off. Gated by `POWER_OFF`, which the shell holds for
    /// the operator. The kernel learns how each board turns off and nothing about when or why
    /// (`docs/shutdown.md`).
    PowerOff               = 56,
    /// End the CALLING task, with a status (`arg0`, the low 32 bits). Never returns. The one task it can
    /// end is the caller, so it holds no authority over anything else and takes no capability, as `Yield`
    /// and `Park` take none: a program that has done its job may stop. The death notice says `E` and the
    /// status, so the supervisor tells a finished program from a crashed one (CLAUDE.md 14.5 amendment).
    Exit                   = 57,
    /// Tell a delegated resource's OWNER whether any capability to it still exists (CLAUDE.md 7.10): yes or no,
    /// never who. The kernel looks and keeps no count. Gated by ownership, as `ResourceRevoke` is.
    ResourceHeld           = 58,
    /// One access to the device the caller was granted, where that device is reached through I/O PORTS: read its status or its
    /// data, or write its data or a command. Gated by `DEVICE_PORT_RESOURCE`, minted with the grant and to nobody else. The caller
    /// names no port; a command that could reach beyond the device is refused (CLAUDE.md 12.3, `docs/ps2-keyboard.md`).
    DevicePort             = 59,
    /// `CallDeadline` with an ATTACHMENT: up to 64 KiB beside the message, each way, copied by the kernel (CLAUDE.md 8.5,
    /// `docs/attachment-design.md`). The target is an endpoint, or a resource a service minted.
    CallAttached           = 60,
    /// For the holder of the reply capability of such a call, until it answers: copy out of what was sent, or into the answer.
    Attachment             = 61,
}

/// Raw syscall dispatcher - the one neutral entry every port's trap path calls (`arch/<isa>/`:
/// the x86-64 `syscall_entry.rs` stubs, and the ARM, AArch64 and RISC-V syscall handlers).
///
/// Each arch moves its own registers into `(number, arg0, arg1, arg2)` before calling, so nothing
/// here knows which ISA the trap came from (x86-64: rax, then rdi/rsi/rdx).
///
/// # Safety
/// Called from ring 3 → ring 0 transition; must validate all user-supplied
/// values before use. Never trusts register values as kernel pointers.
#[no_mangle]
pub unsafe extern "C" fn syscall_handler(
    number: u64,
    arg0: u64,
    arg1: u64,
    arg2: u64,
) -> i64 {
    match number {
        n if n == SyscallNumber::Send           as u64 => handle_send(arg0, arg1, arg2),
        n if n == SyscallNumber::Recv           as u64 => handle_recv(arg0, arg1, arg2),
        n if n == SyscallNumber::TryRecv        as u64 => handle_try_recv(arg0, arg1, arg2),
        n if n == SyscallNumber::RecvTimeout    as u64 => handle_recv_timeout(arg0, arg1, arg2),
        n if n == SyscallNumber::IrqUnmask      as u64 => handle_irq_unmask(arg0),
        n if n == SyscallNumber::Sleep          as u64 => handle_sleep(arg0),
        n if n == SyscallNumber::TrySend        as u64 => handle_try_send(arg0, arg1, arg2),
        n if n == SyscallNumber::Call           as u64 => handle_call(arg0, arg1, arg2),
        n if n == SyscallNumber::CallDeadline   as u64 => handle_call_deadline(arg0, arg1, arg2),
        n if n == SyscallNumber::FireIrq        as u64 => handle_fire_irq(arg0),
        n if n == SyscallNumber::Gpio           as u64 => handle_gpio(arg0, arg1),
        n if n == SyscallNumber::Yield          as u64 => {
            crate::task::scheduler::yield_current();
            0
        }
        n if n == SyscallNumber::Log            as u64 => handle_log(arg0, arg1, arg2),
        n if n == SyscallNumber::AllocMem       as u64 => handle_alloc_mem(arg0),
        n if n == SyscallNumber::SpawnImage     as u64 => handle_spawn_image(arg0, arg1, arg2),
        n if n == SyscallNumber::Kill           as u64 => handle_kill(arg0, arg1),
        n if n == SyscallNumber::AcquireSendCap as u64 => handle_acquire_send_cap(arg0, arg1, arg2),
        n if n == SyscallNumber::DeriveCap      as u64 => handle_derive_cap(arg0, arg1, arg2),
        n if n == SyscallNumber::SendWithCap    as u64 => handle_send_with_cap(arg0, arg1, arg2),
        n if n == SyscallNumber::TakePendingCap as u64 => handle_take_pending_cap(),
        n if n == SyscallNumber::InspectKernel  as u64 => handle_inspect_kernel(arg0, arg1, arg2),
        n if n == SyscallNumber::QueryCapRights as u64 => handle_query_cap_rights(arg0),
        n if n == SyscallNumber::RemoveCap      as u64 => handle_remove_cap(arg0),
        n if n == SyscallNumber::TaskStat       as u64 => handle_task_stat(arg0, arg1, arg2),
        n if n == SyscallNumber::ConsoleRead    as u64 => handle_console_read(arg0),
        n if n == SyscallNumber::Reboot        as u64 => handle_reboot(),
        n if n == SyscallNumber::ConsolePush   as u64 => handle_console_push(arg0, arg1),
        n if n == SyscallNumber::Park          as u64 => scheduler::park_current(),
        n if n == SyscallNumber::Print         as u64 => handle_print(arg0, arg1, arg2),
        n if n == SyscallNumber::ConsoleWrite  as u64 => handle_console_write(arg0, arg1, arg2),
        n if n == SyscallNumber::TryConsoleRead as u64 => handle_try_console_read(arg0),
        n if n == SyscallNumber::ConsoleEcho   as u64 => handle_console_echo(arg0, arg1),
        n if n == SyscallNumber::ConsoleForeground as u64 => handle_console_foreground(arg0, arg1),
        n if n == SyscallNumber::ConsoleBootComplete as u64 => handle_console_boot_complete(arg0),
        n if n == SyscallNumber::SignalInputReady as u64 => handle_signal_input_ready(arg0),
        n if n == SyscallNumber::TaskCaps as u64 => handle_task_caps(arg0, arg1, arg2),
        n if n == SyscallNumber::ResourceMint   as u64 => handle_resource_mint(arg0, arg1, arg2),
        n if n == SyscallNumber::ResourceInvoke as u64 => handle_resource_invoke(arg0, arg1, arg2),
        n if n == SyscallNumber::ResourceRevoke as u64 => handle_resource_revoke(arg0),
        n if n == SyscallNumber::LastRecvBadge  as u64 => scheduler::take_last_recv_badge() as i64,
        n if n == SyscallNumber::PciCfgRead as u64 => handle_pci_cfg_read(arg0, arg1),
        n if n == SyscallNumber::DevicePower as u64 => handle_device_power(arg0),
        n if n == SyscallNumber::CpuClock as u64 => handle_cpu_clock(arg0),
        n if n == SyscallNumber::PowerOff as u64 => handle_power_off(arg0, arg1),
        n if n == SyscallNumber::Exit as u64 => handle_exit(arg0),
        n if n == SyscallNumber::ResourceHeld as u64 => handle_resource_held(arg0),
        n if n == SyscallNumber::DevicePort as u64 => handle_device_port(arg0, arg1),
        n if n == SyscallNumber::CallAttached as u64 => handle_call_attached(arg0, arg1, arg2),
        n if n == SyscallNumber::Attachment as u64 => handle_attachment(arg0, arg1, arg2),
        _ => -1, // Unknown syscall.
    }
}

// ---------------------------------------------------------------------------
// Syscall: Log (5) - write a message to the kernel ring buffer.
// ---------------------------------------------------------------------------

/// arg0 = cap_slot, arg1 = pointer to UTF-8 bytes, arg2 = byte length.
///
/// Requires `Rights::WRITE` on `LOG_WRITE_RESOURCE`.
fn handle_log(cap_slot: u64, msg_ptr: u64, msg_len: u64) -> i64 {
    let cap = match scheduler::current_task_lookup_cap(cap_slot as usize, Rights::WRITE) {
        Ok(c) => c,
        Err(e) => return cap_err_to_i64(e),
    };

    if cap.resource_id != crate::capability::LOG_WRITE_RESOURCE {
        return cap_err_to_i64(CapError::CapWrongScope);
    }
    // §3.1 (no ambient authority): control reaches the privileged log write only
    // with a cap the lookup + scope check validated.

    let len = msg_len as usize;
    if len == 0 || len > 256 { return -1; }

    let bytes = match read_user_bytes(msg_ptr, len) {
        Some(b) => b,
        None    => return -1,
    };
    match core::str::from_utf8(bytes) {
        Ok(s) => { crate::kprintln!("{}", s); 0 }
        Err(_) => -1,
    }
}

// ---------------------------------------------------------------------------
// Syscall: Print (22) - like Log but WITHOUT a trailing newline.
// ---------------------------------------------------------------------------

/// arg0 = cap_slot, arg1 = pointer to UTF-8 bytes, arg2 = byte length.
///
/// Requires `Rights::WRITE` on `LOG_WRITE_RESOURCE`. For inline console output
/// such as the shell prompt (`gsh> `), where a newline would push typed input to
/// the next line.
fn handle_print(cap_slot: u64, msg_ptr: u64, msg_len: u64) -> i64 {
    let cap = match scheduler::current_task_lookup_cap(cap_slot as usize, Rights::WRITE) {
        Ok(c) => c,
        Err(e) => return cap_err_to_i64(e),
    };
    if cap.resource_id != crate::capability::LOG_WRITE_RESOURCE {
        return cap_err_to_i64(CapError::CapWrongScope);
    }
    let len = msg_len as usize;
    if len == 0 || len > 256 { return -1; }
    let bytes = match read_user_bytes(msg_ptr, len) {
        Some(b) => b,
        None    => return -1,
    };
    match core::str::from_utf8(bytes) {
        Ok(s) => { crate::kprint!("{}", s); 0 }
        Err(_) => -1,
    }
}

// ---------------------------------------------------------------------------
// Syscall: ConsoleWrite (23) - write to the interactive console (serial + TV).
// ---------------------------------------------------------------------------

/// arg0 = cap_slot, arg1 = pointer to UTF-8 bytes, arg2 = byte length.
///
/// Requires `Rights::WRITE` on `LOG_WRITE_RESOURCE` (Stage 1; Stage 2 gives the
/// console service a dedicated cap). Unlike `Log`/`Print` (which now go to the
/// log stream = serial only), this writes the CONSOLE path - serial AND the
/// framebuffer - for interactive output (the shell prompt, `observe`). No newline
/// is added; the caller includes one if wanted. See `docs/console-service.md`.
fn handle_console_write(cap_slot: u64, msg_ptr: u64, msg_len: u64) -> i64 {
    let cap = match scheduler::current_task_lookup_cap(cap_slot as usize, Rights::WRITE) {
        Ok(c) => c,
        Err(e) => return cap_err_to_i64(e),
    };
    if cap.resource_id != crate::capability::LOG_WRITE_RESOURCE {
        return cap_err_to_i64(CapError::CapWrongScope);
    }
    let len = msg_len as usize;
    if len == 0 || len > 256 { return -1; }
    let bytes = match read_user_bytes(msg_ptr, len) {
        Some(b) => b,
        None    => return -1,
    };
    // Console foreground gate: while a TUI app (e.g. `chaos`, syscall 40) owns the screen, a
    // backgrounded task's output goes to serial only - it must not smear the app's framebuffer. The
    // owner (or unclaimed = the normal case) writes to both.
    let to_fb = crate::arch::imp::console_foreground_allows(scheduler::current_task_slot() as u32);
    // A console write costs on BOTH sides of this boundary: the serial port is synchronous at
    // 115200 baud (~87 us a byte, so ~9 ms for a 100-byte line), and the delivery below can PARK
    // this task when the service's 16-deep queue is full.
    //
    // Both were measured, and the answer was the queue: writers parked ~25 ms each because the
    // console's drain loop was not reaching its paint. That is fixed in the service, and the
    // counters used to find it are gone - a measurement kept after it has answered its question is
    // just a tax on the hot path (three rdtsc reads per write, here).
    crate::log::console_write_begin();
    crate::arch::imp::console_write_bytes_gated(bytes, to_fb);
    crate::log::console_write_end(bytes);
    // Serial is written FIRST and unconditionally above, so the log is complete and never duplicated
    // even though the call below can park this task. What the return value carries is the outcome of
    // the wait, not of the write: 0, or a negative code if the terminal died while we were blocked.
    if to_fb {
        return deliver_to_console_service(bytes);
    }
    0
}

/// Console writes that could not be shown because the terminal was gone, not merely behind.
static CONSOLE_LOST: portable_atomic::AtomicU64 = portable_atomic::AtomicU64::new(0);
/// Report every Nth loss. The report goes to serial, and serial is the thing under load.
const CONSOLE_LOSS_REPORT: u64 = 100;

fn deliver_to_console_service(bytes: &[u8]) -> i64 {
    // Never feed the console's own output back to it. Nothing does this today (the service logs through
    // the serial log path, not the console path), but the loop it would make is unbounded and silent.
    // THE CONSOLE IS THE TASK GRANTED THE DISPLAY, not whatever is called `console`: the kernel granted
    // that task the framebuffer, so it already knows who renders it, and needs no name for it.
    if scheduler::task_hw_kind(scheduler::current_task_slot()) == crate::task::kind::FRAMEBUFFER {
        return 0;
    }
    // No terminal on this machine (or not up yet): serial already has the bytes, which is the whole
    // guarantee. Return without blocking - there is nothing to wait for.
    let Some(ep) = scheduler::live_endpoint_of_kind(crate::task::kind::FRAMEBUFFER) else { return 0 };
    let Ok(msg) = crate::ipc::message::Message::new(bytes) else { return 0 };

    let my_slot = scheduler::current_task_slot();
    match crate::ipc::routing::enqueue_from_kernel_blocking(ep, &msg, my_slot) {
        Ok(Some(receiver_slot)) => {
            scheduler::wake_by_slot(receiver_slot, 0);
            0
        }
        Ok(None) => 0,
        // The terminal is behind. We are now recorded as a blocked sender, so park until it drains -
        // ordinary bounded-queue back-pressure (§8.5/§8.6), the same thing any `send` to a full endpoint
        // does. The KERNEL is not waiting; the task that produced the output is, which is correct: it
        // should not run ahead of the display it is writing to. It wakes with a negative code if the
        // terminal dies instead, so this can never hang.
        Err(crate::ipc::IpcError::QueueFull) => {
            scheduler::block_and_reschedule(TaskState::BlockedOnSend)
        }
        // The terminal died between the name lookup and the enqueue. Serial has the bytes; say so
        // periodically rather than silently painting nothing (invariant 12).
        Err(_) => {
            let n = CONSOLE_LOST.fetch_add(1, core::sync::atomic::Ordering::Relaxed) + 1;
            if n % CONSOLE_LOSS_REPORT == 0 {
                crate::kprintln!("console: {} write(s) not displayed - no terminal (serial has them)", n);
            }
            0
        }
    }
}

// ---------------------------------------------------------------------------
// Syscall: Send / Recv / TrySend (1, 2, 3) - Milestone 5/6.
// ---------------------------------------------------------------------------

/// `DeriveCap`'s flag: the copy carries one message (`Rights::ONCE`). The SDK's reply caps are made this way.
const DERIVE_ONCE: u64 = 1;

/// Why a SEND lookup failed, as the caller is told. A cap of one use that has been used is refused as
/// revoked, and said out loud: nothing correct sends twice on a reply cap, so the task that did has a bug
/// or is trying it on (8.2). Logged on powers of two, because a task can repeat it as fast as it likes.
fn send_refusal(slot: usize, e: CapError) -> CapError {
    static SPENT_SENDS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
    if e != CapError::CapInsufficientRights {
        return e;
    }
    // Spent is `ONCE` and nothing else (`spend_once`). A one-shot cap that still holds rights was refused
    // for lacking this one, and it says so as any cap does.
    match scheduler::current_task_lookup_cap(slot, Rights::ONCE) {
        Ok(c) if c.rights == Rights::ONCE => {}
        _ => return e,
    }
    let n = SPENT_SENDS.fetch_add(1, core::sync::atomic::Ordering::Relaxed) + 1;
    if n.is_power_of_two() {
        crate::kprintln!("cap: {} used a one-shot cap it had already spent ({} so far)",
            scheduler::task_name(scheduler::current_task_slot()), n);
    }
    CapError::CapRevoked
}

fn handle_send(cap_slot: u64, msg_ptr: u64, msg_len: u64) -> i64 {
    let cap = match scheduler::current_task_lookup_cap(cap_slot as usize, Rights::SEND) {
        Ok(c)  => c,
        Err(e) => return cap_err_to_i64(send_refusal(cap_slot as usize, e)),
    };
    let endpoint_id = EndpointId(cap.resource_id.0);

    let mut msg = Message::empty();
    if let Err(e) = build_message(&mut msg, msg_ptr, msg_len) { return e; }
    // A send on a reply cap is that call's reply (`Capability::call`, CLAUDE.md 8.2).
    msg.call = cap.call;

    // §3.1 (no ambient authority): the send below requires a validated SEND cap,
    // which the lookup above enforced.

    let my_slot = scheduler::current_task_slot();

    // enqueue atomically records us as a blocked sender if QueueFull -
    // no separate record_blocked_sender call needed.
    match crate::ipc::routing::enqueue(endpoint_id, &msg, cap.generation, Some(my_slot)) {
        Ok(Some(receiver_slot)) => {
            scheduler::current_task_spend_once(cap_slot as usize);
            scheduler::wake_by_slot(receiver_slot, 0);
            0
        }
        Ok(None) => {
            scheduler::current_task_spend_once(cap_slot as usize);
            0
        }
        Err(IpcError::QueueFull) => {
            // The message is the routing table's now, so a one-shot cap has carried it.
            scheduler::current_task_spend_once(cap_slot as usize);
            // We are now recorded in the routing table as a blocked sender.
            // block_and_reschedule checks for "already woken" and returns
            // TASK_WAKEUP_ERR[slot] (0 on success, negative on EndpointDead).
            scheduler::block_and_reschedule(TaskState::BlockedOnSend)
        }
        Err(e) => ipc_err_to_i64(e),
    }
}

/// Install the capabilities a received message carries into the receiver's table, and queue each
/// slot for `TakePendingCap` - every receive path's one way of doing it.
///
/// **Neither failure is silent** (`backlog/fixed/80` K4). The sender no longer holds an embedded cap once it
/// was enqueued, so a cap that cannot be installed is GONE: a full table is logged by name. A cap that
/// is installed but whose slot cannot be queued - the receiver already has `MAX_PENDING_RECV_CAPS`
/// unclaimed - is taken back out of the table and logged, rather than left in a slot the service will
/// never be told about. Both used to happen with no word said.
fn install_received_caps(msg: &Message) {
    // The drop logic is `ipc::receive::install`, which `tests/host-ipc` runs as it ships (t16); this is the
    // calling task's tables behind it, and the narrowing a delegated cap gets on its way in.
    struct Current;
    impl crate::ipc::receive::Receiver for Current {
        fn insert(&mut self, cap: crate::capability::cap::Capability) -> Option<usize> {
            scheduler::current_task_insert_cap(crate::capability::delegated::narrow_embedded_for_receiver(cap)).ok()
        }
        fn note_unclaimed(&mut self, slot: usize) -> bool { scheduler::push_pending_recv_cap(slot as u32) }
        fn remove(&mut self, slot: usize) { scheduler::current_task_remove_cap(slot); }
    }
    crate::ipc::receive::install(msg, &mut Current, |why| {
        let who = scheduler::task_name(scheduler::current_task_slot());
        match why {
            crate::ipc::receive::Dropped::TooManyUnclaimed => crate::kprintln!(
                "recv: '{}' already holds the most unclaimed received capabilities - one it was sent is DROPPED, not left in its table unclaimed",
                who),
            crate::ipc::receive::Dropped::TableFull => crate::kprintln!(
                "recv: '{}' was sent a capability and its table is full - the capability is DROPPED (the sender no longer holds it)",
                who),
        }
    });
}

/// `Some(MessageTooLarge)` when a received payload does not fit the caller's buffer, said once on the
/// log; `None` when it fits. The receive paths refuse rather than truncate, as `Call` does (K5).
fn refuse_oversized(path: &str, len: usize, buf_len: usize) -> Option<i64> {
    if len <= buf_len {
        return None;
    }
    crate::kprintln!(
        "{}: a {}-byte message does not fit the caller's {}-byte buffer - refused (not truncated)",
        path, len, buf_len);
    Some(ipc_err_to_i64(IpcError::MessageTooLarge))
}

/// Hand a dequeued message to its receiver, in the one order every receive path uses: refuse it WHOLE if it does
/// not fit (backlog/90 D27), copy it out, and only then record its badge and install its capabilities.
///
/// The order is the point. A `Call`'s reply path installed the capabilities before refusing an oversized reply - the
/// D27 defect, fixed on the receive paths and missed there - and every path installed them before the copy, so a
/// copy that failed lost the message with its capabilities already in the receiver's table and its badge already
/// recorded (MISCIS-Lean discovery report, section 12, items 3 and 6). Now a refusal or a failed copy leaves the
/// receiver exactly as it was. The message is gone either way - it left the queue - and a failed copy says so
/// rather than vanishing; its capabilities are dropped with it, as a dying endpoint's queue drops them. -1 is the
/// bad-user-pointer code every syscall returns.
fn deliver(path: &str, msg: &Message, out_buf: u64, buf_len: usize) -> i64 {
    let payload = msg.payload_bytes();
    if let Some(e) = refuse_oversized(path, payload.len(), buf_len) { return e; }
    if !copy_out(out_buf, payload) {
        crate::kprintln!(
            "{}: the caller's buffer could not be written - the {}-byte message{} is dropped",
            path, payload.len(), if msg.cap_count > 0 { " and its capabilities" } else { "" });
        return -1;
    }
    // The delegated-resource badge (7.10), for `LastRecvBadge`; an unbadged message clears it, so a stale badge
    // from an earlier receive is never read as this one's.
    scheduler::set_last_recv_badge(msg.badge_id, msg.badge_right, msg.sender_controls, msg.sender_packages);
    // Its capabilities, into the receiver's table and the pending list `TakePendingCap` (12) reads.
    install_received_caps(msg);
    payload.len() as i64
}

/// `deliver`, and then say the message has landed: from its dequeue until here a delegated capability it carries is
/// in no queue and perhaps not yet in the table, and `ResourceHeld` answers "held" meanwhile. Every receive path
/// comes through here, so no exit of `deliver`, a refusal among them, can leave the endpoint landing for ever.
fn hand_over(path: &str, ep: EndpointId, msg: &Message, out_buf: u64, buf_len: usize) -> i64 {
    let r = deliver(path, msg, out_buf, buf_len);
    if crate::ipc::routing::lands(msg) { crate::ipc::routing::landed(ep); }
    r
}

/// arg0 = cap_slot, arg1 = out_buf_ptr (user VA), arg2 = out_buf_len.
///
/// Blocks until a message is dequeued from the endpoint, then copies the
/// payload into the caller-supplied buffer. A payload longer than the buffer is
/// REFUSED with `MessageTooLarge`, as `Call` refuses one, and logged; it was truncated
/// silently until 2026-10-10 (`backlog/fixed/80` K5). The SDK always passes a full 4 KiB
/// buffer, so no SDK caller can reach the refusal. Returns the number of bytes written
/// on success, or a negative error code.
fn handle_recv(cap_slot: u64, out_buf: u64, out_len: u64) -> i64 {
    let cap = match scheduler::current_task_lookup_cap(cap_slot as usize, Rights::RECV) {
        Ok(c)  => c,
        Err(e) => return wait_failed(cap_err_to_i64(e)),
    };
    // §3.1 (no ambient authority): the recv below requires a validated RECV cap,
    // which the lookup above enforced.
    let endpoint_id = EndpointId(cap.resource_id.0);

    let buf_len = out_len as usize;
    if buf_len == 0 || buf_len > MAX_MESSAGE_SIZE { return -1; }
    if !validate_user_ptr(out_buf, buf_len) { return -1; }

    let my_slot = scheduler::current_task_slot();
    let mut msg = Message::empty();

    loop {
        match crate::ipc::routing::dequeue(endpoint_id, cap.generation, Some(my_slot), &mut msg) {
            Ok(sender_to_wake) => {
                if let Some(slot) = sender_to_wake {
                    scheduler::wake_by_slot(slot, 0);
                }
                // Refused, copied, then badge and capabilities: `deliver` (D27; discovery items 3, 6).
                return hand_over("recv", endpoint_id, &msg, out_buf, buf_len);
            }
            Err(IpcError::QueueEmpty) => {
                let err = scheduler::block_and_reschedule(TaskState::BlockedOnRecv);
                if err != 0 { return wait_failed(err); }
                // Sender woke us; loop to dequeue the message.
            }
            Err(e) => return wait_failed(ipc_err_to_i64(e)),
        }
    }
}

/// What a receive that FAILED returns: `err`, to a live task. A dead one is switched away from for good.
///
/// A task killed from another core runs on until its core takes the kill's wake, and on the ports where that
/// wake only breaks an idle core's halt (ARM32, `arch/arm/irq.rs`; RISC-V, `smp::ipi::ipi_handler`) until its
/// next tick. In that time its next receive finds its own endpoint gone, and handing it that error made it
/// report a panic it did not have: `PANIC in service: recv failed: EndpointDead`, for a task that was killed.
/// So it goes no further, by the switch `Exit` makes; the killing core is waiting for exactly that. Asked
/// only once a receive has already failed, so a delivered message costs nothing more.
fn wait_failed(err: i64) -> i64 {
    if scheduler::current_task_is_dead() {
        scheduler::yield_current();
        // A Dead task is never scheduled again; reaching here would be a scheduler bug, said loudly.
        crate::kprintln!("task: slot {} was killed and is still running", scheduler::current_task_slot());
    }
    err
}

/// Sentinel returned by `TryRecv` when the endpoint queue is empty (distinct from a
/// 0-byte message, which is a valid non-negative length, and from the small-negative
/// cap/IPC error codes).
pub const TRY_RECV_EMPTY: i64 = -1000;

/// Non-blocking `recv` (syscall 34). Identical to `handle_recv` except it returns
/// `TRY_RECV_EMPTY` instead of blocking when the queue is empty - so a busy-polling driver
/// can drain interrupt events (§12) without giving up its loop. Same args as `recv`.
fn handle_try_recv(cap_slot: u64, out_buf: u64, out_len: u64) -> i64 {
    let cap = match scheduler::current_task_lookup_cap(cap_slot as usize, Rights::RECV) {
        Ok(c)  => c,
        Err(e) => return wait_failed(cap_err_to_i64(e)),
    };
    let endpoint_id = EndpointId(cap.resource_id.0);

    let buf_len = out_len as usize;
    if buf_len == 0 || buf_len > MAX_MESSAGE_SIZE { return -1; }
    if !validate_user_ptr(out_buf, buf_len) { return -1; }

    // `None`: a try_recv never blocks, so it must never be RECORDED as a blocked receiver. It was
    // (`Some(my_slot)`), and the next message for this endpoint then woke the task out of whatever it
    // was waiting in by then - a blocking send told 0, "delivered", with its message still waiting
    // (backlog/90 D2).
    let mut msg = Message::empty();
    match crate::ipc::routing::dequeue(endpoint_id, cap.generation, None, &mut msg) {
        Ok(sender_to_wake) => {
            if let Some(slot) = sender_to_wake {
                scheduler::wake_by_slot(slot, 0);
            }
            hand_over("try_recv", endpoint_id, &msg, out_buf, buf_len)
        }
        Err(IpcError::QueueEmpty) => TRY_RECV_EMPTY,
        Err(e) => wait_failed(ipc_err_to_i64(e)),
    }
}

/// Sentinel returned by `RecvTimeout` when the timeout elapsed with no message (distinct
/// from a non-negative length, `TRY_RECV_EMPTY`, and the cap/IPC error codes).
pub const RECV_TIMED_OUT: i64 = -1001;

/// Blocking `recv` with a timeout (syscall 35, §12 timed-wait). Blocks until a message
/// arrives OR `timeout` TSC cycles elapse, whichever first; `timeout == 0` means no timeout
/// (block forever, like `recv`). Returns the payload length, `RECV_TIMED_OUT` on timeout, or
/// a negative error. Lets a driver wait on its interrupt yet still wake on a timer for
/// auto-repeat. Args are packed to fit the 3-register ABI:
///   arg0 = (out_len << 16) | (cap_slot & 0xFFFF), arg1 = out_buf, arg2 = timeout_cycles.
fn handle_recv_timeout(packed: u64, out_buf: u64, timeout: u64) -> i64 {
    let cap_slot = (packed & 0xFFFF) as usize;
    let buf_len  = (packed >> 16) as usize;
    let cap = match scheduler::current_task_lookup_cap(cap_slot, Rights::RECV) {
        Ok(c)  => c,
        Err(e) => return wait_failed(cap_err_to_i64(e)),
    };
    let endpoint_id = EndpointId(cap.resource_id.0);

    if buf_len == 0 || buf_len > MAX_MESSAGE_SIZE { return -1; }
    if !validate_user_ptr(out_buf, buf_len) { return -1; }

    let my_slot = scheduler::current_task_slot();
    // 0 = no deadline (block forever); else an absolute deadline in BSP timer TICKS, not TSC
    // cycles - the timed-wake scan runs on the BSP and compares one shared tick clock, which is
    // valid cross-core where a per-core TSC is not (see scheduler::scan_timed_wakes).
    let deadline = if timeout == 0 {
        0
    } else {
        scheduler::monotonic_ticks().wrapping_add(scheduler::cycles_to_ticks(timeout))
    };

    let mut msg = Message::empty();
    let result = loop {
        match crate::ipc::routing::dequeue(endpoint_id, cap.generation, Some(my_slot), &mut msg) {
            Ok(sender_to_wake) => {
                if let Some(slot) = sender_to_wake {
                    scheduler::wake_by_slot(slot, 0);
                }
                break hand_over("recv_timeout", endpoint_id, &msg, out_buf, buf_len);
            }
            Err(IpcError::QueueEmpty) => {
                if deadline != 0 && scheduler::monotonic_ticks() >= deadline {
                    break RECV_TIMED_OUT;
                }
                if deadline != 0 {
                    scheduler::set_wake_deadline(my_slot, deadline);
                }
                let err = scheduler::block_and_reschedule(TaskState::BlockedOnRecv);
                if err != 0 { break err; }
                // Woken by a sender (message ready) or the timer (deadline) - re-check.
            }
            Err(e) => break ipc_err_to_i64(e),
        }
    };
    scheduler::clear_wake_deadline(my_slot);
    // A timed-out or failed wait leaves the registration its last dequeue made (backlog/90 D2).
    crate::ipc::routing::withdraw_receiver(endpoint_id, my_slot);
    if result < 0 && result != RECV_TIMED_OUT { wait_failed(result) } else { result }
}

/// Re-open the IOAPIC gate for a level-triggered IRQ after the driver has cleared its device's
/// interrupt source (syscall 36, §12). The kernel masks a level INTx in `route::deliver` so it
/// can't storm while the driver handles it; the driver calls this to unmask once acked. Gated:
/// the caller must own the endpoint registered for `irq` (its `hw_interrupt` route). A no-op
/// for edge/MSI vectors (their GSI table entry is empty). arg0 = irq/vector.
fn handle_irq_unmask(irq: u64) -> i64 {
    let irq = (irq & 0xFF) as u8;
    let my_ep = scheduler::current_task_endpoint();
    if my_ep.is_none() || crate::interrupt::route::registered_endpoint(irq) != my_ep {
        return cap_err_to_i64(CapError::CapNotHeld);
    }
    crate::arch::imp::ioapic::unmask_vector(irq);
    0
}

/// Block the calling task for roughly `cycles` TSC cycles, then return (syscall 37). A real
/// sleep - the core can `hlt` while the task is parked - so a service that needs to wait (e.g.
/// a foreground UI polling for `q` between repaints, or the shell waiting for that UI to exit)
/// does NOT busy-`yield`, which would peg its core at ~100% and make every task on that core
/// read as fully busy in `observe`. Like `yield`, sleeping your own task needs no capability.
/// Uses the same BSP-tick timed-wake as `recv_timeout` (§12); a `cycles` of 0 returns at once.
fn handle_sleep(cycles: u64) -> i64 {
    if cycles == 0 { return 0; }
    let my_slot = scheduler::current_task_slot();

    // SUB-TICK SLEEPS GO TO THE MICROSECOND ONE-SHOT - RE-ENABLED, with the reason it was pulled now
    // understood and fixed elsewhere.
    //
    // This was withdrawn after a kernel panic: core 0 wedged under typing, and a queue lock shared
    // between this syscall path and an interrupt handler was the obvious suspect. It was the wrong
    // suspect twice over. The instrumented panic named the real one - `last source 0x10`, the mailbox
    // doorbell, frozen mid-handler - which was re-entering the scheduler from an asynchronous
    // interrupt; that is fixed, and three minutes of real typing plus 2m39s of synthetic storm now
    // pass with no panic. And `SpinLock::lock` calls `irq_save`, so interrupts are masked while the
    // queue lock is held: the self-deadlock I withdrew this for could not have happened.
    //
    // Withdrawing it was still right at the time. The evidence then pointed here, and shipping an
    // unproven mechanism into a machine that was panicking would have made the next measurement
    // unreadable. What changed is not confidence, it is evidence.
    // NO CFG. Every arch answers `hires_arm`; one that has no sub-tick timer returns `Armed::Full`
    // and this falls through to the tick path below, which is exactly what those ports did before -
    // previously by this block not being compiled at all, which meant a fifth port inherited the
    // slower path silently and with nothing to tell it there was a faster one to wire up.
    {
        let us = scheduler::cycles_to_us(cycles);
        if us > 0 && us < 10_000 {
            match crate::arch::imp::interrupts::hires_arm(my_slot as u32, us as u32) {
                // The delay passed while we were arming it: the wait is already served, so return
                // rather than block. Blocking here made a 125 us sleep take 8 ms, because the compare
                // fires on EQUALITY and had nothing left to match.
                crate::arch::imp::interrupts::Armed::Elapsed => return 0,
                crate::arch::imp::interrupts::Armed::Full => {}   // fall through to the tick path
                crate::arch::imp::interrupts::Armed::Pending => {
                    // Tick backstop, always: if the compare interrupt never arrives the task must
                    // still wake. A timing optimisation that can hang `sleep` would hang every service
                    // that paces itself.
                    // ONE TICK MORE than the sleep rounds to: the next tick may be a microsecond away, so
                    // `now + n` ticks can come before the sleep's own deadline, and the loop below ends at
                    // the backstop. A 2000 us sleep measured 982 us that way in QEMU. The backstop is for a
                    // compare that never fires, so it must never be the earlier of the two.
                    let deadline = scheduler::monotonic_ticks()
                        .wrapping_add(scheduler::cycles_to_ticks(cycles).saturating_add(1));
                    // LOOP UNTIL THE COMPARE HAS FIRED, as the tick path below loops until its deadline.
                    // This blocked once and returned, and a wake is not the timer: `wake_by_slot` leaves
                    // `TASK_WAKE_PENDING` set behind any wake, so the next receive-type block returns at
                    // once. Two 500 us sleeps in a row gave one of 500 us and one of none, and a driver
                    // timing a settle delay got no delay (MISCIS-Lean discovery, its wake model;
                    // with this loop the model proves no short sleep ends early, 2026-12-08). The entry leaves the table only when the
                    // compare finds its deadline reached, so `hires_pending` false means the time came.
                    loop {
                        scheduler::set_wake_deadline(my_slot, deadline);
                        let err = scheduler::block_and_reschedule(TaskState::BlockedOnRecv);
                        scheduler::clear_wake_deadline(my_slot);
                        if err != 0
                            || !crate::arch::imp::interrupts::hires_pending(my_slot as u32)
                            || scheduler::monotonic_ticks() >= deadline
                        {
                            break;
                        }
                    }
                    crate::arch::imp::interrupts::hires_release(my_slot as u32);
                    return 0;
                }
            }
        }
    }

    let deadline = scheduler::monotonic_ticks().wrapping_add(scheduler::cycles_to_ticks(cycles));
    loop {
        if scheduler::monotonic_ticks() >= deadline { break; }
        scheduler::set_wake_deadline(my_slot, deadline);
        let err = scheduler::block_and_reschedule(TaskState::BlockedOnRecv);
        if err != 0 { break; }
    }
    scheduler::clear_wake_deadline(my_slot);
    0
}

fn handle_try_send(cap_slot: u64, msg_ptr: u64, msg_len: u64) -> i64 {
    let cap = match scheduler::current_task_lookup_cap(cap_slot as usize, Rights::SEND) {
        Ok(c)  => c,
        Err(e) => return cap_err_to_i64(send_refusal(cap_slot as usize, e)),
    };
    let endpoint_id = EndpointId(cap.resource_id.0);

    let mut msg = Message::empty();
    if let Err(e) = build_message(&mut msg, msg_ptr, msg_len) { return e; }
    // A send on a reply cap is that call's reply (`Capability::call`, CLAUDE.md 8.2).
    msg.call = cap.call;

    // §3.1 (no ambient authority): the send below requires a validated SEND cap,
    // which the lookup above enforced.

    // Pass None for blocked_sender_slot - QueueFull is returned directly.
    match crate::ipc::routing::enqueue(endpoint_id, &msg, cap.generation, None) {
        Ok(Some(receiver_slot)) => {
            scheduler::current_task_spend_once(cap_slot as usize);
            scheduler::wake_by_slot(receiver_slot, 0);
            0
        }
        Ok(None) => {
            scheduler::current_task_spend_once(cap_slot as usize);
            0
        }
        Err(e)   => ipc_err_to_i64(e),
    }
}

// ---------------------------------------------------------------------------
// Helpers.
// ---------------------------------------------------------------------------

/// Copy a received payload out to the receiver. An empty one copies nothing and succeeds, on every port
/// (see `build_message`): it was refused by the arch's range check, which failed the receive after the
/// message had already been taken off the queue.
fn copy_out(dst: u64, bytes: &[u8]) -> bool {
    bytes.is_empty() || write_user_bytes(dst, bytes)
}

/// Build a kernel `Message` from a user-space pointer + length.
fn build_message(msg: &mut Message, msg_ptr: u64, msg_len: u64) -> Result<(), i64> {
    let len = msg_len as usize;
    if len > MAX_MESSAGE_SIZE {
        return Err(ipc_err_to_i64(IpcError::MessageTooLarge));
    }
    // An EMPTY message is a message, on every port. Each arch's `read_user_bytes` refuses an empty range
    // except arm32's, so a zero-length send failed on x86, AArch64 and RISC-V and worked on the Pi 2 -
    // and nic-driver answers a drain that found no frame with exactly that (backlog/fixed/66): the reply was
    // refused, net-stack waited out its second, and over the radio, where most drains are empty, `net
    // dns` ran out of time. No bytes are read for no bytes; the pointer is not looked at.
    let bytes: &[u8] = if len == 0 {
        &[]
    } else {
        match read_user_bytes(msg_ptr, len) {
            Some(b) => b,
            None    => return Err(-1),
        }
    };
    msg.set_payload(bytes).map_err(ipc_err_to_i64)?;
    // Stamp the sender's primary endpoint (kernel-set, unforgeable by userspace - the payload cannot
    // influence it). Every user send path funnels through here, so a blocked `Call` can correlate its
    // reply by WHO sent it (`call_dequeue`), instead of trusting queue arrival order - which handed a
    // caller whatever message reached its queue first and desynced fs's reply stream on hardware.
    // A task with no endpoint stamps 0, which matches no target.
    msg.sender_ep = scheduler::current_task_endpoint().map(|e| e.0).unwrap_or(0);
    // ...and WHICH incarnation of it (backlog/90 D5): ids are reused, so the id alone matched a dead
    // predecessor's late reply. Recorded per task at spawn, so this is one atomic load, not a lookup.
    msg.sender_gen = if msg.sender_ep == 0 { 0 } else { scheduler::current_task_endpoint_gen() };
    // ...and whether it holds SERVICE_CONTROL with WRITE (backlog/fixed/118): read from its table now, the same check
    // `Kill` gates on, so a capability removed is a capability no longer vouched for. The receiver reads it with
    // the badge; the supervisor refuses a restart or a spawn without it.
    msg.sender_controls = scheduler::current_task_holds_resource(
        crate::capability::SERVICE_CONTROL_RESOURCE, Rights::WRITE);
    // ...and PACKAGE_CONTROL, the narrower one: a package's install, uninstall or handover, and nothing else.
    msg.sender_packages = scheduler::current_task_holds_resource(
        crate::capability::PACKAGE_CONTROL_RESOURCE, Rights::WRITE);
    Ok(())
}

// ---------------------------------------------------------------------------
/// `AcquireSendCap` (10) failure codes, DISTINCT because the two failures want opposite responses and
/// the caller could not tell them apart.
///
/// Both used to be a bare `-1`. The kernel logged which one it was, but the CALLER could not know, so
/// every service that failed to reacquire a peer had to print a message naming both possibilities and
/// committing to neither - "either the name is not registered right now, or this service has no free
/// cap slot left". On the Pi 2 that ambiguity cost a whole debugging pass: a `block-driver` that was
/// alive the entire time read identically to one whose reader had run out of cap slots.
///
/// They are genuinely different failures. A name that is not registered is TRANSIENT - the peer is
/// mid-restart and the next attempt succeeds. A full cap table is PERMANENT - the service can never
/// hold another cap and will not recover until it is restarted (§26.7: a failed recovery must stay as
/// visible as the original failure). A caller that can distinguish them can retry the first quietly
/// and report the second as terminal, which is exactly what it should do.
///
/// Outside the `cap_err_to_i64` range (-2..-7) and clear of `ReplyDead` (-12) so no existing decoder
/// mistakes one for the other. `-1` stays "malformed request" (name empty, too long, unreadable).
const ACQUIRE_NAME_NOT_REGISTERED: i64 = -20;
const ACQUIRE_CAP_TABLE_FULL:      i64 = -21;

// Syscall: Kill (8) / AcquireSendCap (10). (Spawn, 7, was retired 2026-10-10, backlog/fixed/80 K14.)
// ---------------------------------------------------------------------------



// ---------------------------------------------------------------------------------------------
// SpawnImage (52) - the caller supplies the image
// ---------------------------------------------------------------------------------------------


/// Bumped to 2 when `installs` was added, to 3 when `probe_mode` was, and to 4 when `hw_clock_hz` was. The version
/// field exists for exactly this: a spawner built against a different kernel is REFUSED loudly rather than misparsing a
/// shorter struct.
const SPAWN_REQUEST_VERSION:  u32 = 4;
const SPAWN_FLAG_REQ_RECV:    u32 = 1 << 0;
const SPAWN_FLAG_REQ_CONSOLE: u32 = 1 << 1;
// Bit 2 was `SPAWN_FLAG_CORE_STRICT`: the kernel no longer reads it, because every core is the spawner's to name
// and every named core is required (backlog/fixed/130).
/// Report this task's death to the supervisor and count it as a restart. The SPAWNER says so; the kernel
/// keeps no list of which services matter (`docs/audio.md`, "No service names in the kernel").
const SPAWN_FLAG_WATCHED: u32 = 1 << 4;
/// Mint the child's peer caps with GRANT (§22 Test 5A). See the SDK constant.
const SPAWN_FLAG_PEERS_GRANT: u32 = 1 << 3;
/// A LIVE HANDOVER: start this beside the one task already running under its name, rather than refusing it
/// (CLAUDE.md 2.5 amendment, 2026-10-17). Honoured only here, in `SpawnImage`, which only an `IMAGE_SPAWN` holder
/// reaches - the supervisor alone - and only when exactly one task holds the name. The new task's endpoint takes
/// the name in the directory; the old one keeps running until it ends itself, and its death leaves the name alone
/// (the endpoint-id guard in `ipc::names`). The kernel learns nothing about what is handed over.
const SPAWN_FLAG_HANDOVER: u32 = 1 << 5;
/// Ceiling on a caller-requested DMA arena, in 4 KiB pages. 2048 = 8 MiB, comfortably above the
/// largest real request (xHCI's, 1344 KiB) and far below anything that could starve the
/// frame allocator.
const MAX_DMA_PAGES: u32 = 2048;
/// A task of that name is already running, and one name is one task. Its own code because it is the one
/// refusal a spawner can name to an operator - `chaos` refuses ten of these a run, and the supervisor
/// said `InvalidArgument` for each, true of none of them. Clear of the cap range (-2..-7), as the
/// acquire codes are. Every other refusal stays -1 and the kernel's own line says which it was.
const SPAWN_ALREADY_RUNNING: i64 = -22;

use super::spawn_request::{self, SpawnRequest, SPAWN_PAYLOAD_MAX, SPAWN_REQUEST_BYTES};

fn handle_spawn_image(req_ptr: u64, req_len: u64, spawn_cap_slot: u64) -> i64 {
    // The SPAWN capability gates this exactly as it gates `Spawn` (3.1): supplying an image does not
    // supply the authority to start it.
    let cap = match scheduler::current_task_lookup_cap(spawn_cap_slot as usize, Rights::WRITE) {
        Ok(c)  => c,
        Err(e) => return cap_err_to_i64(e),
    };
    if cap.resource_id != crate::capability::SPAWN_RESOURCE {
        return cap_err_to_i64(CapError::CapWrongScope);
    }

    // AND `IMAGE_SPAWN` ON TOP OF IT - a SECOND, distinct authority, because these are two different
    // powers that were sharing one capability.
    //
    // `SPAWN` means "start a service the system already knows". This syscall means "start ARBITRARY
    // BYTES, under a name you choose", which is a power that did not exist before step C moved the
    // images out of the kernel (`docs/service-ownership.md`): while the kernel held every image, a
    // spawner could only ask for one the kernel already had. Afterwards this had to accept bytes from
    // userspace, and it was gated by the capability the SHELL happens to hold for unrelated reasons -
    // as do `chaos`, `control` and every probe. Any of them could have introduced new code under a
    // real service's name in the window while that service was dead, and clients reacquiring by name
    // (§14.3) would have wired themselves to it.
    //
    // Checked against the caller's own table rather than a slot it passes, exactly as
    // `privileges_caller_lacks` checks a delegated privilege: the authority is a property of the
    // caller, not of an argument it chooses.
    if !scheduler::current_task_holds_resource(
        crate::capability::IMAGE_SPAWN_RESOURCE, Rights::WRITE)
    {
        crate::kprintln!("task: SpawnImage refused - caller holds SPAWN but not IMAGE_SPAWN (starting arbitrary bytes is the supervisor's authority alone; ask it via supcmd::SPAWN)");
        return cap_err_to_i64(CapError::CapNotHeld);
    }

    if req_len as usize != SPAWN_REQUEST_BYTES {
        crate::kprintln!("task: SpawnImage refused - request is {} bytes (kernel expects {})",
            req_len, SPAWN_REQUEST_BYTES);
        return -1;
    }
    // ONE fetch. Every decision below is taken from this copy, so the caller cannot rewrite a field
    // between its validation and its use - the same double-fetch discipline the loader applies to
    // the ELF header window.
    let raw = match read_user_bytes(req_ptr, req_len as usize) {
        Some(b) => b,
        None => {
            crate::kprintln!("task: SpawnImage refused - request buffer {:#x} not readable", req_ptr);
            return -1;
        }
    };
    // `read_user_bytes` returned exactly `req_len` bytes, checked equal to `SPAWN_REQUEST_BYTES` above.
    let raw: &[u8; SPAWN_REQUEST_BYTES] = match raw.try_into() { Ok(r) => r, Err(_) => return -1 };
    let req = SpawnRequest::decode(raw);

    if req.version != SPAWN_REQUEST_VERSION {
        crate::kprintln!("task: SpawnImage refused - request version {} (kernel speaks {})",
            req.version, SPAWN_REQUEST_VERSION);
        return -1;
    }

    // NOT-HONOURED FIELDS ARE REFUSED, NOT IGNORED (invariant 12). A spawner asking for something
    // this kernel does not grant must hear so, rather than receive a task that silently lacks what it
    // needs and fails later somewhere unrelated.
    // `hw_flags` (the device class) is honoured below. The RAW address fields are still refused, and
    // refusing rather than ignoring is the rule (invariant 12): a spawner asking for an MMIO window
    // this kernel will not grant must hear so, not receive a task that silently lacks it and fails
    // somewhere unrelated. They stay refused because the kernel resolves addresses from the class -
    // see the field comment - and will keep doing so until the bus scan itself moves (step D).
    // An INTERRUPT VECTOR is authority exactly as a physical address is (`task::hw_irqs_for`), and
    // it was the one hardware field still passed through from the caller - so a spawner could name a
    // vector it had no claim to while being refused the addresses beside it. Refused now: the kernel
    // derives a driver's vectors from the device class it names.
    if req.irq_count != 0 {
        crate::kprintln!(
            "task: SpawnImage refused - interrupt vectors are not honoured; name the device CLASS instead (irq_count={})",
            req.irq_count);
        return -1;
    }
    // `dma_pages` is HONOURED for every class, and required for a device that DMAs: a SIZE is not an address, so a caller
    // naming one cannot reach memory it was not granted - the arena is still allocated by the
    // kernel, wherever the kernel decides. Bounded, because an unbounded size is a denial of
    // service (§26.6). The ADDRESS fields stay refused.
    if req.dma_pages > MAX_DMA_PAGES {
        crate::kprintln!("task: SpawnImage refused - dma_pages {} exceeds the cap of {}",
                         req.dma_pages, MAX_DMA_PAGES);
        return -1;
    }
    // ADDRESSES ARE STILL REFUSED. A caller may not name where a device lives - that is authority
    // stated by a service, and the kernel would have to take its word for it.
    if req.mmio_base != 0 || req.mmio_len != 0 {
        crate::kprintln!(
            "task: SpawnImage refused - raw hardware addresses are not honoured; name the device CLASS or its BDF instead (mmio={:#x}+{:#x} dma_pages={})",
            req.mmio_base, req.mmio_len, req.dma_pages);
        return -1;
    }
    // A BDF IS NOT AN ADDRESS, and this is the line step D3 turns on.
    //
    // It used to be refused alongside `mmio_base`, which lumped two different kinds of value
    // together. An address is authority: accept one and the kernel grants whatever the caller
    // pointed at. A BDF is an IDENTIFIER - it names WHICH device, and the kernel then reads that
    // device's own registers to learn what the name is worth (`bar_and_irq_from_bdf`). The caller
    // cannot widen what it gets by lying, only misdirect itself to a different real device, and
    // that is the supervisor's decision to make (§14) exactly as choosing the class was.
    //
    // "A service may identify a device; it may not thereby acquire authority over that device."
    //
    // Zero means "not supplied" and keeps the class path. That does collide with 00:00.0, the host
    // bridge - which no driver binds, and which has no BAR worth granting, so the collision costs
    // nothing real. Stated because a sentinel that overlaps a legal value is worth knowing about.
    if req.bdf != 0 && !crate::task::hw_class_is_pci(req.hw_flags) {
        crate::kprintln!(
            "task: SpawnImage refused - a BDF only means something for a PCI device class (bdf={:#x} class={})",
            req.bdf, req.hw_flags);
        return -1;
    }
    if !crate::task::hw_class_known(req.hw_flags) {
        crate::kprintln!("task: SpawnImage refused - unknown device class {}", req.hw_flags);
        return -1;
    }

    // A CALLER MAY NOT GRANT ITSELF AUTHORITY IT DOES NOT HOLD.
    //
    // This is the whole security content of the privileges field, and it is the same rule
    // `SpawnWithCaps` applies to an installed cap (8.5, 7.3): a spawner may hand a child only what it
    // could already hand it. So each requested privilege is checked against the CALLER's own holdings
    // with GRANT - the supervisor holds GRANT-only caps for the `SUPERVISOR_DELEGATABLE` set and may
    // pass those on (without being able to use them); a bit outside what the caller holds is refused
    // no matter what it asks for.
    //
    // Without this the field would be exactly the ambient authority 3.1 forbids: "ask and receive".
    if req.privileges != 0 {
        if let Some(missing) = crate::task::privileges_caller_lacks(req.privileges) {
            crate::kprintln!(
                "task: SpawnImage refused - caller asked to grant '{}' which it does not hold itself",
                missing);
            return -1;
        }
    }
    // The same rule for the console read, which is asked for by a flag: the kernel minted it to the child
    // for any caller that set the bit (backlog/90 D22).
    if req.flags & SPAWN_FLAG_REQ_CONSOLE != 0
        && !scheduler::current_task_holds_resource(crate::capability::CONSOLE_READ_RESOURCE, Rights::GRANT)
    {
        crate::kprintln!("task: SpawnImage refused - caller asked to grant 'CONSOLE_READ' which it does not hold itself");
        return -1;
    }

    let name_len = match spawn_request::name_len_ok(req.name_len) {
        Some(n) => n,
        None => {
            crate::kprintln!("task: SpawnImage refused - name length {} (must be 1..={})", req.name_len, crate::task::PEER_NAME_BYTES);
            return -1;
        }
    };
    let name_bytes = match read_user_bytes(req.name_ptr, name_len) { Some(b) => b, None => return -1 };
    // The buffer is sized by the bound `name_len_ok` checks. It was 64 while the bound was 128, so a 65-to-128-byte
    // name passed the check and panicked the kernel on the copy (MISCIS-Lean discovery report, section 12, item 1);
    // Kani now proves the decode total (`spawn_name_len_matches_the_buffer`).
    let mut name_buf = [0u8; crate::task::PEER_NAME_BYTES];
    let name = match spawn_request::decode_name(name_bytes, &mut name_buf) { Some(s) => s, None => return -1 };

    // Peers: the same NUL-separated form and the same bound as the probe path.
    let mut peer_buf = [0u8; SPAWN_PAYLOAD_MAX];
    let mut peers: [&str; crate::task::MAX_SEND_PEERS] = [""; crate::task::MAX_SEND_PEERS];
    let mut np = 0usize;
    let plen = req.peers_len as usize;
    if plen > 0 {
        if plen > SPAWN_PAYLOAD_MAX {
            crate::kprintln!("task: SpawnImage refused - peer payload {} bytes (max {})",
                plen, SPAWN_PAYLOAD_MAX);
            return -1;
        }
        let pb = match read_user_bytes(req.peers_ptr, plen) { Some(b) => b, None => return -1 };
        np = match spawn_request::split_peers(pb, &mut peer_buf, &mut peers) {
            Ok(n) => n,
            Err(spawn_request::PeerRefusal::TooMany) => {
                crate::kprintln!("task: SpawnImage refused - more than {} peers",
                    crate::task::MAX_SEND_PEERS);
                return -1;
            }
            Err(_) => return -1,
        };
    }

    if req.image_len == 0 || req.image_len > u32::MAX as u64 {
        crate::kprintln!("task: SpawnImage refused - image length {}", req.image_len);
        return -1;
    }
    // A memory limit is the spawner's to name. 0 used to be read as 64 MiB, a size the kernel chose for the
    // caller (26.10, backlog/fixed/130); it is refused, and said.
    if req.memory_limit == 0 {
        crate::kprintln!("task: SpawnImage of {} refused - memory limit 0: the spawner names a size", name);
        return -1;
    }
    // A clock rate belongs to the one kind whose grant starts a clock, and that kind needs one: the rate is the
    // spawner's (the kernel chose the audio PWM's divider until 2026-12-14, backlog/fixed/130). Anything else is refused.
    let audio_pwm = req.hw_flags & !crate::task::HW_PCI_CONFINE == crate::task::kind::AUDIO_PWM;
    if audio_pwm != (req.hw_clock_hz != 0) {
        crate::kprintln!("task: SpawnImage of {} refused - a clock rate ({} Hz) is named for the audio PWM kind, and only for it",
            name, req.hw_clock_hz);
        return -1;
    }
    // The spawner names the core, every time, and the kernel places the task there or refuses (9.2). Whether the
    // contract required it or preferred it, and where to go when a preferred core is down, are the spawner's: the
    // kernel read `SPAWN_FLAG_CORE_STRICT` and ran its own round-robin until 2026-12-14 (backlog/fixed/130).

    // Caller-provided caps for the child's peers. Same encoding and the SAME AUTHORITY RULE as
    // `SpawnWithCaps`: the caller must already hold each cap WITH GRANT, so copying it into the child
    // is non-escalating (7.3) - it could have transferred the whole cap anyway. Every step is bounds
    // checked because the descriptor is untrusted.
    use crate::task::{InstallCap, PEER_NAME_BYTES};
    let mut installs = [InstallCap { name: [0u8; PEER_NAME_BYTES], name_len: 0, cap };
                        crate::task::MAX_SEND_PEERS];
    let ni = req.installs_count as usize;
    if ni > crate::task::MAX_SEND_PEERS {
        crate::kprintln!("task: SpawnImage refused - {} installs (max {})",
            ni, crate::task::MAX_SEND_PEERS);
        return -1;
    }
    if ni > 0 {
        // Each entry is at least 1 + 1 + 2 bytes; the buffer is read once, like every other input. Each entry is
        // parsed and then looked up before the next is parsed, so a refusal comes at the same entry as it always has.
        let ibuf = match read_user_bytes(req.installs_ptr, spawn_request::installs_read_len(ni)) {
            Some(b) => b,
            None    => return -1,
        };
        let mut p = 0usize;
        for entry in installs.iter_mut().take(ni) {
            let parsed = match spawn_request::next_install(ibuf, &mut p) { Some(e) => e, None => return -1 };
            let (nm, label_len, slot) = (parsed.name, parsed.name_len as usize, parsed.slot);
            let held = match scheduler::current_task_lookup_cap(slot, Rights::GRANT) {
                Ok(c)  => c,
                Err(e) => return cap_err_to_i64(e),
            };
            // An install is a copy, and a copy of a one-shot cap would be a second shot (`handle_derive_cap`).
            if held.rights.contains(Rights::ONCE) {
                crate::kprintln!("task: SpawnImage refused - install {} is a one-shot cap", slot);
                return cap_err_to_i64(CapError::CapInsufficientRights);
            }
            entry.name     = nm;
            entry.name_len = label_len as u8;
            entry.cap      = held;
        }
    }

    // Reserve the slot the endpoint cap will go in BEFORE the child exists (backlog/90 D27). Inserting it
    // only after the spawn meant a caller whose table was full got an error for a child that was already
    // running: the supervisor recorded a failure, and a service ran that nothing held a name -> cap for.
    // The placeholder grants nothing - no rights, on resource 0, which is never registered - and it holds
    // the slot for the length of the spawn. An error from here on means nothing was started.
    let placeholder = crate::capability::mint_cap_at(
        crate::capability::cap::ResourceId(0), Rights::empty(),
        crate::capability::generation::Generation::INITIAL);
    // `spawn-full-table-test`: the fifth call finds the table full (backlog/90 D27). Test builds only.
    #[cfg(feature = "spawn-full-table-test")]
    let mut fillers = ([0usize; 64], 0usize);
    #[cfg(feature = "spawn-full-table-test")]
    {
        static CALLS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
        if CALLS.fetch_add(1, core::sync::atomic::Ordering::Relaxed) == 4 {
            crate::kprintln!("spawn-full-table-test: filling the caller's capability table before spawning {}", name);
            while fillers.1 < fillers.0.len() {
                match scheduler::current_task_insert_cap(placeholder) {
                    Ok(slot) => { fillers.0[fillers.1] = slot; fillers.1 += 1; }
                    Err(_)   => break,
                }
            }
        }
    }
    let reservation = scheduler::current_task_insert_cap(placeholder);
    #[cfg(feature = "spawn-full-table-test")]
    for &slot in &fillers.0[..fillers.1] { scheduler::current_task_remove_cap(slot); }
    let reserved = match reservation {
        Ok(slot) => slot,
        Err(e)   => {
            crate::kprintln!("task: SpawnImage of {} refused - {}'s capability table is full, so the new service's endpoint cap would have nowhere to go",
                name, scheduler::task_name(scheduler::current_task_slot()));
            return cap_err_to_i64(e);
        }
    };

    let spawned = crate::task::spawn_from_image(
        name,
        crate::loader::ImageSource::User { base: req.image_ptr, len: req.image_len as usize },
        req.core,
        req.memory_limit,
        req.flags & SPAWN_FLAG_REQ_RECV    != 0,
        req.flags & SPAWN_FLAG_REQ_CONSOLE != 0,
        &peers[..np],
        if ni > 0 { Some(&installs[..ni]) } else { None },
        req.privileges,
        req.probe_mode,
        req.hw_flags,
        req.dma_pages,
        req.bdf,
        req.flags & SPAWN_FLAG_PEERS_GRANT != 0,
        req.flags & SPAWN_FLAG_WATCHED     != 0,
        req.flags & SPAWN_FLAG_HANDOVER    != 0,
        req.hw_clock_hz,
    );
    // The placeholder goes whatever happened; on success the real cap takes the slot it leaves free.
    scheduler::current_task_remove_cap(reserved);
    match spawned {
        // Hand back a SEND|GRANT cap to the new endpoint, as `SpawnReturningEndpoint` does: the
        // spawner has to be able to record `name -> cap` for the service it just started, or it
        // cannot wire dependents to it and cannot re-wire them after a restart.
        //
        // Returned as SLOT + 1, so 0 unambiguously means "spawned, but this service has no recv
        // endpoint". `SpawnReturningEndpoint` returns the bare slot and therefore cannot tell slot 0
        // from no-endpoint; not repeating that here.
        Ok(Some(ep_id)) => {
            let rid    = crate::capability::cap::ResourceId::from(ep_id);
            let ep_cap = crate::capability::mint_cap(rid, Rights::SEND | Rights::GRANT);
            match scheduler::current_task_insert_cap(ep_cap) {
                Ok(slot) => slot as i64 + 1,
                Err(e)   => cap_err_to_i64(e),
            }
        }
        Ok(None) => 0,
        Err(crate::task::SpawnError::AlreadyRunning) => SPAWN_ALREADY_RUNNING,
        Err(_)   => -1,
    }
}

/// arg0 = name_ptr, arg1 = name_len.
///
/// Kills the named running task: marks Dead, kills endpoint, wakes blocked tasks.
/// Requires the `SERVICE_CONTROL` capability - validated by holdings below (§3.1 / §14.4;
/// `docs/service-control-cap.md`).
fn handle_kill(name_ptr: u64, name_len: u64) -> i64 {
    // §3.1 / §14.4: killing a service is a privileged action - it requires the
    // service_control capability. Without this gate `kill` was ambient authority
    // (any service could kill any non-trusted-root service). Like the other
    // name-taking syscalls it consumes both arg registers, so it validates by
    // holdings on the stable SERVICE_CONTROL resource. See
    // docs/service-control-cap.md.
    if !scheduler::current_task_holds_resource(
        crate::capability::SERVICE_CONTROL_RESOURCE, Rights::WRITE)
    {
        return cap_err_to_i64(CapError::CapNotHeld);
    }
    let len = name_len as usize;
    if len == 0 || len > crate::task::PEER_NAME_BYTES { return -1; }
    let name_bytes = match read_user_bytes(name_ptr, len) {
        Some(b) => b,
        None    => return -1,
    };
    let name = match core::str::from_utf8(name_bytes) {
        Ok(s)  => s,
        Err(_) => return -1,
    };
    // Path C / Phase 6: NO service is unkillable via this syscall - the only truly unkillable thing is
    // the kernel itself. The `supervisor` used to be rejected here (it was the non-restartable trusted
    // root); it is now **restartable** - the kernel respawns it on death, unconditionally and forever
    // (a bound would just re-introduce the reboot and hand an attacker a DoS - see
    // `task::poll_supervisor_respawn`). So a SERVICE_CONTROL holder (the `chaos` utility, the operator
    // control channel) may kill it, and the kernel recovers it. (`fs` and `block-driver` are
    // restartable too.) The shell still refuses a
    // *casual* `kill supervisor`/`restart supervisor` at the command layer (CORE_SERVICES); deliberate
    // chaos goes through `chaos kill-storm supervisor`.
    // The caller is named in the death notice: the cause is part of the kill, not a guess made later.
    if crate::task::kill_by_name(name, crate::task::Cause::Killed { by: scheduler::current_task_slot() }) {
        // Now that the kill has completed and no kernel locks are held, verify the invariant a kill
        // is most likely to break, §7.8: the cap table is still consistent (no cap carries a
        // generation beyond its resource's current generation). The generation bump only ever moves
        // resources forward, so all surviving caps stay stale-or-current. This is an O(active-caps)
        // walk; the kill path is not a per-syscall hot path, so it is an acceptable home for the
        // §7.8 check (see invariants/README.md). (A §6.2 TCB-alive assertion sat beside it, over an
        // EMPTY set since Phase 6 made the supervisor restartable - it checked nothing, and was
        // deleted 2026-10-10, `backlog/fixed/80` K20.)
        crate::invariants::assertions::assert_cap_table_consistent();
        // If the caller killed ITSELF (a SERVICE_CONTROL holder self-terminating - e.g. `chaos` at the
        // end of a run, so it does not linger in `observe`), it is now Dead. Do NOT return into the dead
        // task: its next instruction would hit "no running task" in block_and_reschedule. Switch away,
        // exactly like kill_current's tail; this never returns. A non-self kill falls through to Ok.
        if scheduler::current_task_is_dead() {
            scheduler::yield_current();
        }
        0
    } else { -1 }
}

/// `Exit` (57): end the caller, saying `status` in its death notice.
///
/// The same path a task that kills ITSELF takes (`handle_kill`'s tail): marked Dead with its cause, the cap
/// table checked, then switched away from for good. Only the cause differs, so a finished program is
/// reclaimed exactly as a killed one is and nothing new can go wrong in between.
fn handle_exit(status: u64) -> i64 {
    let slot = scheduler::current_task_slot();
    scheduler::kill_task_by_slot(slot, crate::task::Cause::Exited { status: status as u32 });
    crate::invariants::assertions::assert_cap_table_consistent();
    scheduler::yield_current();
    // A Dead task is never scheduled again; reaching here would be a scheduler bug, said loudly.
    crate::kprintln!("task: Exit returned to slot {} - it should never run again", slot);
    -1
}

/// Has this name already been reported as absent from the directory? Records it if not.
///
/// Bounded and heap-free (§26.6.1): a fixed table of names already warned about. When it fills, no new
/// names are reported - a deliberate ceiling, because the alternative is an unbounded log on a serial
/// wire that is already the system's bottleneck. Sixteen distinct names is more than the whole managed
/// roster, so filling it means something is acquiring names nobody declared.
///
/// **THIS IS NOT A SERVICE CATALOGUE, and the distinction matters because the kernel is under standing
/// orders to shrink one.** `I-service-table` pins the kernel's per-service POLICY - memory limits,
/// placement, what a named service may hold - as debt against a target of one entry, which it has
/// now reached (`supervisor`).
/// Nothing here is policy: this table changes no service's behaviour, grants nothing, is consulted by
/// no decision, and its entire effect is to suppress a duplicate LOG LINE. It is a dedup cache for
/// diagnostics that happens to be keyed by a string the caller supplied.
///
/// The alternative considered was a name-free counter - log the first N refusals of any name - which
/// stores nothing about userspace at all. It was rejected because it answers a worse question: the
/// failure this exists to make visible is one NAME failing repeatedly (293 lines for a single peer in
/// one chaos run), and a total cap reports the first few of a boot and then goes silent for everything
/// after, including the name that is actually broken.
fn warn_once_for(name: &str) -> bool {
    const MAX_NAMES: usize = 16;
    const NAME_MAX: usize = crate::task::PEER_NAME_BYTES;
    static SEEN: crate::smp::SpinLock<([[u8; NAME_MAX]; MAX_NAMES], [u8; MAX_NAMES], usize)> =
        crate::smp::SpinLock::new(([[0; NAME_MAX]; MAX_NAMES], [0; MAX_NAMES], 0));
    let b = name.as_bytes();
    if b.len() > NAME_MAX { return true; } // too long to remember; report it every time rather than never
    let mut g = SEEN.lock();
    let n = g.2;
    for i in 0..n {
        if g.1[i] as usize == b.len() && g.0[i][..b.len()] == *b { return false; }
    }
    if n == MAX_NAMES { return false; }
    let len = b.len();
    g.0[n][..len].copy_from_slice(b);
    g.1[n] = len as u8;
    g.2 = n + 1;
    true
}

/// arg0 = name_ptr, arg1 = name_len, arg2 = include_grant (1 asks for SEND|GRANT; honoured only for
/// an `ACQUIRE_ANY` holder, SEC-6 below).
///
/// Reacquire a fresh SEND cap to a named service (§14.2): looks up `name` in the kernel name
/// directory, mints the cap into the calling task's table, and returns the slot. **Gated (§3.1, see
/// the in-body comment):** the caller must hold `ACQUIRE_ANY` (operator/test) or have been spawned
/// with `name` as a send-peer (recovery). Returns -1 for a malformed name, `CapNotHeld` (-2) for a
/// caller with neither, `ACQUIRE_NAME_NOT_REGISTERED` (-20) or `ACQUIRE_CAP_TABLE_FULL` (-21).
fn handle_acquire_send_cap(name_ptr: u64, name_len: u64, include_grant: u64) -> i64 {
    let len = name_len as usize;
    if len == 0 || len > crate::task::PEER_NAME_BYTES { return -1; }
    let name_bytes = match read_user_bytes(name_ptr, len) {
        Some(b) => b,
        None    => return -1,
    };
    let name = match core::str::from_utf8(name_bytes) {
        Ok(s)  => s,
        Err(_) => return -1,
    };

    // §3.1: minting a SEND cap to a named service is privileged. Ungated, this was ambient send
    // authority (any task could acquire send rights to any service). Allowed only if the caller holds
    // the ACQUIRE_ANY capability (the operator/test instruments - shell, supervisor, probes - that
    // legitimately reach arbitrary services, e.g. chaos flooding / pipe sinks), OR `name` is one of the
    // send-peers the caller was SPAWNED with (`task_declares_peer` reads what the spawn path recorded,
    // §13.6; recovery: reacquiring a peer after it restarted, §14.2).
    let broad = scheduler::current_task_holds_resource(
        crate::capability::ACQUIRE_ANY_RESOURCE, Rights::WRITE);
    if !broad && !crate::task::current_task_declares_peer(name) {
        return cap_err_to_i64(CapError::CapNotHeld);
    }

    // Resolved WITH the generation of the life the name points at, read under the directory's lock, and
    // minted at it below - not at whatever holds the id by then (backlog/90 D5, `names::lookup_then`).
    let (ep_id, ep_gen) = match crate::ipc::names::lookup_then(name, |ep| {
        (ep, crate::capability::get_resource_generation(crate::capability::cap::ResourceId::from(ep)))
    }) {
        Some((id, Some(g))) => (id, g),
        Some((_, None)) => return ACQUIRE_NAME_NOT_REGISTERED, // named but not registered: mid-spawn
        None     => {
            // SAID, not swallowed - but ONCE PER NAME, because saying it every time was worse than
            // not saying it.
            //
            // This and the cap-table refusal below both returned a bare -1, so a service that could
            // not reacquire a peer had no way to learn WHY, and reported the peer as unresponsive. On
            // hardware that sent the reader after a `block-driver` which was alive the whole time with
            // an empty queue (invariant 12).
            //
            // Unconditional, it then produced 394 lines in one chaos run - 2.5% of the log, 293 of
            // them for a single name - on a wire already carrying 73% of its capacity. This refusal is
            // TRANSIENT and EXPECTED: peers are acquired before they are spawned at boot, and again
            // while one is mid-restart. The caller retries and recovers. The FIRST occurrence of a
            // name is the diagnostic; the next three hundred are the instrument competing with the
            // thing it is measuring. The cap-table refusal below is NOT rate-limited: it is rare,
            // permanent, and the one that actually strands a service.
            if warn_once_for(name) {
                crate::kprintln!(
                    "acquire: '{}' is not in the name directory - nothing to acquire (further occurrences for this name are not logged)", name);
            }
            return ACQUIRE_NAME_NOT_REGISTERED;
        }
    };

    let resource_id = crate::capability::cap::ResourceId::from(ep_id);
    // SEC-6: the GRANT right is only for the operator/test instruments (ACQUIRE_ANY holders) that
    // legitimately re-delegate reached caps - chaos flooding, pipe-sink wiring, the cap-transfer
    // tests (P3). A declared-peer acquirer is an ordinary service reacquiring its OWN peer for
    // recovery (§14.2); it only sends to it, never re-delegates it, so it gets SEND-only regardless
    // of `include_grant`. This stops a service self-minting a re-delegatable cap to a declared peer
    // (narrow to need, §8.5) - GRANT now follows the instrument permission, not the caller's request.
    let rights = if include_grant != 0 && broad {
        crate::capability::Rights::SEND | crate::capability::Rights::GRANT
    } else {
        crate::capability::Rights::SEND
    };
    let cap = crate::capability::mint_cap_at(resource_id, rights, ep_gen);

    match scheduler::current_task_insert_cap(cap) {
        Ok(slot) => slot as i64,
        Err(_)   => {
            // The caller's own table is full - the peer is fine. This is the failure that makes a
            // transient outage PERMANENT: once a service cannot hold one more cap it can never
            // reacquire anything again, so it stays broken until it is restarted. Naming it is the
            // difference between diagnosing that in one boot and chasing the peer for several.
            crate::kprintln!(
                "acquire: '{}' resolved, but the caller's capability table is FULL - it cannot hold the cap. This service will not recover until it is restarted.", name);
            ACQUIRE_CAP_TABLE_FULL
        }
    }
}

/// Syscall: DeriveCap (29) - duplicate a capability the caller holds **with GRANT**
/// into a fresh slot. arg0 = held cap slot, arg1 = flags (`DERIVE_ONCE`). Returns the
/// new slot, or a negative cap-error code; a cap with `ONCE` cannot be copied and is
/// refused with `CapInsufficientRights`.
///
/// This is the primitive that lets a service hand out many copies of one held endpoint
/// cap: it derives a copy per recipient and grants that copy away (via `SendWithCap`)
/// while retaining the original. Sound and
/// non-escalating (§7.3): the copy carries the *same* resource, generation, and
/// rights - never wider; `DERIVE_ONCE` adds only `ONCE`, which takes authority away -
/// and the GRANT gate means the caller could already transfer
/// the whole cap wholesale, so duplicating it grants no authority it lacked. Endpoint
/// caps already permit many concurrent senders, so duplication matches the IPC model.
/// The generation check inside `current_task_lookup_cap` also forbids deriving from a stale cap.
fn handle_derive_cap(held_slot: u64, flags: u64, _a2: u64) -> i64 {
    let held = match scheduler::current_task_lookup_cap(held_slot as usize, Rights::GRANT) {
        Ok(c)  => c,
        Err(e) => return cap_err_to_i64(e),
    };
    // The rule is `Capability::derived`, proved by Creusot: a copy of a one-shot cap would be a second shot.
    let copy = match held.derived(flags & DERIVE_ONCE != 0) {
        Some(c) => c,
        None    => return cap_err_to_i64(CapError::CapInsufficientRights),
    };
    match scheduler::current_task_insert_cap(copy) {
        Ok(slot) => slot as i64,
        Err(_)   => -1, // cap table full
    }
}

// ---------------------------------------------------------------------------
// Syscall: SendWithCap (11) - send a message with an embedded capability.
// ---------------------------------------------------------------------------

/// `SendWithCap`'s arg0, bit 15: refuse with `QueueFull` rather than wait.
const SEND_CAP_NO_WAIT: u64 = 1 << 15;

/// arg0 = (grant_slot << 16) | endpoint_slot
/// arg1 = msg_ptr (user VA)
/// arg2 = msg_len
///
/// Validates SEND on the endpoint cap and GRANT on the cap to transfer.
/// Embeds the cap in the message, enqueues, then removes the cap from the
/// sender's table (§7.6 - cap moved exactly once).
///
/// Returns `CapNotGrantable` (-4) if the grant cap lacks the GRANT right, so
/// the sender knows the cap was NOT transferred (it remains in their table).
///
/// Bit 15 of arg0 (`SEND_CAP_NO_WAIT`; a slot is below 64) asks for `TrySend`'s answer to a full queue: `QueueFull`, with nothing
/// sent and the cap still the sender's. Without it a service that gives a capability to a program it does not trust
/// could be held for ever by one that never receives.
fn handle_send_with_cap(packed: u64, msg_ptr: u64, msg_len: u64) -> i64 {
    let no_wait       = packed & SEND_CAP_NO_WAIT != 0;
    let endpoint_slot = (packed & 0xFFFF & !SEND_CAP_NO_WAIT) as usize;
    let grant_slot    = ((packed >> 16) & 0xFFFF) as usize;

    // 1. Validate endpoint cap (SEND right required).
    let endpoint_cap = match scheduler::current_task_lookup_cap(endpoint_slot, Rights::SEND) {
        Ok(c)  => c,
        Err(e) => return cap_err_to_i64(send_refusal(endpoint_slot, e)),
    };
    let endpoint_id = EndpointId(endpoint_cap.resource_id.0);

    // 2. Validate grant cap (GRANT right required).
    //    CapInsufficientRights → CapNotGrantable so the caller gets the exact
    //    error code from §7.7 rather than the generic rights-failure code.
    let cap_to_grant = match scheduler::current_task_lookup_cap(grant_slot, Rights::GRANT) {
        Ok(c)  => c,
        Err(crate::capability::cap::CapError::CapInsufficientRights) =>
            return cap_err_to_i64(crate::capability::cap::CapError::CapNotGrantable),
        Err(e) => return cap_err_to_i64(e),
    };

    // 3. Build message with embedded cap.
    let mut msg = Message::empty();
    if let Err(e) = build_message(&mut msg, msg_ptr, msg_len) { return e; }
    msg.caps[0]   = Some(cap_to_grant);
    msg.cap_count = 1;
    msg.call      = endpoint_cap.call;   // a reply may carry a capability (`Capability::call`)

    let my_slot = scheduler::current_task_slot();

    // 4. Enqueue; remove cap from sender on success (cap is now in the message).
    //    On QueueFull the message (with cap) is stored in the routing table as
    //    a blocked-sender record; remove the cap from the sender's table so it
    //    is not duplicated.
    //    Asked not to wait, no sender is recorded, and QueueFull is an error like any other: the cap stays.
    let waiter = if no_wait { None } else { Some(my_slot) };
    match crate::ipc::routing::enqueue(endpoint_id, &msg, endpoint_cap.generation, waiter) {
        Ok(Some(receiver_slot)) => {
            scheduler::current_task_remove_cap(grant_slot);
            scheduler::current_task_spend_once(endpoint_slot);
            scheduler::wake_by_slot(receiver_slot, 0);
            0
        }
        Ok(None) => {
            scheduler::current_task_remove_cap(grant_slot);
            scheduler::current_task_spend_once(endpoint_slot);
            0
        }
        Err(IpcError::QueueFull) if !no_wait => {
            // Cap is now embedded in the message held by the routing table.
            scheduler::current_task_remove_cap(grant_slot);
            scheduler::current_task_spend_once(endpoint_slot);
            scheduler::block_and_reschedule(TaskState::BlockedOnSend)
        }
        Err(e) => ipc_err_to_i64(e), // failure before delivery - cap stays
    }
}

// ---------------------------------------------------------------------------
// Syscall: Call (41) - synchronous request + death-aware wait for the reply (§8, §8.6).
// ---------------------------------------------------------------------------

/// arg0 = (reply_grant_slot << 16) | target_endpoint_slot
/// arg1 = buf_ptr (in/out, MAX_MESSAGE_SIZE): the request payload on entry; the reply is written
///        back into the same buffer on return.
/// arg2 = (recv_slot << 16) | request_length. Three 16-bit slots + the length are packed into two
///        32-bit-safe args (NOT one 48-bit arg): the ARM 32-bit syscall ABI carries each arg in one
///        register and would truncate a value above 32 bits, dropping `recv_slot` (userspace-audit
///        A-U1). A request never exceeds one 4 KiB message (< 0xFFFF), so `recv` rides the high half.
///
/// seL4-style synchronous CALL. Sends the request to the `target` endpoint carrying `reply_grant`
/// as a one-shot reply cap (the caller's own endpoint, so the peer can reply to it), then blocks on
/// the caller's own endpoint (`recv_slot`) for the reply. It wakes with the reply (normal), or - if
/// `target` dies before replying - with `ReplyDead` (returns -12). This is the reply-side twin of
/// the existing "blocked sender wakes with `EndpointDead` when its target endpoint closes" (§8.6):
/// same generation/liveness mechanism, surfaced on the *reply* wait. The kernel learns only about a
/// **reply cap** and its death semantics - never "request/reply" (§26.10): it tracks the target
/// endpoint a blocked caller awaits and wakes it if that endpoint dies. Lets an interdependent
/// service wait on truth without hanging (Commandment VIII).
///
/// Returns the reply length (>= 0), or a negative error: -12 `ReplyDead` (peer died awaiting reply),
/// -7 `EndpointDead` (peer dead before the request was delivered), or a cap error.
fn handle_call(packed: u64, buf_ptr: u64, recv_len: u64) -> i64 {
    let target_slot = (packed & 0xFFFF) as usize;
    let reply_slot  = ((packed >> 16) & 0xFFFF) as usize;
    let recv_slot   = ((recv_len >> 16) & 0xFFFF) as usize;
    let req_len     = recv_len & 0xFFFF;
    // `Call` (41): the SDK allocates its own MAX_PAYLOAD buffer internally, so the full message size
    // is the honest capacity here - this is the assumption `CallDeadline` could not make.
    do_call(target_slot, reply_slot, recv_slot, buf_ptr, req_len, 0, MAX_MESSAGE_SIZE, None, None)
}

/// `Call` with a deadline in SECONDS. Three cap slots pack into `a0` (8 bits each - a task holds at
/// most `MAX_CAPS_PER_TASK` = 64, so six bits suffice and eight leave room), because the ARM 32-bit
/// ABI truncates every argument to one register and the original three-16-bit-field layout had no
/// space left for a fourth value. Length and deadline share `a2`.
fn handle_call_deadline(slots: u64, buf_ptr: u64, len_secs: u64) -> i64 {
    let target_slot = (slots & 0xFF) as usize;
    let reply_slot  = ((slots >> 8) & 0xFF) as usize;
    let recv_slot   = ((slots >> 16) & 0xFF) as usize;
    let req_len     = len_secs & 0xFFFF;
    // How big the caller's reply buffer is, as a power-of-two class the SDK packs into arg0's spare
    // nibble (see `call_deadline_into`). 0 means an SDK that predates this and could not say - treat
    // that as the old assumption so an unpatched caller is no worse off than before.
    let reply_buf_cap = { let c = (slots >> 24) & 0xF; if c == 0 { MAX_MESSAGE_SIZE } else { (1usize << c).min(MAX_MESSAGE_SIZE) } };
    let secs        = (len_secs >> 16) & 0xFFFF;
    do_call(target_slot, reply_slot, recv_slot, buf_ptr, req_len, secs, reply_buf_cap, None, None)
}

/// The caller's memory for an attachment: what goes with the request, and the room for what comes back.
struct Attached { give: u64, give_len: usize, take: u64, room: usize }

/// `CallAttached` (60). `packed` = target slot | reply slot << 8 | receive slot << 16 | right << 24, so the capabilities are checked before
/// anything else is read. A right of 0 calls an endpoint; any other calls the owner of the delegated resource in the target slot, as
/// `ResourceInvoke` does, with that right. `desc` points at [`CALL_DESC`] bytes, little-endian: six `u32` (version 1, seconds, message length,
/// message room, bytes to give, room to take into) and three `u64` pointers (message, give, take).
///
/// Returns the reply's length in the low 13 bits and the length of its attachment above them. `QueueFull`: no place was free, the request
/// did not leave, and the reply capability is still the caller's.
fn handle_call_attached(packed: u64, desc: u64, desc_len: u64) -> i64 {
    const CALL_DESC: usize = 48;
    let slot = |i: u32| ((packed >> (8 * i)) & 0xFF) as usize;
    let right = ((packed >> 24) & 0xFF) as u8;
    let resource = if right == 0 {
        None
    } else {
        // The right is the caller's claim, checked against its capability and passed to the owner. `resource_owner` refuses `ONCE`.
        let cap = match scheduler::current_task_lookup_cap(slot(0), Rights(right)) {
            Ok(c)  => c,
            Err(e) => return cap_err_to_i64(send_refusal(slot(0), e)),
        };
        match resource_owner(&cap, Rights(right)) {
            Ok((ep, gen)) => Some(Target { cap, ep, gen, right }),
            Err(e)        => return e,
        }
    };
    if desc_len as usize != CALL_DESC { return -1; }
    let Some(b) = read_user_bytes(desc, CALL_DESC) else { return -1 };
    let word = |i: usize| u32::from_le_bytes([b[i * 4], b[i * 4 + 1], b[i * 4 + 2], b[i * 4 + 3]]);
    let ptr  = |i: usize| (word(6 + i * 2) as u64) | ((word(7 + i * 2) as u64) << 32);
    let room = word(3) as usize;
    if word(0) != 1 || room > MAX_MESSAGE_SIZE { return -1; }
    let with = Attached { give: ptr(1), give_len: word(4) as usize, take: ptr(2), room: word(5) as usize };
    do_call(slot(0), slot(1), slot(2), ptr(0), word(2) as u64, word(1) as u64, room, resource, Some(with))
}

/// `Attachment` (61). `arg0` = reply capability slot | half << 8 (0: what was sent, 1: the answer) | offset << 16. Copies `len` bytes to or from
/// `ptr` and returns how many; with `len` 0, how many were sent, or how many the caller has room for.
///
/// The authority is the reply capability: it carries the number of one call, so it opens that call's place and no other, and nothing once the
/// call is over.
fn handle_attachment(packed: u64, ptr: u64, len: u64) -> i64 {
    use crate::ipc::attach::{claim, size, Half};
    let cap = match scheduler::current_task_lookup_cap((packed & 0xFF) as usize, Rights::SEND) {
        Ok(c)  => c,
        Err(e) => return cap_err_to_i64(e),
    };
    if cap.call == 0 { return cap_err_to_i64(CapError::CapWrongScope); }
    let half = match (packed >> 8) & 0xFF { 0 => Half::Sent, 1 => Half::Answer, _ => return -1 };
    let off = ((packed >> 16) & 0xFFFF) as usize;
    if len == 0 {
        return size(cap.resource_id.0, cap.call, half).map_or_else(ipc_err_to_i64, |n| n as i64);
    }
    if len as usize > crate::ipc::attach::ATTACH_MAX { return ipc_err_to_i64(IpcError::MessageTooLarge); }
    let c = match claim(cap.resource_id.0, cap.call, scheduler::current_task_slot(), half, off, len as usize) {
        Ok(c)  => c,
        Err(e) => return ipc_err_to_i64(e),
    };
    let n = c.len();
    let copied = match half {
        Half::Sent   => crate::memory::attach::copy_out(&c, ptr),
        Half::Answer => crate::memory::attach::copy_in(&c, ptr),
    };
    c.done(copied);
    if copied { n as i64 } else { -1 }
}

/// Copy a reply's attachment out to the caller that waited for it. `Err`: the caller's memory could not be written.
fn collect(held: &crate::ipc::attach::Held, take: u64) -> Result<usize, i64> {
    let c = held.collect().map_err(ipc_err_to_i64)?;
    let n = c.len();
    let copied = crate::memory::attach::copy_out(&c, take);
    c.done(copied);
    if copied { Ok(n) } else { Err(-1) }
}

/// The endpoint that owns the delegated resource `cap` names, and the life of it that minted the resource (7.10): where an invocation of
/// `cap` goes. `cap` has been checked to hold `right`. `ONCE` is a limit and not a right, and a spent capability holds it alone, so asking
/// for it is refused here.
fn resource_owner(cap: &Capability, right: Rights) -> Result<(EndpointId, crate::capability::generation::Generation), i64> {
    use crate::capability::delegated;
    if right.contains(Rights::ONCE) { return Err(cap_err_to_i64(CapError::CapInsufficientRights)); }
    if !delegated::is_delegated(cap.resource_id) { return Err(cap_err_to_i64(CapError::CapWrongScope)); }
    delegated::owner_route(cap.resource_id)
        .map(|(o, g)| (EndpointId(o), crate::capability::generation::Generation(g)))
        .ok_or(ipc_err_to_i64(IpcError::EndpointDead)) // the resource was freed
}

/// Where a call goes: the capability it is made on and where that leads.
struct Target {
    cap: Capability,
    ep: EndpointId,
    gen: crate::capability::generation::Generation,
    /// The right checked on a delegated resource, for its owner to read. 0 for a call of an endpoint.
    right: u8,
}

/// The body all three share. `deadline_secs` of 0 blocks forever, exactly as `Call` always has. `resource` and `with` are
/// `CallAttached`'s.
fn do_call(
    target_slot: usize, reply_slot: usize, recv_slot: usize,
    buf_ptr: u64, req_len: u64, deadline_secs: u64, reply_buf_cap: usize,
    resource: Option<Target>, with: Option<Attached>,
) -> i64 {

    // 1. Validate the three caps: SEND to the peer, GRANT on the reply cap, RECV on our own endpoint.
    //    A resource was checked already, with the right its caller named (`handle_call_attached`).
    let Target { cap: target_cap, ep: target_ep, gen: target_gen, right } = match resource {
        Some(t) => t,
        None => match scheduler::current_task_lookup_cap(target_slot, Rights::SEND) {
            Ok(c)  => Target { ep: EndpointId(c.resource_id.0), gen: c.generation, cap: c, right: 0 },
            Err(e) => return cap_err_to_i64(send_refusal(target_slot, e)),
        },
    };

    // CapInsufficientRights -> CapNotGrantable so the caller learns the reply cap was NOT transferred.
    let reply_cap = match scheduler::current_task_lookup_cap(reply_slot, Rights::GRANT) {
        Ok(c)  => c,
        Err(CapError::CapInsufficientRights) => return cap_err_to_i64(CapError::CapNotGrantable),
        Err(e) => return cap_err_to_i64(e),
    };

    let recv_cap = match scheduler::current_task_lookup_cap(recv_slot, Rights::RECV) {
        Ok(c)  => c,
        Err(e) => return cap_err_to_i64(e),
    };
    let recv_ep = EndpointId(recv_cap.resource_id.0);

    // The reply cap must name the endpoint this call waits on (8.2): it carries the call's number to
    // whoever answers, and the answer is looked for only here, so a cap to anywhere else would put a reply
    // where nothing waits for it. Every reply cap the SDK, `gs` and every package built against them
    // makes is to the caller's own mailbox. It need NOT be one-shot: a package built before reply caps
    // were (2026-11-01) passes an ordinary one, and the kernel makes the copy it sends one-shot below.
    if reply_cap.resource_id.0 != recv_ep.0 {
        // Loud, at each power of two, as the kernel says of every misused cap here (invariant 12).
        static WRONG_REPLY_CAPS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
        let n = WRONG_REPLY_CAPS.fetch_add(1, core::sync::atomic::Ordering::Relaxed) + 1;
        if n.is_power_of_two() {
            crate::kprintln!("call: {} refused - its reply cap names endpoint {}, but the call awaits on {} ({} so far)",
                scheduler::task_name(scheduler::current_task_slot()), reply_cap.resource_id.0, recv_ep.0, n);
        }
        return cap_err_to_i64(CapError::CapWrongScope);
    }

    // §3.1 (no ambient authority): every leg below required a validated cap (SEND/GRANT/RECV).

    // 2. The buffer is in/out: read the request from it now (`req_len` bytes), write the reply back
    //    into it later (at most `reply_buf_cap`), so validate it for the larger of the two. `Call`
    //    (41) passes MAX_MESSAGE_SIZE; a `CallDeadline` caller may declare a smaller buffer, which
    //    was validated for a full 4 KiB anyway until 2026-10-10 - a buffer near the end of the user
    //    range was refused although nothing would have touched past it (`backlog/fixed/80` K15).
    if req_len as usize > MAX_MESSAGE_SIZE { return ipc_err_to_i64(IpcError::MessageTooLarge); }
    if !validate_user_ptr(buf_ptr, (req_len as usize).max(reply_buf_cap)) { return -1; }

    // 2a. An attachment, before anything is sent: a place for it, and the bytes that go with the request. `held` gives the place back on every
    //     exit from here. With none free nothing has happened, and the reply cap is still the caller's.
    let held = match &with {
        None => None,
        Some(w) => {
            if w.give_len > 0 && !validate_user_ptr(w.give, w.give_len) || w.room > 0 && !validate_user_ptr(w.take, w.room) { return -1; }
            let (held, c) = match crate::ipc::attach::take(scheduler::current_task_slot(), w.give_len, w.room) {
                Ok(t)  => t,
                Err(e) => return ipc_err_to_i64(e),
            };
            let copied = crate::memory::attach::copy_in(&c, w.give);
            c.done(copied);
            if !copied { return -1; }
            Some(held)
        }
    };

    // 3. Build the request with the reply cap embedded (mirrors SendWithCap).
    let mut msg = Message::empty();
    if let Err(e) = build_message(&mut msg, buf_ptr, req_len) { return e; }
    // The call's number, taken before the request leaves so that a reply, however fast, finds its call
    // waiting. From here on EVERY exit ends the call (`end_call`), so nothing is awaited after it.
    let call_no = match crate::ipc::routing::begin_call(recv_ep, recv_cap.generation) {
        Ok(n)  => n,
        Err(e) => return ipc_err_to_i64(e),
    };
    if let Some(h) = &held { h.open(recv_ep.0, call_no); }
    // The copy that travels is numbered and one-shot. `ONCE` only takes authority away, the one bit a
    // derive may add (8.2, amendment 2026-11-01), and the caller's own cap leaves its table with the request.
    let mut numbered = reply_cap;
    numbered.call = call_no;
    numbered.rights = numbered.rights | Rights::ONCE;
    msg.caps[0]   = Some(numbered);
    msg.cap_count = 1;
    msg.call      = target_cap.call;
    if right != 0 {
        // As `ResourceInvoke`: which resource and which right, for the owner, and nobody can write it but the kernel (7.10).
        msg.badge_id    = target_cap.resource_id.0;
        msg.badge_right = right;
    }

    let my_slot = scheduler::current_task_slot();

    // The deadline bounds the WHOLE call, so it is fixed before the send. It was computed after the
    // send, so a request to a live peer whose queue was full and not draining blocked as a sender with
    // no deadline armed, and a "1 s" CallDeadline returned only when the peer drained or died - the
    // unbounded wait this syscall exists to replace (8.2, 26.6; backlog/90 D4).
    //
    // A tick IS a scheduler quantum and the quantum is 10 ms (§9.1), so a second is 100 of them.
    const TICKS_PER_SEC: u64 = 100;
    let deadline = if deadline_secs == 0 {
        0
    } else {
        scheduler::monotonic_ticks().wrapping_add(deadline_secs.saturating_mul(TICKS_PER_SEC))
    };

    // 4. Send the request to the peer, removing the reply cap once it is delivered/enqueued (exactly
    //    as SendWithCap). On a full queue we block as a sender; the peer dying there wakes us with
    //    EndpointDead via the existing kill_endpoint blocked-sender path (§8.6).
    match crate::ipc::routing::enqueue(target_ep, &msg, target_gen, Some(my_slot)) {
        Ok(Some(receiver_slot)) => {
            scheduler::current_task_remove_cap(reply_slot);
            scheduler::current_task_spend_once(target_slot);
            scheduler::wake_by_slot(receiver_slot, 0);
        }
        Ok(None) => {
            scheduler::current_task_remove_cap(reply_slot);
            scheduler::current_task_spend_once(target_slot);
        }
        Err(IpcError::QueueFull) => {
            // The request (with reply cap) is now the routing table's pending-send; remove our copy.
            scheduler::current_task_remove_cap(reply_slot);
            scheduler::current_task_spend_once(target_slot);
            if deadline == 0 {
                let err = scheduler::block_and_reschedule(TaskState::BlockedOnSend);
                if err != 0 { crate::ipc::routing::end_call(recv_ep); return err; }   // peer died before the request was delivered
                // else: queue drained, request delivered - fall through to await the reply.
            } else {
                // Bounded: the timed-wake scan wakes a BlockedOnSend task at its deadline. A wake with 0
                // is either the delivery (`promote_waiter`) or the deadline, so ask which: the request
                // is either still recorded as waiting or it is not, and one lock decides that against a
                // racing delivery. On a timeout it is WITHDRAWN - never sent, so the peer never sees a
                // request whose caller has gone - and its embedded reply cap goes with it, as the SDK
                // already assumes for a timeout (the cap is the kernel's once the call is made).
                loop {
                    if scheduler::monotonic_ticks() >= deadline {
                        if crate::ipc::routing::withdraw_blocked_send(my_slot) {
                            scheduler::clear_wake_deadline(my_slot);
                            crate::ipc::routing::end_call(recv_ep);
                            return RECV_TIMED_OUT;
                        }
                        break; // delivered just in time
                    }
                    if !crate::ipc::routing::is_blocked_sending(my_slot) { break; } // delivered
                    scheduler::set_wake_deadline(my_slot, deadline);
                    let err = scheduler::block_and_reschedule(TaskState::BlockedOnSend);
                    scheduler::clear_wake_deadline(my_slot);
                    if err != 0 { crate::ipc::routing::end_call(recv_ep); return err; } // peer died before the request was delivered
                }
            }
        }
        // Failure before delivery (peer already dead): the reply cap was NOT transferred and stays in
        // the caller's table; the SDK reclaims it. (The copy stamped with the call's number went with the
        // refused message; the caller's own copy never carried one.)
        Err(e) => {
            crate::ipc::routing::end_call(recv_ep);
            return ipc_err_to_i64(e);
        }
    }

    // 5. Await the reply on our own endpoint, waking on the reply OR on the peer's death (ReplyDead).
    //    The loop re-evaluates after every wake, so a reply that arrived just before the peer died
    //    still wins over ReplyDead (call_dequeue returns the queued reply first).
    // Same shape as `handle_recv_timeout`'s bounded wait, deliberately: a deadline in monotonic
    // ticks, checked before each block, armed with `set_wake_deadline` so the timer wakes us, and
    // cleared on every exit. Reusing the proven pattern rather than inventing a second one.
    //
    // (The deadline was fixed before the send, above.)

    // WHERE A SLOW CALL ACTUALLY SPENDS ITS TIME - blocked, or going round this loop.
    //
    // `fs` measures ~870 ms for one 512-byte block round trip while `block-driver` measures under
    // 5 ms for the same request, so the time is in this path and not in the device. Two shapes
    // remain and they are opposite bugs: ONE block that nobody woke for 870 ms (a wake that was
    // never delivered, recovered later by a timer tick - an idle core's tick is deliberately
    // slowed, which would also explain why this is FASTER when the machine is busy), or MANY
    // blocks and wakes that each found nothing (a livelock round this loop). The count separates
    // them, and reading the wake path has not: every link in it is correct.
    let call_c0 = read_cycle_counter();
    let call_h0 = scheduler::core_idle_halts(scheduler::current_core_id());
    let mut call_blocks: u32 = 0;
    let result = loop {
        match crate::ipc::routing::call_dequeue(recv_ep, recv_cap.generation, target_ep, target_gen, my_slot, &mut msg) {
            Ok(()) => {
                // Refused, copied, then badge and capabilities, as every receive path: `deliver`. This path
                // installed the reply's capabilities BEFORE refusing an oversized reply - D27, missed here.
                // The attachment first: if it cannot be handed over the reply is not either, and its capabilities go with it.
                let took = match (&held, &with) { (Some(h), Some(w)) => collect(h, w.take), _ => Ok(0) };
                match took {
                    Ok(n) => {
                        let r = hand_over("call", recv_ep, &msg, buf_ptr, reply_buf_cap);
                        break if r < 0 { r } else { r | ((n as i64) << 13) };
                    }
                    Err(e) => {
                        crate::kprintln!("call: a reply's attachment could not be handed to '{}' - the reply is dropped",
                            scheduler::current_task_name());
                        if crate::ipc::routing::lands(&msg) { crate::ipc::routing::landed(recv_ep); }
                        break e;
                    }
                }
            }
            Err(IpcError::QueueEmpty) => {
                call_blocks = call_blocks.saturating_add(1);
                // call_dequeue recorded us as blocked-in-call awaiting target_ep; block now. The wake
                // result is intentionally ignored: we loop and let call_dequeue re-derive the terminal
                // condition (queued reply -> Ok; target dead -> ReplyDead; our endpoint dead -> EndpointDead).
                if deadline != 0 && scheduler::monotonic_ticks() >= deadline {
                    break RECV_TIMED_OUT;
                }
                if deadline != 0 {
                    scheduler::set_wake_deadline(my_slot, deadline);
                }
                // The wake result is NOT returned, as the comment above has always said and the code did
                // not do: a replier that queued its reply, woke us with 0 and then died before we ran had
                // its death overwrite the wake with ReplyDead, and we returned that with the reply sitting
                // in the mailbox - where, if the replier respawned on the same id, the next Call to it would
                // have taken that orphan as its answer (backlog/90 D6). call_dequeue reads the truth: the
                // reply if it is there, ReplyDead only when the target is dead AND nothing is queued.
                let _ = scheduler::block_and_reschedule(TaskState::BlockedOnRecv);
            }
            Err(e) => break ipc_err_to_i64(e),   // ReplyDead (-12) or EndpointDead (-7)
        }
    };
    scheduler::clear_wake_deadline(my_slot);
    // A Call that ends without its reply - a CallDeadline past its deadline, or a wait that failed -
    // leaves what call_dequeue step 3 recorded: the caller as its mailbox's blocked receiver, and the
    // call as awaiting `target_ep`. Both must go before returning: the first made a late reply wake a
    // task no longer waiting for it, the second made `target_ep`'s later death wake it with ReplyDead
    // in whatever it was doing by then (backlog/90 D2). No-ops when a reply consumed them.
    crate::ipc::routing::withdraw_receiver(recv_ep, my_slot);
    crate::ipc::routing::clear_call_await(my_slot);
    crate::ipc::routing::end_call(recv_ep);

    // Bounded and quiet: 100 ms is far past any healthy call, so a healthy machine prints nothing,
    // and past it only every 256th, so a slow system cannot drown itself in reports about being
    // slow - at 16 it did exactly that, adding a serial write inside the IPC path of a machine that
    // was already a second per round trip, and the keyboard stopped answering entirely
    // (26.6, 26.7). Uses the cycle counter this file already reads safely for InspectKernel, so the
    // grandfathered `unsafe` floor here (18.5) is untouched.
    let call_us = scheduler::cycles_to_us(read_cycle_counter().wrapping_sub(call_c0));
    if call_us >= 100_000 {
        static SLOW_CALLS: portable_atomic::AtomicU64 = portable_atomic::AtomicU64::new(0);
        let n = SLOW_CALLS.fetch_add(1, core::sync::atomic::Ordering::Relaxed) + 1;
        if n <= 3 || n % 256 == 0 {
            crate::kprintln!(
                "call: slot {} waited {} us across {} blocks, {} core halts (slow #{})",
                my_slot, call_us, call_blocks,
                scheduler::core_idle_halts(scheduler::current_core_id())
                    .saturating_sub(call_h0),
                n);
        }
    }
    result
}

// ---------------------------------------------------------------------------
// Syscall: ResourceMint (30) - allocate a delegated resource + mint a cap (§7.10, P2).
// ---------------------------------------------------------------------------

/// arg0 = rights bitfield for the minted cap, arg1 = user ptr to receive the u64 ResourceId,
/// arg2 = unused.
///
/// Gated by `RESOURCE_MINT_RESOURCE` (WRITE). Allocates a fresh delegated resource owned by
/// the caller's endpoint, mints a cap with the requested rights into the caller's table,
/// writes the new `ResourceId` to `*arg1`, and returns the cap slot. The caller (`fs`) records
/// `ResourceId → file` and GRANT-transfers a narrowed copy to a client (file-as-capability).
fn handle_resource_mint(rights_bits: u64, out_id_ptr: u64, _a2: u64) -> i64 {
    use crate::capability::{delegated, mint_cap, RESOURCE_MINT_RESOURCE};
    // §3.1: minting a delegated resource requires the RESOURCE_MINT authority (held by `fs`).
    if !scheduler::current_task_holds_resource(RESOURCE_MINT_RESOURCE, Rights::WRITE) {
        return cap_err_to_i64(CapError::CapNotHeld);
    }
    let owner = match scheduler::current_task_endpoint() {
        Some(e) => e.0, // delegated band tracks the owner endpoint as a raw u64
        None    => return -1, // a service with no endpoint cannot own resources
    };
    // Only file-meaningful rights may ride a delegated cap (READ/WRITE), plus GRANT to transfer.
    let allowed = Rights::READ | Rights::WRITE | Rights::GRANT;
    let rights = Rights((rights_bits as u8) & allowed.0);
    // With the owner endpoint's generation - this caller's own, it being alive - so the resource's
    // invocations reach this life of the owner and no successor on a reused id (backlog/90 D5).
    let owner_gen = crate::ipc::routing::get_generation(EndpointId(owner)).0;
    let id = match delegated::allocate_for(owner, owner_gen) {
        Some(i) => i,
        None    => {
            // Band full. The comment here said "loud", and nothing said anything: the caller got the
            // same -1 as for a cap table that is full or an id it could not be told, so a band leak
            // (D26's unrevoked remount, say) read as an ordinary refusal. Said here, the first time
            // and every 64th, naming the owner, since it is the owner's leak or the owner's load.
            static BAND_FULL: portable_atomic::AtomicU64 = portable_atomic::AtomicU64::new(0);
            let n = BAND_FULL.fetch_add(1, core::sync::atomic::Ordering::Relaxed) + 1;
            if n == 1 || n % 64 == 0 {
                crate::kprintln!(
                    "kernel: resource mint REFUSED - the delegated band is full ({} slots), owner endpoint {} ({} refusal(s) so far)",
                    delegated::DELEGATED_CAP, owner, n);
            }
            return -1;
        }
    };
    // A minter killed from another core while it was in this syscall may have had its band already
    // released (`release_owner`, on the kill path). A slot claimed after that would outlive its owner:
    // nothing would free it, and the next holder of this endpoint id would receive its invocations
    // (backlog/90 D14). Asked AFTER the claim, so a kill either released it or sees it here.
    if scheduler::current_task_is_dead() {
        delegated::release(id);
        return -1;
    }
    let cap = mint_cap(id, rights);
    let slot = match scheduler::current_task_insert_cap(cap) {
        Ok(s)  => s,
        Err(_) => { delegated::release(id); return -1; } // cap table full - don't leak the id
    };
    if !write_user_bytes(out_id_ptr, &id.0.to_le_bytes()) {
        // The caller cannot be told the id, so it cannot use or revoke what was minted: take both
        // back rather than leave a resource and a cap no one will ever release. They leaked until
        // 2026-10-10 (`backlog/fixed/80` K15). The cap was only ever in the caller's table.
        scheduler::current_task_remove_cap(slot);
        let _ = delegated::revoke_owned(id, owner);
        return -1;
    }
    slot as i64
}

// ---------------------------------------------------------------------------
// Syscall: ResourceInvoke (31) - use a delegated (file) cap (§7.10, P2).
// ---------------------------------------------------------------------------

/// arg0 = (right_bits << 24) | (reply_grant_slot << 12) | file_cap_slot - ONE 32-bit word, because a
/// syscall argument is one register and that register is 32 bits on a 32-bit target (see the SDK's
/// `resource_invoke`: a field above bit 31 is truncated away on arm32).
/// arg1 = msg_ptr (user VA), arg2 = msg_len.
///
/// The "use = send" of a delegated resource cap. Validates the file cap carries `right_bits`
/// (a READ-only cap invoking with WRITE fails `CapInsufficientRights` - non-escalation, §7.3),
/// then routes the message to the owning service's endpoint with the badge carried in the
/// **kernel-set `Message` fields** `badge_id`/`badge_right` (unforgeable - an ordinary `send`
/// leaves them 0), and an embedded reply cap exactly as `SendWithCap`. The owner reads the badge
/// (via `LastRecvBadge`) to know which resource + which right the kernel validated; it never
/// trusts the client, and the kernel never learns the operation.
fn handle_resource_invoke(packed: u64, msg_ptr: u64, msg_len: u64) -> i64 {
    let file_slot  = (packed & 0xFFF) as usize;
    let reply_slot = ((packed >> 12) & 0xFFF) as usize;
    let right_bits = ((packed >> 24) & 0xFF) as u8;
    let required   = Rights(right_bits);

    // `ONCE` is a limit and not a right, and the owner reads this byte as the right the kernel checked. A
    // spent cap holds `ONCE` alone, so asking for that bit would pass the check below, and so would asking
    // for nothing, which any cap passes.
    if right_bits == 0 || required.contains(Rights::ONCE) {
        return cap_err_to_i64(CapError::CapInsufficientRights);
    }

    // 1. Validate the file cap holds the requested right (generation + rights, global table).
    let file_cap = match scheduler::current_task_lookup_cap(file_slot, required) {
        Ok(c)  => c,
        Err(e) => return cap_err_to_i64(send_refusal(file_slot, e)),
    };
    let (owner, owner_gen) = match resource_owner(&file_cap, required) { Ok(t) => t, Err(e) => return e };

    // 2. Validate the embedded reply cap (GRANT) so the owner can reply (reply-cap pattern).
    let reply_cap = match scheduler::current_task_lookup_cap(reply_slot, Rights::GRANT) {
        Ok(c)  => c,
        Err(CapError::CapInsufficientRights) => return cap_err_to_i64(CapError::CapNotGrantable),
        Err(e) => return cap_err_to_i64(e),
    };

    // 3. Build the message: the client's payload UNCHANGED, with the badge carried in
    //    kernel-set Message fields (NOT prepended to the payload). The badge is unforgeable:
    //    only this handler - after validating the cap above - sets it; an ordinary `send`
    //    leaves it 0, so the owner can trust a badged message is a real cap invocation and not
    //    a payload a client crafted over a plain send (§7.10).
    let mut msg = Message::empty();
    if let Err(e) = build_message(&mut msg, msg_ptr, msg_len) { return e; }
    msg.badge_id    = file_cap.resource_id.0;
    msg.badge_right = right_bits;
    msg.caps[0]   = Some(reply_cap);
    msg.cap_count = 1;

    // 4. Route to the owner endpoint, at the generation the OWNER had when it minted this resource. This
    //    passed the owner's CURRENT generation, which a successor on a reused owner id has too, so the 8.7
    //    check could never refuse it and a file op reached a service that never minted the file (SEC-40,
    //    backlog/90 D5). A live owner matches; a dead or reused one gets EndpointDead via check_live.
    let my_slot   = scheduler::current_task_slot();
    match crate::ipc::routing::enqueue(owner, &msg, owner_gen, Some(my_slot)) {
        Ok(Some(receiver_slot)) => {
            scheduler::current_task_remove_cap(reply_slot);
            scheduler::current_task_spend_once(file_slot);
            scheduler::wake_by_slot(receiver_slot, 0);
            0
        }
        Ok(None) => {
            scheduler::current_task_remove_cap(reply_slot);
            scheduler::current_task_spend_once(file_slot);
            0
        }
        Err(IpcError::QueueFull) => {
            scheduler::current_task_remove_cap(reply_slot);
            // The message is the routing table's now, as in `handle_send`.
            scheduler::current_task_spend_once(file_slot);
            scheduler::block_and_reschedule(TaskState::BlockedOnSend)
        }
        Err(e) => ipc_err_to_i64(e),
    }
}

// ---------------------------------------------------------------------------
// Syscall: ResourceRevoke (32) - revoke a delegated resource you own (§7.10, P2).
// ---------------------------------------------------------------------------

/// arg0 = `ResourceId` (u64). Owner-gated: succeeds only if the calling task's endpoint owns
/// the resource (ownership IS the capability check, §3.1). Bumps the generation so every
/// outstanding cap to it goes stale → next `ResourceInvoke` returns `CapRevoked` (§7.5).
fn handle_resource_revoke(id_lo: u64) -> i64 {
    use crate::capability::{delegated, ResourceId};
    let owner = match scheduler::current_task_endpoint() {
        Some(e) => e.0,
        None    => return -1,
    };
    if delegated::revoke_owned(ResourceId(id_lo), owner) { 0 } else { -1 }
}

// ---------------------------------------------------------------------------
// Syscall: ResourceHeld (58) - does any capability to a delegated resource you own still exist? (§7.10)
// ---------------------------------------------------------------------------

/// arg0 = `ResourceId` (u64). Returns 1 if a capability to it exists, 0 if none does, -1 if the caller's endpoint
/// does not own it. Owner-gated exactly as `handle_resource_revoke` is.
///
/// Messages on their way FIRST, then the tables: a capability only goes that way (`routing::in_flight` says why), so
/// looked for in that order one that moves meanwhile is met later, and "none" is never early. 0 is final: only the
/// owner can make another. Bounded: 96 endpoints of 17 messages, then 224 tables of 64 slots; about 0.15 ms on an
/// ordinary Pi 2 (backlog/fixed/142).
fn handle_resource_held(id_lo: u64) -> i64 {
    use crate::capability::{delegated, ResourceId};
    let id = ResourceId(id_lo);
    let owner = match scheduler::current_task_endpoint() {
        Some(e) => e.0,
        None    => return -1,
    };
    let life = match delegated::owned_life(id, owner) {
        Some(g) => g,
        None    => return -1,
    };
    if crate::ipc::routing::in_flight(id, life) { return 1; }
    scheduler::any_task_holds(id, life) as i64
}

// ---------------------------------------------------------------------------
// Syscall: TakePendingCap (12) - retrieve the next received cap slot.
// ---------------------------------------------------------------------------

/// No arguments.
///
/// Returns the next pending received cap slot as a non-negative i64, or -1 if
/// no pending caps remain.  The slot is into the calling task's own cap table;
/// it was inserted by handle_recv when it processed an embedded cap.
fn handle_take_pending_cap() -> i64 {
    match scheduler::pop_pending_recv_cap() {
        Some(slot) => slot as i64,
        None       => -1,
    }
}

// ---------------------------------------------------------------------------
// Syscall: AllocMem (6) - dynamic page allocation within the task's budget.
// ---------------------------------------------------------------------------

/// arg0 = size in bytes to allocate (must be > 0).
///
/// No capability required - the task's budget is implicitly granted at spawn
/// from the memory limit in its spawn request (§10.2, §13.6; implicit authority).
///
/// Returns the virtual address of the newly-mapped region on success, or a
/// negative error code:
///   -11  AllocDenied - request would exceed the task's memory limit.
///   -1   other failure (physical memory exhausted; partial allocation left mapped).
fn handle_alloc_mem(size: u64) -> i64 {
    if size == 0 { return -1; }

    // Reserve budget and obtain the base virtual address to map from.
    let base_va = match scheduler::current_task_claim_alloc(size) {
        Some(va) => va,
        None     => return -11, // AllocDenied
    };

    let pages = (size + 4095) / 4096;
    // User-space read/write pages, not executable.
    let flags = (PageFlags::PRESENT | PageFlags::WRITABLE
                 | PageFlags::USER   | PageFlags::NO_EXEC).bits();

    for i in 0..pages {
        let va = base_va + i * 4096;
        // SEC-21: the frame is ZEROED before it becomes user-readable - `alloc_frame` may return one still
        // holding a dead task's contents, and AllocMem needs no capability. And a frame that cannot be
        // mapped goes back to the allocator: it was leaked here (backlog/90 D27, A10-15).
        // `alloc_zeroed_placed` keeps both in the permitted memory/ layer (§18.5); this stays safe.
        let placed = alloc_zeroed_placed(|phys| {
            // SAFETY: va is in the task heap range (`TASK_HEAP_VA_START`+); phys is from the
            // allocator; the task's page table is the active CR3 during this syscall.
            unsafe { map_in_active_tables(va, phys, flags) }
        });
        let mapped = match placed {
            None => return -1, // physical memory exhausted; budget already updated
            Some(r) => r,
        };
        if let Err(e) = mapped {
            // SAID, not just refused: a bare -1 told the caller "no memory" while 8 GiB sat free - the
            // fault was the mapping, and only this line can say which page and why.
            crate::kprintln!("alloc_mem: '{}' page {} of {} at {:#x} could not be mapped ({:?})",
                scheduler::task_name(scheduler::current_task_slot()), i + 1, pages, va, e);
            return -1;
        }
        // Frame ownership passes to the page table (freed when task dies);
        // `Frame` is Copy/no-Drop, so there is nothing to release here.
    }

    base_va as i64
}

// ---------------------------------------------------------------------------
// Syscall: InspectKernel (13) - structured kernel state queries.
// ---------------------------------------------------------------------------

/// arg0 = query_id, arg1/arg2 = query-specific args.
///
/// query_id = 2: endpoint generation by name.
///   arg1 = name_ptr (user VA), arg2 = name_len.
///   Returns the current generation of the named endpoint as a non-negative
///   i64, or -1 if the name is not registered.
fn handle_inspect_kernel(query_id: u64, arg1: u64, arg2: u64) -> i64 {
    // THE LIST BELOW IS THE UNGATED SET, and it is written that way round on purpose: a query added
    // without thought lands on the GATED side, which is the safe default (§3.1). Ungated are
    // self-state (0 = own alloc bytes, 13 = do I own the console foreground), the cycle counter (3),
    // and task-neutral board/transport facts that disclose nobody's state: the input-ready flag (10),
    // the RTC and timing reads (11, 12, 16, 17), NIC identity and BAR, driver-presence bits, a hardware random word, the
    // EMMC base clock, the board MAC and which ethernet controller is on the SoC (14, 15, 18, 19, 20, 23, 29). And one that IS system-wide, deliberately: 28, the
    // seconds left on a pending power-off or reboot and which it is,
    // ungated so a pending shutdown can never be hidden (`docs/shutdown.md` 6). Every other query discloses another task's or system-wide state and requires the
    // INTROSPECT capability with READ (docs/introspection-capability.md).
    //
    // 9 and 22 are not here: both queries were REMOVED (see the notes at their old arms below). They
    // were listed until 2026-10-10 as dead entries (`backlog/fixed/80` K18), which made an AUTHORITY list
    // name two things that do not exist; an unknown query now falls on the gated side like any other,
    // and answers -1 to a holder.
    //
    // 21 is GATED (backlog/90 D23). It POPS a byte off the COM2 operator channel, so ungated it let any
    // task read and delete the commands meant for `control`, which holds INTROSPECT. A destructive read
    // of the operator's input is not a fact that "discloses nobody's state".
    if !matches!(query_id, 0 | 3 | 10 | 11 | 12 | 13 | 14 | 15 | 16 | 17 | 18 | 19 | 20 | 23 | 28 | 29 | 30)
        && !scheduler::current_task_holds_resource(
            crate::capability::INTROSPECT_RESOURCE, Rights::READ)
    {
        return cap_err_to_i64(CapError::CapNotHeld);
    }
    match query_id {
        0 => scheduler::current_task_alloc_bytes() as i64,
        1 => crate::ipc::routing::count_live_endpoints() as i64,
        3 => read_cycle_counter() as i64,
        // (9 was the framebuffer console's rows/cols. DELETED: terminal geometry is derived from the
        // safe-area inset, the cell size and the font-scale rule, which now live in the `console`
        // SERVICE - so the kernel cannot answer it without keeping a second copy of facts it does not
        // own. The shell asks the service. docs/console-service.md 9.7.)
        // Input-ready flag - set through `SignalInputReady` (27) by the `xhci` SERVICE when it
        // finishes setup (the last boot step). The shell watches it to auto-clear the boot screen.
        10 => crate::arch::imp::input_ready() as i64,
        // Wall-clock date/time from the hardware RTC, packed (see rtc.rs). Ungated
        // - the time of day is task-neutral hardware info, like the TSC (query 3).
        11 => crate::arch::imp::rtc::read_datetime() as i64,
        // Wall-clock datetime captured at boot (same packed layout as query 11). Pairs with
        // query 11 for `uptime` = now − boot, a portable wall-clock delta (a tick counter's rate
        // varies with the APIC timer mode). Task-neutral hardware info like the RTC, so ungated.
        12 => crate::arch::imp::rtc::boot_datetime() as i64,
        // Is the CALLING task the console foreground owner (may its console reads return bytes)? 1 if
        // foreground or unclaimed (normal), 0 if a foreground app (e.g. `chaos`, syscall 40) owns it.
        // Caller-specific, so ungated (like query 0). The muted shell polls this to stay quiet + redraw
        // its prompt only when it regains the keyboard.
        13 => crate::arch::imp::console_foreground_allows(scheduler::current_task_slot() as u32) as i64,
        // vendor | device<<16 of the PCI device THE CALLER WAS GRANTED at spawn (0 if it holds none):
        // nic-driver reads it to know which chip it drives (e1000 vs RTL8168). Caller-specific, so ungated
        // (like query 0): it tells a task about its own grant and nothing else. It answered for the FIRST
        // ethernet controller on the bus until 2026-12-14, which on a machine with two told a driver granted
        // one card the identity of the other - an answer that chose a device (backlog/fixed/129, 26.10).
        14 => caller_pci_device()
            .map_or(0, |d| d.vendor as u32 | ((d.device as u32) << 16)) as i64,
        // 29 = which ethernet controller is SOLDERED TO THE SOC (`task::soc_nic`: 0 none, 1 GENET, 2 DWMAC).
        // Query 14's twin for a controller on no bus, which has no vendor/device pair to report, so
        // nic-driver chooses its backend from what the boot probe FOUND rather than from the instruction
        // set (`backlog/fixed/21`). Task-neutral hardware info like 14, so ungated.
        29 => crate::arch::imp::soc_nic() as i64,
        // Which system-on-chip this is (`task::soc`). Ungated, as 29: task-neutral hardware info, and no authority.
        30 => crate::arch::imp::soc() as i64,
        // The first memory BAR of the PCI device the CALLER was granted, 0 if none: a diagnostic for the
        // driver (which BAR did the memory-BAR scan pick). Caller-specific like 14, and for the same reason.
        15 => caller_pci_device()
            .map_or(0, |d| crate::arch::imp::pci::first_memory_bar(&d)) as i64,
        // TSC ticks per 10 ms quantum, from the boot-time CPUID calibration (boot.rs). Ungated,
        // task-neutral timing (like the raw TSC, query 3): userspace turns a TSC delta into milliseconds
        // as `delta * 10 / this`. `ping` uses it for round-trip time. 0 if the TSC was not calibrated.
        16 => crate::arch::imp::boot::tsc_ticks_per_quantum() as i64,
        // Deglitched monotonic "now" in epoch seconds (rtc.rs now_epoch_monotonic): the wall clock with
        // backward / huge-forward CMOS misreads dropped. For time-DELTA deadlines
        // (request_with_reply_deadline) and pacing, where a raw RTC glitch (the "4383d" misread) would
        // expire a deadline instantly. Ungated task-neutral timing, like the raw RTC (query 11).
        17 => crate::arch::imp::rtc::now_epoch_monotonic(),
        // Hardware-driver presence from the PCI scan, packed: bit0 = xHCI, bit1 = EHCI, bit2 = a NIC
        // this build can actually drive (found AND an e1000 or RTL8168). Ungated task-neutral hardware
        // fact (like the NIC identity, query 14). The supervisor reads it to skip spawning a driver
        // whose hardware is absent (e.g. the Wyse 5070 has no EHCI; a diskless/NIC-less box), so an idle
        // driver does not busy-hold a whole core.
        18 => {
            use core::sync::atomic::Ordering::Relaxed;
            use crate::arch::imp::pci;
            let x = (pci::xhci().is_some() || pci::xhci_on_soc().is_some()) as i64;
            let e = pci::ehci().is_some() as i64;
            // A NIC of the class counts, whatever chip it is. This used to require the vendor to be
            // one of two the kernel had been taught, so a third card reported "no NIC" on a machine
            // that plainly had one - the kernel answering a question about the BUS with an opinion
            // about DRIVERS. Whether it can be driven is the driver's business.
            let nic = (pci::nic().is_some() || pci::nic_on_soc().is_some()
                       || crate::arch::imp::soc_nic() != crate::task::soc_nic::NONE) as i64;
            x | (e << 1) | (nic << 2)
        }
        // A hardware-random u32 (the SoC RNG on the Pis, the TRNG on the VisionFive), or -1 where there is
        // no hardware RNG (x86 today: its `hw_random` answers None). Ungated: reading entropy confers no
        // authority (like the raw TSC, query 3). The `random` shell utility and the WPA2 supplicant's
        // SNonce consume it. A u32 is always 0..2^32, so it never collides with the -1 sentinel.
        19 => match crate::arch::imp::hw_random() { Some(v) => v as i64, None => -1 },
        // 20 = the SD/EMMC controller's base clock in Hz, learned from the platform at boot. Task-neutral
        // hardware info like the RTC (11), so ungated. The block driver
        // needs it to compute its clock divider: the controller's own capability register reports this
        // wrongly on the BCM283x, and a guessed divider runs the card's identification clock at the wrong
        // speed - which fails silently on hardware and not at all under emulation. 0 = unknown, and the
        // driver then reports rather than guessing.
        20 => crate::arch::imp::emmc_base_clock_hz() as i64,
        // 23 = THE BOARD'S OWN MAC ADDRESS, packed little-endian (byte 0 in bits 7:0), or -1.
        //
        // Ungated with the other board-identity reads (20 = the EMMC base clock): it discloses no
        // task's state and no system-wide state, only a number etched on the hardware and printed
        // on the sticker - which is on the wire in the source field of every frame the machine
        // sends, so it is not a secret being handed out.
        //
        // It exists because the NIC driver is a userspace service and this address lives in the
        // VideoCore mailbox, outside the DWC2 register window the service is granted. The driver
        // was therefore falling back to a locally-administered address that is HARDCODED and so
        // identical on every board running this system - two Pis on one network would claim the
        // same MAC. The alternative to this query is granting the driver a second, much wider MMIO
        // window for one identity fact, which is authority out of all proportion to the need.
        23 => match crate::arch::imp::board_mac_packed() { Some(v) => v as i64, None => -1 },
        // 21: pop one byte from the COM2 operator channel, -1 when empty. TRANSPORT ONLY - the kernel
        // owns the UART (§11.4 sanctions it owning a serial console) and hands bytes out; the `control`
        // SERVICE decides what they mean (C1-6). This is the whole of what replaced a 123-line command
        // interpreter in ring 0.
        21 => match crate::arch::imp::com2_try_read_byte() { Some(b) => b as i64, None => -1 },
        // 22 REMOVED (clock slice 3): the wall clock's provenance, sync age and floor belong to
        // the `time` service now. The kernel still answers 11 (the raw RTC register read, which no
        // service can perform) and 17 (monotonic seconds, which paces deadlines) - transport and
        // scheduling. What it no longer answers is what the reading MEANS. (22 was the clock
        // PROVENANCE word: source, and seconds since the network last set it.)
        4 => crate::memory::allocator::free_frame_count() as i64,
        5 => crate::memory::allocator::total_frame_count() as i64,
        6 => scheduler::core_active_ticks(arg1 as usize) as i64,
        7 => scheduler::core_total_ticks(arg1 as usize) as i64,
        8 => crate::smp::core::ready_count() as i64,
        // 31: the `arg1`-th ready core's id, counting from 0 in id order, or -1 past the last. The spawner places
        // every service (9.2) and needs the ready ids, which need not be 0..count (backlog/90 D17); a count alone
        // cannot name a core that exists. Gated like 8 (backlog/fixed/130).
        31 => crate::smp::core::nth_ready(arg1 as u32).map_or(-1, |c| c as i64),
        // 32: the PCI device the kernel took for its own serial console (11.4), as bus << 8 | device << 3 | function, or -1 when it is on no bus.
        // Only the kernel knows: it looked before anything ran, and the device's class does not say, since a machine with a COM1 leaves such a
        // port alone. `hardware` shows the device as the kernel's with it (backlog/fixed/267). Gated like 8.
        32 => crate::arch::imp::serial_console_bdf().map_or(-1, |b| b as i64),
        // 33: the FILES this machine was started from, so that `os install` can put the same system on a drive however it was started, over the
        // network included (backlog/150). The top 16 bits of arg1 say which: 0 the system, and then what the loader read beside it. arg2 = 0 asks
        // its size, 0 where the loader hands over no such file; otherwise the rest of arg1 is an offset and arg2 a user buffer of 4096 bytes, and the
        // answer is the bytes copied, 0 at the end. Read only, and only the kernel can: the loader left them in memory no service is given. Gated
        // like 27.
        33 => {
            let file = crate::arch::imp::boot_file((arg1 >> 48) as usize);
            if arg2 == 0 { return file.len() as i64; }
            let rest = usize::try_from(arg1 & 0xFFFF_FFFF_FFFF).ok().and_then(|at| file.get(at..)).unwrap_or(&[]);
            let piece = &rest[..rest.len().min(4096)];
            if !piece.is_empty() && !write_user_bytes(arg2, piece) { return -1; }
            piece.len() as i64
        }
        // 24/25: the two facts the blocked-chain walk needs (`utilities/46_trace.md`). Both EXPOSE
        // state the kernel already keeps for correctness - 24 is the endpoint a task owns (already
        // read to compute its queue depth), 25 is the endpoint it is blocked-in-CALL awaiting, which
        // exists so a dead replier can wake it with `ReplyDead` (§8.6). Nothing new is recorded and
        // nothing is written; `events` is a READER of the kernel, not a tracer in it.
        //
        // INTROSPECT-gated by falling outside the ungated list above, which is the right default:
        // both disclose another task's state.
        24 => scheduler::task_stat(arg1 as usize).endpoint as i64,
        25 => crate::ipc::routing::call_await_endpoint(arg1 as usize) as i64,
        // 26: fault diagnostics written WITHOUT the serial lock, and so possibly spliced into another
        // line (audits/kernel-audit.md Audit 10). A residual, not a defect count: when a fault
        // interrupts a `kprintln` on its own core the handler cannot wait for the lock it already
        // holds, and writing unlocked is the only way to report the fault at all. This says how often
        // that happened, so a corrupted line in the log is explainable rather than mysterious - the
        // whole reason the splice cost two wrong diagnoses before it was understood. 0 means every
        // diagnostic this boot was emitted cleanly.
        26 => crate::arch::imp::serial_unlocked_emit_count() as i64,
        // 28: the machine's pending power action (`PowerOff` with a delay), as `secs * 2 + kind` - the seconds
        // until it, and 1 for a reboot or 0 for a power-off, in one answer so the two cannot disagree - or -1
        // when none is pending. UNGATED, and that is the safeguard rather than a convenience: a deadline the
        // kernel holds outlives every service, so it must be visible to anything that might report it -
        // `power`'s warnings, `shutdown status` - and one planted by a compromised holder can never be hidden.
        // It discloses no task's state and confers no authority (`docs/shutdown.md` 6).
        28 => scheduler::power_pending().map_or(-1, |(s, reboot)| (s * 2 + reboot as u64) as i64),
        // 27: the BOOT RECORD - a fixed copy of the first bytes ever logged, which never wraps
        // (`log.rs`). arg2 = 0 asks its size: arg1 = 0 the bytes held, arg1 = 1 its capacity, so a
        // reader can tell a full record from a short boot. Otherwise arg1 = offset and arg2 = a user
        // buffer of `BOOT_READ_CHUNK` bytes; returns the bytes copied, 0 at the end. A copy, never a
        // drain, so reading changes nothing. Gated like everything off the ungated list: the boot log
        // names every service and device on the machine.
        27 => {
            if arg2 == 0 {
                return match arg1 {
                    0 => crate::log::boot_record_len() as i64,
                    1 => crate::log::BOOT_RECORD_SIZE as i64,
                    _ => -1,
                };
            }
            let mut chunk = [0u8; crate::log::BOOT_READ_CHUNK];
            let n = crate::log::boot_record_read(arg1 as usize, &mut chunk);
            if n == 0 {
                return 0;
            }
            if !write_user_bytes(arg2, &chunk[..n]) {
                return -1;
            }
            n as i64
        }
        2 => {
            // Endpoint generation by name.
            let len = arg2 as usize;
            if len == 0 || len > crate::task::PEER_NAME_BYTES { return -1; }
            let name_bytes = match read_user_bytes(arg1, len) {
                Some(b) => b,
                None    => return -1,
            };
            let name = match core::str::from_utf8(name_bytes) {
                Ok(s)  => s,
                Err(_) => return -1,
            };
            let ep_id = match crate::ipc::names::lookup(name) {
                Some(id) => id,
                None     => return -1,
            };
            // Use the persistent capability table (append-only GLOBAL_RESOURCES)
            // rather than the routing table, which recycles dead slots under
            // concurrent respawns - reading routing::get_generation after a kill
            // can race with another service's register() overwriting that slot.
            let rid = crate::capability::cap::ResourceId::from(ep_id);
            let gen = crate::capability::get_resource_generation(rid)
                .unwrap_or(crate::capability::generation::Generation::INITIAL);
            gen.0 as i64
        }
        _ => -1,
    }
}

// ---------------------------------------------------------------------------
// Syscall: QueryCapRights (14) - read the rights bitfield of a cap slot.
// ---------------------------------------------------------------------------

/// arg0 = cap_slot.
///
/// Returns the `Rights` byte of the cap at `slot` as a non-negative i64, or
/// -2 (`CapNotHeld`) if the slot is empty or out of range.
fn handle_query_cap_rights(slot: u64) -> i64 {
    match scheduler::current_task_read_cap_rights(slot as usize) {
        Some(rights) => rights.0 as i64,
        None         => cap_err_to_i64(CapError::CapNotHeld),
    }
}

// ---------------------------------------------------------------------------
// Syscall: RemoveCap (15) - remove a cap slot from the calling task's table.
// ---------------------------------------------------------------------------

/// arg0 = cap_slot.
///
/// Clears the cap at `slot`. Always returns 0; out-of-range slots are silently
/// ignored (idempotent - the slot is already empty).
fn handle_remove_cap(slot: u64) -> i64 {
    scheduler::current_task_remove_cap(slot as usize);
    0
}

// ---------------------------------------------------------------------------
// Syscall: TaskStat (16) - read task state for a given slot index.
// ---------------------------------------------------------------------------

/// arg0 = slot (u32), arg1 = buf_ptr (user VA), arg2 = buf_len (must be ≥ 176).
///
/// Requires the INTROSPECT capability (READ) - discloses any task's state (§3.1).
///
/// Buffer layout (176 bytes = STAT_SIZE - kept in sync with the writes below; 80 until 2026-10-18, when names
/// grew from 32 bytes to 128):
///   [0]       valid:         u8  (1 = live, 0 = dead/unused)
///   [1]       state:         u8  (0=Ready, 1=Running, 2=BlockedOnRecv, 3=BlockedOnSend, 4=Dead)
///   [2]       core:          u8
///   [3]       queue_depth:   u8
///   [4..8]    name_len:      u32 LE
///   [8..16]   mem_used:      u64 LE
///   [16..24]  mem_limit:     u64 LE
///   [24..152] name:          [u8; 128] (zero-padded)
///   [152..160] restart_count: u64 LE
///   [160..168] run_ticks:     u64 LE
///   [168..176] uptime_secs:   u64 LE
///
/// Returns 0 on success, -1 on invalid args.
fn handle_task_stat(slot: u64, buf_ptr: u64, buf_len: u64) -> i64 {
    const STAT_SIZE: usize = 176;
    // TaskStat discloses any task's full snapshot - requires INTROSPECT (READ)
    // (§3.1; docs/introspection-capability.md).
    if !scheduler::current_task_holds_resource(
        crate::capability::INTROSPECT_RESOURCE, Rights::READ)
    {
        return cap_err_to_i64(CapError::CapNotHeld);
    }
    if buf_len < STAT_SIZE as u64 { return -1; }
    if !validate_user_ptr(buf_ptr, STAT_SIZE) { return -1; }

    let stat = scheduler::task_stat(slot as usize);

    let name_bytes = stat.name.as_bytes();
    let copy_len   = name_bytes.len().min(128);
    let name_len   = copy_len as u32;

    let mut buf = [0u8; STAT_SIZE];
    buf[0] = stat.valid as u8;
    buf[1] = stat.state;
    buf[2] = stat.core as u8;
    buf[3] = stat.queue_depth; // moved here (was buf[60]) to free 8 contiguous bytes for restart_count
    buf[4..8].copy_from_slice(&name_len.to_le_bytes());
    buf[8..16].copy_from_slice(&stat.mem_used.to_le_bytes());
    buf[16..24].copy_from_slice(&stat.mem_limit.to_le_bytes());
    buf[24..24 + copy_len].copy_from_slice(&name_bytes[..copy_len]);
    // restart_count is u64 (was a u32 endpoint generation at buf[56..60]); queue_depth moved to buf[3].
    buf[152..160].copy_from_slice(&stat.restart_count.to_le_bytes());
    buf[160..168].copy_from_slice(&stat.run_ticks.to_le_bytes());
    buf[168..176].copy_from_slice(&stat.uptime_secs.to_le_bytes());

    if write_user_bytes(buf_ptr, &buf) { 0 } else { -1 }
}

// ---------------------------------------------------------------------------
// Syscall: ConsoleRead (17) - block until one byte is available on COM1 RX.
// ---------------------------------------------------------------------------

fn handle_console_read(cap_slot: u64) -> i64 {
    use crate::capability::CONSOLE_READ_RESOURCE;
    use core::sync::atomic::Ordering;

    // Validate cap: must hold CONSOLE_READ_RESOURCE with READ right.
    let cap = match scheduler::current_task_lookup_cap(cap_slot as usize, Rights::READ) {
        Ok(c)  => c,
        Err(e) => return cap_err_to_i64(e),
    };
    if cap.resource_id != CONSOLE_READ_RESOURCE {
        return cap_err_to_i64(CapError::CapWrongScope);
    }

    // Store our slot as waiter before entering the block loop to avoid a
    // lost-wakeup race with the IRQ handler.
    let my_slot = scheduler::current_task_slot();
    crate::arch::imp::CONSOLE_READ_WAITER.store(my_slot as u32, Ordering::Release);

    loop {
        // Only consume a byte while we own (or share) the console foreground. While a foreground app
        // (e.g. `chaos`, syscall 40) owns it, stay blocked so ITS keystrokes (its `q`) reach it, not us.
        // This closes the race where the shell's loop gate passed is-foreground, then it blocked here
        // just as the app claimed. We are woken by the RX IRQ (a byte) OR by release/owner-death.
        if crate::arch::imp::console_foreground_allows(my_slot as u32) {
            // Drain the UART FIFO ourselves (a starved timer ISR under chaos max-carnage would otherwise
            // leave the serial byte stranded in the FIFO). See uart_rx_drain_now.
            crate::arch::imp::uart_rx_drain_now();
            if let Some(b) = crate::arch::imp::uart_rx_pop() {
                crate::arch::imp::CONSOLE_READ_WAITER.store(u32::MAX, Ordering::Release);
                return b as i64;
            }
        }

        // Block until the IRQ handler (a byte) or release/owner-death (foreground changed) wakes us.
        let err = scheduler::block_and_reschedule(TaskState::BlockedOnRecv);
        if err != 0 {
            crate::arch::imp::CONSOLE_READ_WAITER.store(u32::MAX, Ordering::Release);
            return err;
        }
        // Woken by uart_rx_irq_handler; loop to pop the byte.
    }
}

// ---------------------------------------------------------------------------
// Syscall: TryConsoleRead (24) - non-blocking console read.
// ---------------------------------------------------------------------------

/// Pop one byte from the console ring without blocking. A foreground full-screen
/// app (live `observe`) uses this to poll for `q` between repaints, since it
/// cannot afford to block in `ConsoleRead`. Does NOT register as the console
/// waiter (it never sleeps).
///
/// Returns the byte (0..=255) if one is available, `NO_CONSOLE_BYTE` (256) if the
/// ring is empty, or a negative cap error.
fn handle_try_console_read(cap_slot: u64) -> i64 {
    use crate::capability::CONSOLE_READ_RESOURCE;
    const NO_CONSOLE_BYTE: i64 = 256;

    let cap = match scheduler::current_task_lookup_cap(cap_slot as usize, Rights::READ) {
        Ok(c)  => c,
        Err(e) => return cap_err_to_i64(e),
    };
    if cap.resource_id != CONSOLE_READ_RESOURCE {
        return cap_err_to_i64(CapError::CapWrongScope);
    }
    // Console foreground exclusivity: while another task owns the foreground (e.g. the `chaos`
    // service running its TUI), a poll from any OTHER task reads empty - so a resurrected shell
    // cannot swallow the foreground app's `q`. Unclaimed (the normal state) allows everyone, so
    // ordinary shell input is unchanged.
    if !crate::arch::imp::console_foreground_allows(scheduler::current_task_slot() as u32) {
        return NO_CONSOLE_BYTE;
    }
    // Drain the UART FIFO ourselves before popping: `chaos max-carnage` starves the timer-ISR poll
    // (the normal FIFO->ring drain), so without this the serial `q`-to-abort sits stranded in the FIFO
    // and the storm cannot be stopped. This makes the chaos runner's q-poll independent of the ISR.
    crate::arch::imp::uart_rx_drain_now();
    match crate::arch::imp::uart_rx_pop() {
        Some(b) => b as i64,
        None    => NO_CONSOLE_BYTE,
    }
}

// ---------------------------------------------------------------------------
// Syscall: ConsoleForeground (40) - claim/release exclusive console input.
// ---------------------------------------------------------------------------

/// Claim (`op == 1`) or release (`op == 0`) exclusive console input for the calling
/// task. While claimed, only this task's console polls return bytes; every other task
/// reads empty (see `handle_try_console_read`). The reusable primitive behind the
/// `chaos` TUI owning the keyboard while it kills and resurrects the shell, and a
/// future foreground/TUI switcher. Gated by CONSOLE_READ (only a task that may consume
/// the keyboard may seize it exclusively). Returns 0 on success.
fn handle_console_foreground(cap_slot: u64, op: u64) -> i64 {
    use crate::capability::CONSOLE_READ_RESOURCE;

    let cap = match scheduler::current_task_lookup_cap(cap_slot as usize, Rights::READ) {
        Ok(c)  => c,
        Err(e) => return cap_err_to_i64(e),
    };
    if cap.resource_id != CONSOLE_READ_RESOURCE {
        return cap_err_to_i64(CapError::CapWrongScope);
    }
    // A port with no foreground answers -1 rather than 0 for a claim it did not make (backlog/90 D27).
    if op == 0 {
        if !crate::arch::imp::release_console_foreground() {
            return -1;
        }
        // WAKE whoever is blocked reading the console, so the prompt comes back on its own.
        //
        // The shell checks the foreground at the TOP of its loop and then BLOCKS in `console_read`. If a
        // foreground app claimed the console while the shell was already blocked there, the shell never
        // reached that check, so it is not "muted" - it is asleep on the ring. Releasing the foreground
        // then changes a flag nobody is looking at, and the shell stays asleep until a key arrives.
        // That is why a finished `chaos max-carnage` needed an Enter press to get `gsh>` back: the
        // handover was correct and the sleeper was never told.
        //
        // A newline is the right wake: the blocked read returns it, the shell finishes an empty line and
        // draws a fresh prompt, and an empty command runs nothing. Exactly the remedy the USB hot-plug
        // path uses for the same reason - a working machine that presents as a dead one is what
        // invariant 12 is about, and it is measured in what the OPERATOR can see.
        crate::arch::imp::console_push_byte(b'\n');
        0
    } else if crate::arch::imp::claim_console_foreground(scheduler::current_task_slot() as u32) {
        0
    } else {
        -1
    }
}

// ---------------------------------------------------------------------------
// Syscall: ConsoleEcho (25) - enable/disable keystroke echo.
// ---------------------------------------------------------------------------

/// Turn console keystroke echo on (`arg1 != 0`) or off (`arg1 == 0`). A
/// foreground app disables echo while it owns the screen and re-enables it on
/// exit. Gated by CONSOLE_READ (only services that consume the keyboard may
/// control its echo).
fn handle_console_echo(cap_slot: u64, on: u64) -> i64 {
    use crate::capability::CONSOLE_READ_RESOURCE;

    let cap = match scheduler::current_task_lookup_cap(cap_slot as usize, Rights::READ) {
        Ok(c)  => c,
        Err(e) => return cap_err_to_i64(e),
    };
    if cap.resource_id != CONSOLE_READ_RESOURCE {
        return cap_err_to_i64(CapError::CapWrongScope);
    }
    // -1 where the kernel echoes nothing to turn on or off (backlog/90 D27).
    if crate::arch::imp::set_console_echo(on != 0) { 0 } else { -1 }
}

// ---------------------------------------------------------------------------
// Syscall: ConsoleBootComplete (26) - end boot-log mirroring + clear the screen.
// ---------------------------------------------------------------------------

/// End boot-log mirroring to the framebuffer and clear the TV, handing over a
/// clean interactive console. The shell calls this once, on the first keystroke,
/// after the boot sequence has been displayed. Gated by CONSOLE_READ (only the
/// keyboard-owning service decides when boot output is dismissed).
fn handle_console_boot_complete(cap_slot: u64) -> i64 {
    use crate::capability::CONSOLE_READ_RESOURCE;

    let cap = match scheduler::current_task_lookup_cap(cap_slot as usize, Rights::READ) {
        Ok(c)  => c,
        Err(e) => return cap_err_to_i64(e),
    };
    if cap.resource_id != CONSOLE_READ_RESOURCE {
        return cap_err_to_i64(CapError::CapWrongScope);
    }
    // -1 where there is no boot screen for the kernel to dismiss (backlog/90 D27).
    if crate::arch::imp::console_boot_complete() { 0 } else { -1 }
}

// ---------------------------------------------------------------------------
// Syscall: SignalInputReady (27) - input driver reports setup complete.
// ---------------------------------------------------------------------------

/// The `xhci` keyboard-driver SERVICE calls this once it finishes setup, in every
/// terminal path. As the last subsystem to come up, its report is the
/// deterministic end-of-boot signal the shell uses to auto-clear the boot screen.
/// Gated by CONSOLE_PUSH (held only by the USB host drivers `xhci`, `ehci` and `dwc2`,
/// from their spawn requests, §12) so no other service can fake "boot done".
fn handle_signal_input_ready(cap_slot: u64) -> i64 {
    use crate::capability::CONSOLE_PUSH_RESOURCE;

    let cap = match scheduler::current_task_lookup_cap(cap_slot as usize, Rights::WRITE) {
        Ok(c)  => c,
        Err(e) => return cap_err_to_i64(e),
    };
    if cap.resource_id != CONSOLE_PUSH_RESOURCE {
        return cap_err_to_i64(CapError::CapWrongScope);
    }
    crate::arch::imp::set_input_ready();
    0
}

// ---------------------------------------------------------------------------
// Syscall: TaskCaps (28) - list the capabilities held by a task.
// ---------------------------------------------------------------------------

/// arg0 = slot, arg1 = buf_ptr (user VA), arg2 = buf_len (bytes).
///
/// Writes up to `buf_len / 16` entries describing the target task's held caps,
/// returns the count. Each 16-byte entry: [0..8] resource_id u64 LE, [8] rights
/// u8, [9..16] pad. Requires INTROSPECT (READ) - discloses a task's authority
/// (the in-OS form of `osdev caps`, §17; makes authority visible per §26.9).
///
/// Best-effort snapshot (see `scheduler::for_each_cap_of`). Returns -1 on bad args, or when no task is in `slot`.
fn handle_task_caps(slot: u64, buf_ptr: u64, buf_len: u64) -> i64 {
    const ENTRY: usize = 16;
    const MAX_ENTRIES: usize = 64; // CapTable holds at most 64 slots

    if !scheduler::current_task_holds_resource(
        crate::capability::INTROSPECT_RESOURCE, Rights::READ)
    {
        return cap_err_to_i64(CapError::CapNotHeld);
    }
    // No task in that slot is -1 on every port. It used to fall through to a zero-length write, which
    // arm32's range check accepts and the other three refuse, so the same question answered 0 on the
    // Pi 2 and -1 elsewhere (backlog/90 D27).
    if !scheduler::task_valid(slot as usize) { return -1; }
    let cap = (buf_len as usize / ENTRY).min(MAX_ENTRIES);
    if cap == 0 { return 0; }

    // Collect into a kernel buffer first; do not touch user memory inside the
    // iteration closure.
    let mut tmp = [0u8; ENTRY * MAX_ENTRIES];
    let mut n = 0usize;
    scheduler::for_each_cap_of(slot as usize, |c| {
        if n < cap {
            let o = n * ENTRY;
            tmp[o..o + 8].copy_from_slice(&c.resource_id.0.to_le_bytes());
            tmp[o + 8] = c.rights.0;
            n += 1;
        }
    });

    let bytes = n * ENTRY;
    // A live task that holds nothing: nothing to copy, and no zero-length range to ask a port about.
    if bytes == 0 { return 0; }
    if !validate_user_ptr(buf_ptr, bytes) { return -1; }
    if write_user_bytes(buf_ptr, &tmp[..bytes]) { n as i64 } else { -1 }
}

// ---------------------------------------------------------------------------
// Syscall: ConsolePush (20) - inject a byte into the console input ring.
// Gated by CONSOLE_PUSH_RESOURCE (held only by the USB host drivers `xhci`, `ehci`
// and `dwc2`, §12) so an arbitrary service cannot forge keystrokes into the shell.
// ---------------------------------------------------------------------------

fn handle_console_push(cap_slot: u64, byte: u64) -> i64 {
    use crate::capability::CONSOLE_PUSH_RESOURCE;

    let cap = match scheduler::current_task_lookup_cap(cap_slot as usize, Rights::WRITE) {
        Ok(c) => c,
        Err(e) => return cap_err_to_i64(e),
    };
    if cap.resource_id != CONSOLE_PUSH_RESOURCE {
        return cap_err_to_i64(CapError::CapWrongScope);
    }
    crate::arch::imp::console_push_byte(byte as u8);
    0
}

// ---------------------------------------------------------------------------
// Syscall: Reboot (18) - hardware reset (`arch::imp::hardware_reset`) / FireIrq (51).
// ---------------------------------------------------------------------------

/// FireIrq (51): inject a test interrupt on `irq`. Gated by FIRE_IRQ, held only by the control service.
///
/// Exists so the COM2 command interpreter can leave the kernel (C1-6): `KILL` and `RESTART` were always
/// expressible as SERVICE_CONTROL + SPAWN, but this one had no capability, so the module could not move.
/// Naming the authority is more honest than leaving it unnamed inside ring 0.
fn handle_fire_irq(irq: u64) -> i64 {
    if !scheduler::current_task_holds_resource(crate::capability::FIRE_IRQ_RESOURCE, Rights::WRITE) {
        return cap_err_to_i64(CapError::CapNotHeld);
    }
    if irq > u8::MAX as u64 {
        return -1;
    }
    // A port with no software-injected interrupt says so, where it answered 0 having fired nothing
    // (backlog/90 D27).
    if crate::arch::imp::interrupts::fire_test_irq(irq as u8) { 0 } else { -1 }
}

/// No arguments. Does not return (on success).
///
/// A hardware reset is a denial-of-service, so it is gated by the `REBOOT` capability (§3.1) - held
/// only by the `shell` (its `reboot` command, and the Ctrl+Alt+Del chord the USB drivers SIGNAL to it;
/// SEC-2 removed REBOOT from the drivers themselves). Any other caller gets `CapNotHeld`, closing the
/// ambient-authority gap this syscall used to have. Validated by holdings (no arguments -> no slot to
/// pass, same form as `kill`/8). Logs to serial before resetting so the operator sees confirmation
/// before the line goes silent.
fn handle_reboot() -> i64 {
    if !scheduler::current_task_holds_resource(crate::capability::REBOOT_RESOURCE, Rights::WRITE) {
        return cap_err_to_i64(CapError::CapNotHeld);
    }
    crate::kprintln!("reboot: hardware reset");
    crate::arch::imp::hardware_reset();
}


// ---------------------------------------------------------------------------
// DevicePower (54), CpuClock (55), and PciCfgRead (53) - the last is step D2's configuration
// read, the mechanism a userspace hardware enumerator needs.
//
// The kernel knows how to PERFORM an authorised configuration read. It does not know what the operation
// MEANS - that 0xCF8 selects a PCI configuration register, how to walk a bus, what a class code
// identifies, or how to read a BAR. That knowledge is hardware semantics and lives in the service
// (§26.10, docs/service-ownership.md D2). This is the whole of the kernel's involvement.
// ---------------------------------------------------------------------------

/// DevicePower (54): `arg0` = 0 to cut the power of the caller's device, 1 to restore it. Gated by
/// `DEVICE_POWER_RESOURCE` + WRITE, which is minted only to a service granted a fixed peripheral window
/// whose device the arch layer can power - so the device is identified by the GRANT, through the device
/// KIND this task was granted, never by an argument or a name. Returns 0 only when the pin reads back at
/// the level asked for, -1 otherwise (no power control for that device, or a request that did not take),
/// and `CapNotHeld` (-2) without the capability. That refusal returned the enum's discriminant, 0 - the
/// documented SUCCESS - until 2026-10-10 (`backlog/fixed/80` K3); so did CpuClock's (read as 0 Hz) and
/// PciCfgRead's (read as a config word of 0).
///
/// WHY THIS IS MECHANISM AND NOT A SEVENTH RESPONSIBILITY: the kernel already owns the device grant
/// (§12.3), and a grant includes power - it powers the Pi 4's SD domain at boot before the radio's
/// window can mean anything. What it could not do was renew that grant. The decision to cut power -
/// when, and whether at all - is the driver's (26.10); what the kernel learns is which pin, in `arch/`.
fn handle_device_power(on: u64) -> i64 {
    if !scheduler::current_task_holds_resource(crate::capability::DEVICE_POWER_RESOURCE, Rights::WRITE) {
        crate::kprintln!("device-power: refused - caller does not hold DEVICE_POWER");
        return cap_err_to_i64(CapError::CapNotHeld);
    }
    // BY THE DEVICE KIND THIS TASK WAS GRANTED, not by its name: this resolved the pin from the caller's
    // name, so any task called `wifi-driver` that held the capability reached the radio's power pin.
    let slot = scheduler::current_task_slot();
    let name = scheduler::task_name(slot);
    if crate::arch::imp::device_power(scheduler::task_hw_kind(slot), on != 0) {
        crate::kprintln!("device-power: '{}' turned its device {}", name, if on != 0 { "ON" } else { "OFF" });
        0
    } else {
        crate::kprintln!("device-power: '{}' asked for its device {} and this machine has no control over it",
                         name, if on != 0 { "ON" } else { "OFF" });
        -1
    }
}

/// DevicePort (59): one access to the device the caller was granted. `arg0` 0 reads its status and 1 its data; 2 writes the data
/// byte `arg1` and 3 the command byte `arg1`. Gated by `DEVICE_PORT_RESOURCE` + WRITE. Returns what was read (0 for a write),
/// `CapNotHeld` (-2) without the grant, `CapInsufficientRights` (-3) for a command that reaches beyond the device, and -1 where
/// the device has no such operation.
///
/// MECHANISM: access to a granted device, which for any other is a mapped page. The device is resolved by the KIND this task was
/// granted. What a byte means is the driver's (26.10).
fn handle_device_port(op: u64, val: u64) -> i64 {
    if !scheduler::current_task_holds_resource(crate::capability::DEVICE_PORT_RESOURCE, Rights::WRITE) {
        return cap_err_to_i64(CapError::CapNotHeld);
    }
    if val > 0xFF { return -1; }
    let slot = scheduler::current_task_slot();
    match crate::arch::imp::device_port::access(scheduler::task_hw_kind(slot), op, val as u8) {
        crate::task::PortAnswer::Value(v) => v as i64,
        crate::task::PortAnswer::Unanswered => -1,
        crate::task::PortAnswer::Refused => {
            // Loud, at each power of two: no correct driver sends one, and a wrong one may send it for ever (invariant 12).
            static REFUSED: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
            let n = REFUSED.fetch_add(1, core::sync::atomic::Ordering::Relaxed) + 1;
            if n.is_power_of_two() {
                crate::kprintln!("device-port: command {:#04x} from '{}' refused - it could reach beyond the device ({} so far)",
                                 val, scheduler::task_name(slot), n);
            }
            cap_err_to_i64(CapError::CapInsufficientRights)
        }
    }
}

/// CpuClock (55): `arg0` = 0 for the processor's minimum clock, 1 for its maximum. Gated by
/// `CPU_CLOCK_RESOURCE` + WRITE. Returns the rate the cores read back afterwards, in Hz, -1 where this
/// machine gives the OS no control over its clock (all but the Pi 4 and the PCs `arch/x86_64/speed.rs` knows), or `CapNotHeld` (-2)
/// without the capability.
///
/// MECHANISM, NOT A SEVENTH RESPONSIBILITY: the kernel already owns the firmware mailbox - the SD power,
/// the GPIO expander, the radio's power cut - and this is one more request on it; on a PC it is a register only ring 0
/// can write. Only two rates are on offer, the platform's own minimum and maximum, so the caller cannot ask for a value the
/// platform did not choose. When to be fast and for how long is the `power` service's (26.10).
fn handle_cpu_clock(max: u64) -> i64 {
    if !scheduler::current_task_holds_resource(crate::capability::CPU_CLOCK_RESOURCE, Rights::WRITE) {
        crate::kprintln!("cpu-clock: refused - caller does not hold CPU_CLOCK");
        return cap_err_to_i64(CapError::CapNotHeld);
    }
    match crate::arch::imp::cpu_clock(max != 0) {
        Some(hz) => hz as i64,
        None => {
            crate::kprintln!("cpu-clock: asked for the {} rate and this machine has no control over its clock",
                             if max != 0 { "maximum" } else { "minimum" });
            -1
        }
    }
}

/// PowerOff (56): turn the machine off, now or at a deadline, or reboot it at a deadline. The power-off ops are
/// gated by `POWER_OFF_RESOURCE` + WRITE, the reboot ops by `REBOOT_RESOURCE` + WRITE (a reboot NOW is `Reboot`,
/// 18); without the right, `CapNotHeld` (-2) and nothing else happens.
///
/// - `arg0 = 0`: power off NOW. Does not return: the machine is off, or every core is halted
///   (`scheduler::power_off_now`).
/// - `arg0 = 1` / `3`, `arg1 = secs` (1 ..= 24 h): set the machine's one pending action - a power-off (1) or a
///   reboot (3) - `secs` from now. 0 when this is now the pending one; 1 when one of the same kind is pending, which
///   is kept (one slot: to change its time, cancel and set again; the kernel does not choose between two times,
///   backlog/fixed/130); 2 when the other kind is pending, which is kept; -1 for a time out of range.
/// - `arg0 = 2` / `4`: cancel the pending power-off (2) or reboot (4). 0 when there was one, 1 when none is
///   pending, 2 when the pending one is the other kind, which is kept.
///
/// Every set and cancel is logged with the caller's name, and the pending deadline and its kind are readable by
/// anyone (InspectKernel query 28): an action planted by a compromised holder can never be silent.
///
/// MECHANISM, NOT A SEVENTH RESPONSIBILITY: turning the machine off is reboot's sibling, on the channels the
/// kernel already owns for it, and the deadline is one more timed action on the scheduler's existing tick. When,
/// and whether at all, are the holder's - the shell's, for the operator (26.10, CLAUDE.md 12.3).
fn handle_power_off(op: u64, secs: u64) -> i64 {
    let reboot = op == 3 || op == 4;
    let (right, label, noun) = if reboot {
        (crate::capability::REBOOT_RESOURCE, "REBOOT", "reboot")
    } else {
        (crate::capability::POWER_OFF_RESOURCE, "POWER_OFF", "power-off")
    };
    if !scheduler::current_task_holds_resource(right, Rights::WRITE) {
        crate::kprintln!("{}: refused - caller does not hold {}", noun, label);
        return cap_err_to_i64(CapError::CapNotHeld);
    }
    let name = scheduler::task_name(scheduler::current_task_slot());
    let other = if reboot { "power-off" } else { "reboot" };
    match op {
        0 => scheduler::power_off_now(format_args!("'{}' asked to turn the machine off now", name)),
        1 | 3 => {
            if secs == 0 || secs > scheduler::POWER_OFF_MAX_SECS {
                crate::kprintln!("{}: '{}' asked for {} s, outside 1 ..= {} - refused",
                                 noun, name, secs, scheduler::POWER_OFF_MAX_SECS);
                return -1;
            }
            match scheduler::power_arm(secs, reboot) {
                scheduler::PowerChange::Done => {
                    if reboot {
                        crate::kprintln!("reboot: '{}' set the machine to reboot in {} s", name, secs);
                    } else {
                        crate::kprintln!("power-off: '{}' set the machine to turn off in {} s", name, secs);
                    }
                    0
                }
                scheduler::PowerChange::Unchanged => {
                    crate::kprintln!("{}: '{}' asked for {} s; one is already pending (in {} s) and is kept",
                                     noun, name, secs, scheduler::power_pending().map_or(0, |p| p.0));
                    1
                }
                scheduler::PowerChange::OtherKind => {
                    crate::kprintln!("{}: '{}' asked for {} s; a {} is pending and is kept",
                                     noun, name, secs, other);
                    2
                }
            }
        }
        2 | 4 => match scheduler::power_disarm(reboot) {
            scheduler::PowerChange::Done => {
                crate::kprintln!("{}: '{}' cancelled the pending {}", noun, name, noun);
                0
            }
            scheduler::PowerChange::Unchanged => 1,
            scheduler::PowerChange::OtherKind => 2,
        },
        _ => -1,
    }
}

/// PciCfgRead (53): `arg0` = configuration selector, `arg1` = register offset. Gated by
/// `PCI_CFG_RESOURCE` + READ.
///
/// Returns the 32-bit value read (as a positive i64 - a full u32 always widens non-negative, so
/// 0xFFFFFFFF is data and not an error), `CapNotHeld` without the capability, or `-1` for an access
/// the arch will not admit.
///
/// A REFUSAL IS LOUD (invariant 12) but not fatal to the caller: an enumerator walking a bus is
/// told where its authority ends and stops there, rather than being handed a plausible zero it would
/// report as an empty machine.
fn handle_pci_cfg_read(sel: u64, offset: u64) -> i64 {
    if !scheduler::current_task_holds_resource(crate::capability::PCI_CFG_RESOURCE, Rights::READ) {
        crate::kprintln!("pci-cfg: read sel {:#010x} refused - caller does not hold PCI_CFG",
                         sel as u32);
        return cap_err_to_i64(CapError::CapNotHeld);
    }
    // The access, its lock and its admissibility check live in `arch` beside the registers they
    // guard, so the check and the I/O cannot drift apart and this file needs no `unsafe`
    // (§18.5 - its floor may only shrink).
    match crate::arch::imp::pci_cfg_read32(sel as u32, offset as u16) {
        Some(v) => v as i64,
        None => {
            crate::kprintln!(
                "pci-cfg: read sel {:#010x} off {:#06x} refused - outside what this machine admits",
                sel as u32, offset as u16);
            -1
        }
    }
}

/// Gpio (45): drive a SoC GPIO pin. `op` = 0 input / 1 output / 2 set-high / 3 set-low / 4 read; `pin` =
/// 0..53. Gated by GPIO_DEVICE (validated by holdings - the args fill the ABI). Returns the level (0/1) for
/// a read, 0 on success, -1 on a bad pin / unsupported arch. Only arm32 implements `gpio_op`; every
/// other port's is an inert `-1` stub.
fn handle_gpio(op: u64, pin: u64) -> i64 {
    if !scheduler::current_task_holds_resource(crate::capability::GPIO_DEVICE_RESOURCE, Rights::WRITE) {
        return cap_err_to_i64(CapError::CapNotHeld);
    }
    if op > 4 || pin > 53 { return -1; } // BCM2835 has 54 GPIO lines (0..53)
    crate::arch::imp::gpio_op(op as u32, pin as u32)
}

fn ipc_err_to_i64(e: IpcError) -> i64 {
    match e {
        IpcError::EndpointDead    => -7,
        IpcError::QueueFull       => -8,
        IpcError::QueueEmpty      => -9,
        IpcError::MessageTooLarge => -10,
        IpcError::ReplyDead       => -12,
        IpcError::Cap(ce)         => cap_err_to_i64(ce),
    }
}

fn cap_err_to_i64(e: CapError) -> i64 {
    match e {
        CapError::CapNotHeld            => -2,
        CapError::CapInsufficientRights => -3,
        CapError::CapNotGrantable       => -4,
        CapError::CapWrongScope         => -5,
        CapError::CapRevoked            => -6,
        CapError::EndpointDead          => -7,
        CapError::GenerationMismatch    => -6, // maps to CapRevoked
    }
}

/// The PCI device the calling task was granted at spawn (`scheduler::task_device`), or `None` when it holds none.
/// InspectKernel 14 and 15 answer for this device and no other (backlog/fixed/129).
fn caller_pci_device() -> Option<crate::arch::imp::pci::PciDevice> {
    use crate::arch::imp::pci;
    let bdf = scheduler::task_device(scheduler::current_task_slot());
    if bdf == 0xFFFF { return None; }
    (0..pci::MAX_DEVICES).filter_map(pci::device_at).find(|d| d.bdf == bdf)
}
