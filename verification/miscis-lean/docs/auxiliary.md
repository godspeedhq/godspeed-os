# AUX-1: what each system call does to MISCIS state

Discovery report, AUX-1: "Each auxiliary system call either changes no MISCIS table (stated and proved per call) or
is modelled with the change it makes." This is the review that discharges it, call by call, at GodspeedOS `d30c6dc7`
(`kernel/src/syscall/dispatch.rs`, the 45 arms of `dispatch`).

**Method.** Each handler's body was extracted and every call into a MISCIS table writer listed (scheduler state and
wakes, routing and queues, capability tables and resource records, page tables, interrupt routes). Calls into the
arch layer, which that listing cannot see into, were followed by hand where they could write MISCIS state: the
console paths (`wake_console_waiter`, `uart_rx_poll`, `console_push_byte`, `arch/x86_64/mod.rs`) and `FireIrq`
(`fire_test_irq`). This is SOURCE REVIEW, not a machine check; "stated and proved per call" is met for the modelled
calls by their Lean steps, and for the rest by this table.

**What the review changed in the model.** `FireIrq` raises a real interrupt, and `route::deliver` then queues a
message the kernel makes, with no sender. So do death notices. The IPC model had no such step, so the joined
model's "a queue grows only by a SEND-capability holder's send" was stronger than the kernel. The step is now in
both models (`IpcStep.kernelSend`, `SysStep.kernelSend`) and the theorem says so (`message_needs_send_cap`).

## Modelled calls

| Call | Number | Model step(s) |
|---|---|---|
| Send, TrySend | 1, 3 | `sendRoom`, `sendFull` (joined model, SEND-gated); TrySend into a full queue refuses and changes nothing |
| Recv, TryRecv, RecvTimeout | 2, 34, 35 | `recvEmpty`, `recvNone`, `recvPromote` (RECV-gated); a timeout ends the wait and changes no table |
| Call, CallDeadline | 41, 50 | `call` and `reply` (IPC); which reply it takes, `MISCIS/Reply.lean` |
| SendWithCap, TakePendingCap | 11, 12 | a send, then `transfer` / `transferDrop` (capability model) |
| ResourceInvoke | 31 | a send to the owner, after the capability check; ONCE spending is `spendOnce` |
| LastRecvBadge | 33 | reads and clears a per-life record (scheduling model: `reserve` resets it) |
| AcquireSendCap, DeriveCap, RemoveCap | 10, 29, 15 | `acquire`, `derive`, `remove` |
| ResourceMint, ResourceRevoke | 30, 32 | `resourceMint`, `resourceRevoke` |
| ResourceHeld | 58 | changes nothing; what its "no" means is `Gone` (`gone_final`) |
| SpawnImage | 52 | `spawn` (capabilities), `birth_joins` (IPC side), `spawn` (memory, scheduling) |
| Kill, Exit | 8, 57 | `kill` in every model; the IPC side in `death_reclaims` |
| AllocMem | 6 | `allocMem` (memory) |
| IrqUnmask | 36 | `unmask` (interrupt routing) |
| Yield, Park, Sleep | 4, 21, 37 | `preempt`, `block`, and `own` for the deadline (scheduling) |

## Auxiliary calls

| Call | Number | MISCIS tables written | Notes |
|---|---|---|---|
| Log, Print, ConsoleWrite | 5, 22, 23 | none | the kernel log ring and the console: not MISCIS state (CLAUDE.md 11.4) |
| InspectKernel | 13 | none | reads only; every query is a read, query 13 included (`console_foreground_allows`) |
| QueryCapRights, TaskStat, TaskCaps | 14, 16, 28 | none | reads of the caller's or (with INTROSPECT) another task's table |
| PciCfgRead | 53 | none | reads configuration space |
| Gpio, DevicePower, CpuClock | 45, 54, 55 | none | hardware only (a pin, a power rail, the firmware's clock) |
| TryConsoleRead, ConsoleEcho, ConsoleForeground, ConsoleBootComplete | 24, 25, 40, 26 | none | the console's own state (the input ring, echo, which task owns input) |
| ConsoleRead | 17 | scheduler: blocks the caller | a `block` step in the scheduling model, woken as below |
| ConsolePush, SignalInputReady | 20, 27 | scheduler: wakes the console reader | `wake_console_waiter` / `console_push_byte` call `wake_by_slot`: a `wake` step |
| FireIrq | 51 | IPC: a kernel-made message into the vector's driver queue | `fire_test_irq` raises the vector; `route::deliver` masks it and queues the event: `deliver` (interrupt model) and `kernelSend` (IPC, joined) |
| Reboot | 18 | all of them, at once | the machine resets; no state survives to be reasoned about |
| PowerOff | 56 | none (until it fires) | arms or cancels the kernel's one power deadline, which is not a MISCIS table; when it fires the machine halts or resets |

Numbers are `SyscallNumber` values in `kernel/src/syscall/dispatch.rs`.

## Result

No auxiliary call writes a capability table, a resource record, the name directory, a page table or an interrupt
route. The scheduler writes they make are blocks and wakes, which the scheduling model has, and carry no authority.
The one IPC write, `FireIrq`'s interrupt event, is now in the models. AUX-1 is discharged by review, with the model
corrected where the review showed it was short.
