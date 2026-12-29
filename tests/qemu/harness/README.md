# tests/qemu/harness/

The harness of CLAUDE.md 22.3. No code lives here: it is `osdev/src/qemu.rs` (`spawn_for_test`,
`kvm_available`, `qemu_binary`, `timeout_scale`) and `osdev/src/validator.rs` (`TestSpec`, `TestKind`,
`run_one`, `poll_serial`).

`run_one` truncates the serial log, boots QEMU, polls the log, and kills QEMU. `poll_serial` passes
when every `expect` string has appeared (any order) and fails at once on a `fail_on` string. Logs are
left in `build/tests/<suite>/`. The identity suite uses three `TestKind`s:

- `WatchSerial` - boot and watch.
- `WithRestart` - wait for `wait_for`, then write a command to QEMU's COM2 over TCP (`RESTART <name>
  <core>`, `KILL <name>`, `FIRE_IRQ <n>`) and watch for `expect_after`. Each case gets its own
  control port, counting up from `TEST_CONTROL_PORT_BASE`, so a port in TIME_WAIT never collides.
- `WithBadTcb` - boots a kernel built with the kernel's `test-bad-supervisor` feature and expects
  its panic.

Other kinds belong to other suites; `run_one` reports them BLOCKED if they reach it.

## Traps

- **Keep the control socket open.** Dropping the `TcpStream` right after the write tears down QEMU's
  TCP-to-COM2 bridge before the kernel reads the UART, and the command is lost silently. The command
  is also sent with a leading newline to flush a stray byte from connection setup.
- **Timeouts are calibrated for KVM** and scaled under TCG; a pass still returns the moment its last
  line appears.
- **On Windows QEMU may hold the serial file locked.** Reads are retried until the deadline, so the
  error is still `timeout - lines not seen: ...`. `qemu_binary` uses
  `C:\Program Files\qemu\qemu-system-x86_64.exe` there if it exists, else `qemu-system-x86_64` on PATH.
- **A line found only in pieces** is reported as that, with the text that matched. One line broken into is a concurrent kernel
  writer and not a failure of the property; several whole lines mean that the test never printed it.
- **An early QEMU exit is not watched for**: it shows up as a timeout. A `WithRestart` case whose
  control port will not connect fails at once.
- `KERNEL PANIC` fails a case only because nearly every case lists it in `fail_on`.
