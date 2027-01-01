// SPDX-License-Identifier: Apache-2.0
//! AHCI (SATA) backend for `block-driver` (docs/ahci.md).
//!
//! A DMA + MMIO driver: the kernel maps the HBA's ABAR (MMIO) and grants a
//! physically-contiguous DMA arena at spawn (same path as the USB drivers). This
//! replaces ATA PIO on modern machines (the T630's SSD is AHCI-only).
//!
//! **Detect + port init + IDENTIFY, then serve.** Map the ABAR, enable AHCI mode, enumerate ports,
//! then on the disk port set up the command list / FIS / command table in the arena, start the port,
//! and issue IDENTIFY DEVICE to read the model + sector count. Then a boot read self-test and the
//! block-IPC serve loop: READ/WRITE DMA EXT, batched write-zeros, and FLUSH CACHE EXT on `OP_FLUSH`.

use core::cell::Cell;

use godspeed::driver::delay;
use godspeed::driver::wait::{self, Budget};
use godspeed as gs;
use godspeed::driver::{Part, Registers};
use godspeed::ServiceContext;

// HBA Generic Host Control registers (offsets from ABAR).
const HBA_CAP: usize = 0x00;
const HBA_GHC: usize = 0x04;
const HBA_PI: usize = 0x0C;
const HBA_VS: usize = 0x10;
const GHC_AE: u32 = 1 << 31;

// Per-port registers: base = 0x100 + port*0x80.
pub const PORT_BASE: usize = 0x100;
pub const PORT_STRIDE: usize = 0x80;
pub const PX_CLB: usize = 0x00;
pub const PX_CLBU: usize = 0x04;
pub const PX_FB: usize = 0x08;
pub const PX_FBU: usize = 0x0C;
pub const PX_IS: usize = 0x10;
pub const PX_CMD: usize = 0x18;
pub const PX_TFD: usize = 0x20;
pub const PX_SIG: usize = 0x24;
pub const PX_SSTS: usize = 0x28;
pub const PX_SCTL: usize = 0x2C;
pub const PX_SERR: usize = 0x30;
pub const PX_CI: usize = 0x38;

pub const CMD_ST: u32 = 1 << 0;
pub const CMD_FRE: u32 = 1 << 4;
pub const CMD_FR: u32 = 1 << 14;
pub const CMD_CR: u32 = 1 << 15;
pub const TFD_BSY: u32 = 1 << 7;
pub const TFD_DRQ: u32 = 1 << 3;

const SIG_SATA: u32 = 0x0000_0101;

// THE DMA ARENA, IN NAMED PARTS (`gs::driver::arena`), each at the alignment AHCI requires of its
// PHYSICAL address (AHCI 1.3.1, 4.2): the command list 1 KiB, the received FIS 256 bytes, a command table
// 128 bytes. Taken in this order they land where the hand-placed offsets put them - 0x000, 0x400, 0x500
// and 0x1000 - so the device sees exactly what it saw before (`run` logs the layout once).
const CMD_LIST_LEN: usize = 32 * 32; // 32 command headers x 32 bytes
const RX_FIS_LEN: usize = 256;
pub const PRDT_AT: usize = 0x80;         // in the command table: the CFIS at 0, the one PRDT entry here
const CMD_TBL_LEN: usize = PRDT_AT + 16;
/// The most sectors one command moves, and so the data part's size: 64 sectors, 32 KiB.
const MAX_PER: u64 = 64;
const DATA_LEN: usize = MAX_PER as usize * 512;
/// The most disks served. Each has memory of its own (36 KiB of the arena), so that a command left running on a failing one cannot write into
/// what another's command brought. The cache model of a test build is 32 KiB of stack for each, and models one disk.
const DISKS: usize = if cfg!(feature = "volatile-cache-test") { 1 } else { crate::DISKS_MAX };
/// `PxSERR.DIAG.X`: what is plugged into the port has changed since this was last cleared.
const SERR_EXCHANGED: u32 = 1 << 26;
const COMMAND_TIMEOUT: &str = "command timeout (CI stuck)";
const PORT_BUSY: &str = "port busy before issue";

const ATA_IDENTIFY: u8 = 0xEC;
const ATA_READ_DMA_EXT: u8 = 0x25;
const ATA_WRITE_DMA_EXT: u8 = 0x35;
const ATA_FLUSH_EXT: u8 = 0xEA;

/// Bounded I/O retry (Phase H): a transient command error (bad/marginal sector, controller
/// hiccup) is retried this many times - with port error-recovery between attempts - before the
/// op is reported as failed. Bounded (§26.6); never an infinite retry loop.
const MAX_IO_ATTEMPTS: u32 = 3;

/// COMRESET DET-hold (`port_comreset` step 2). The AHCI spec wants DET held asserted >= 1 ms; this is
/// twice that. A HOLD, not a wait - nothing reports that the reset has been held long enough - so it is
/// `gs::driver::delay::hold`. It was `4_000_000` raw counter cycles, which is 2 ms only on the T630's
/// ~2 GHz counter and a different time on every other board.
const COMRESET_HOLD: Budget = Budget::ms(2);
/// C8-1: how long to wait for the SATA PHY to report a live link, and for the task file to go ready.
///
/// A DURATION, not a read count. These were `for _ in 0..2_000_000u32` loops over an MMIO register,
/// and a count is not a duration - two million reads is a different wall-clock wait on every machine,
/// so the same code waits milliseconds on one board and seconds on another. Neither number was chosen
/// against the hardware's actual timing; both were chosen to "feel long enough" on the machine in
/// front of someone. Commandment VIII: wait on truth, bounded by a clock.
///
/// The truth is the register; the clock only bounds how long we will believe it might still arrive.
///
/// It then became `400_000_000` raw counter cycles - a duration only on the board it was worked out on:
/// 200 ms on the T630's ~2 GHz counter, longer on a slower one. 300 ms keeps every board at or above
/// what it had (`gs::driver::wait`).
const LINK_WAIT: Budget = Budget::ms(300);
/// How long the command engine has to stop once ST or FRE is cleared (PxCMD.CR / PxCMD.FR). AHCI
/// 1.3.1 10.1.2 gives the controller 500 ms for each. These were 1,000,000 MMIO reads.
pub const ENGINE_STOP_WAIT: Budget = Budget::ms(500);
/// How long a command may take: the port going idle before it is issued, and its slot clearing after.
///
/// **Derived from the caller's deadline, not chosen by feel.** `fs` gives every block request 30 s
/// (`BLOCK_RPC_SECS`) and `issue_io` makes up to `MAX_IO_ATTEMPTS` (3) with `recover_port` between
/// them, so one attempt - idle, command, and a recovery that may COMRESET the port - must fit in under
/// ten seconds, or a failing disk is reported to nobody: `fs` has given up and the answer arrives late.
/// 1 s idle + 5 s command + about 1.6 s of recovery is about 7.6 s an attempt, 23 s for all three.
/// They were 2,000,000 and 5,000,000 MMIO reads, which at a microsecond a read could already overrun.
const CMD_IDLE_WAIT: Budget = Budget::ms(1_000);
/// The command's half of the budget above.
const CMD_DONE_WAIT: Budget = Budget::ms(5_000);

/// Blocks the cache holds. `TXN_CAP` in `fs` is 56, so 64 holds a whole journal transaction and the
/// model does not spill in the middle of one - a cache that evicts mid-transaction would be testing
/// the eviction, not the barrier.
#[cfg(feature = "volatile-cache-test")]
const VC_SLOTS: usize = 64;

/// A VOLATILE WRITE CACHE: acknowledged writes that are not yet on the medium (carnage §3.3).
///
/// **THIS IS THE ONE FAULT QEMU CANNOT MODEL FOR US, AND IT IS THE ONE `CLAUDE.md` §6.1 SAYS THE
/// WHOLE GUARANTEE TURNS ON.** A power-cut suite against a QEMU disk cuts a medium that already has
/// every acknowledged write - so the tests can pass for a reason that does not hold on real
/// hardware, where a drive may acknowledge a write into a cache it has not yet committed. §6.1 makes
/// crash recovery explicitly BACKEND-CONDITIONAL for exactly this reason, and until now nothing
/// exercised the conditional half.
///
/// The model is deliberately literal: a write is buffered and answered OK; it reaches the device
/// only when `fs` asks for the barrier it already declares (`OP_FLUSH`). The buffer is guest RAM, so
/// cutting the machine loses precisely what a real cache would lose, with no host-side cooperation
/// needed.
///
/// **Reads are served from it**, because a real drive cache does. Without that, `fs` would read back
/// stale blocks it had just written and any damage would be an artefact of the model rather than a
/// property of the filesystem.
///
/// Eviction writes the oldest slot through and SAYS SO. A silent eviction would make the cache
/// quietly stronger than it claims, which is the failure mode of every fault injector that flatters
/// the system under test.
#[cfg(feature = "volatile-cache-test")]
struct WriteCache {
    lba: core::cell::RefCell<[u64; VC_SLOTS]>,
    blk: core::cell::RefCell<[[u8; 512]; VC_SLOTS]>,
    n:   Cell<usize>,
    spilled: Cell<u32>,
}

#[cfg(feature = "volatile-cache-test")]
impl WriteCache {
    fn new() -> Self {
        WriteCache {
            lba: core::cell::RefCell::new([u64::MAX; VC_SLOTS]),
            blk: core::cell::RefCell::new([[0u8; 512]; VC_SLOTS]),
            n: Cell::new(0),
            spilled: Cell::new(0),
        }
    }
    /// Index of `lba` if it is held.
    fn find(&self, lba: u64) -> Option<usize> {
        let l = self.lba.borrow();
        (0..self.n.get()).find(|&i| l[i] == lba)
    }
}

/// What a disk says of itself in IDENTIFY DEVICE: its model, and word 217, how fast it turns (ACS-3): 1 is not at all, 0 that it does not say.
#[derive(Clone, Copy)]
struct Said { model: [u8; 40], turns: u16 }

/// Is it the one that `fs` named as in use (`OP_USE`), which is the only one written to?
#[derive(Clone, Copy, PartialEq)]
enum Used {
    No,
    Yes,
    /// It was, and then it was unplugged or exchanged: nothing more until `fs` has looked at it and named it again.
    Changed,
}

struct Ahci<'a> {
    hba: &'a Registers,
    cmd_list: Part,
    rx_fis: Part,
    cmd_tbl: Part,
    data: Part,
    port: u32,
    /// Total addressable 512-byte sectors, from IDENTIFY. Served on OP_CAPACITY.
    sectors: Cell<u64>,
    said: Cell<Said>,
    /// A disk beside the first that let a command run out of time is left alone until the list is asked for again (`OP_DISK`), so that one which
    /// fails costs the others one wait and not one for every block.
    gave_up: Cell<bool>,
    used: Cell<Used>,
    /// Owned here, like `forced_fails` - never a static (Commandment VI). Absent entirely on a
    /// shipping build, so a released driver cannot defer a write.
    #[cfg(feature = "volatile-cache-test")]
    cache: WriteCache,
    /// One-shot, so the lie is announced once rather than per barrier.
    #[cfg(feature = "lying-flush-test")]
    lied: Cell<bool>,
    /// Test-only (`io-error-test` build): force the next N read/write commands to fail, to
    /// exercise the retry + recovery path. Always 0 in production.
    forced_fails: Cell<u32>,
    /// Test-only (`write-tap` build): how many sectors have been written so far, so the host can
    /// order them. Present unconditionally because a `cfg` field would fork every construction
    /// site; it costs 8 bytes and is never read in a production build.
    tap_seq: Cell<u64>,
}

impl<'a> Ahci<'a> {
    /// `first` is the disk the machine's files are on, whose start a test build makes fail.
    fn new(hba: &'a Registers, port: u32, [cmd_list, rx_fis, cmd_tbl, data]: [Part; 4], first: bool) -> Ahci<'a> {
        let forced = if first && cfg!(feature = "io-error-test") { 2 } else { 0 };
        Ahci { hba, cmd_list, rx_fis, cmd_tbl, data, port, used: Cell::new(Used::No), sectors: Cell::new(0), said: Cell::new(Said { model: [b' '; 40], turns: 0 }),
               gave_up: Cell::new(false), forced_fails: Cell::new(forced),
               #[cfg(feature = "volatile-cache-test")] cache: WriteCache::new(),
               #[cfg(feature = "lying-flush-test")] lied: Cell::new(false),
               tap_seq: Cell::new(0) }
    }

    /// Bring the port up and ask the disk what it is.
    fn introduce(&self, ctx: &ServiceContext) {
        self.init_port(ctx);
        match self.identify(ctx) {
            Ok((said, sectors)) => {
                self.sectors.set(sectors); // served on OP_CAPACITY so `fs` sizes a flash to the disk
                self.said.set(said);
                ctx.log_fmt(format_args!(
                    "block-driver: AHCI port {} IDENTIFY OK - model='{}' sectors={} ({} MiB)",
                    self.port, core::str::from_utf8(&said.model).unwrap_or("?").trim_end(), sectors, sectors / 2048
                ));
            }
            Err(e) => ctx.log_fmt(format_args!("block-driver: AHCI port {} IDENTIFY FAILED: {}", self.port, e)),
        }
    }

    /// Is a disk plugged in there?
    fn plugged(&self) -> bool { self.pread(PX_SSTS) & 0xF == 3 }

    /// Has it stayed the same one since it was asked what it is?
    fn same(&self) -> bool { self.plugged() && self.pread(PX_SERR) & SERR_EXCHANGED == 0 }

    /// The list is asked for: one that was changed, or given up on, is asked again what it is.
    fn look_again(&self, ctx: &ServiceContext) {
        if !self.plugged() || self.same() && !self.gave_up.get() { return; }
        self.gave_up.set(false);
        if self.used.get() == Used::Yes {
            self.used.set(Used::Changed);
            ctx.log_fmt(format_args!("block-driver: AHCI port {}: the disk in use was unplugged or exchanged, and is looked at again", self.port));
        }
        self.sectors.set(0);
        self.introduce(ctx);
    }

    fn preg(&self, off: usize) -> usize {
        PORT_BASE + (self.port as usize) * PORT_STRIDE + off
    }
    fn pread(&self, off: usize) -> u32 {
        self.hba.read32(self.preg(off))
    }
    fn pwrite(&self, off: usize, v: u32) {
        self.hba.write32(self.preg(off), v);
    }

    /// DET-hold delay for COMRESET: `COMRESET_HOLD`, held by `gs::driver::delay`. Bounded (§26.6).
    fn comreset_delay(&self, ctx: &ServiceContext) {
        delay::hold(ctx, COMRESET_HOLD);
    }

    /// Hard PORT RESET (COMRESET) - what a cold boot does. A wedged port (a controller left BSY
    /// by, e.g., thousands of mid-command kills in a `chaos max-carnage` soak) cannot be cleared
    /// by the soft recovery in `init_port`/`recover_port`; only re-running the SATA OOB sequence
    /// frees it. Stop the command engine, pulse PxSCTL.DET (1 -> hold -> 0) to force COMRESET,
    /// wait for the PHY to re-establish communication, clear latched error/interrupt state, then
    /// restart the command engine. Every spin is bounded and proceeds after its bound exactly
    /// like `init_port` does (§26.6), so a missing/slow device can never wedge boot.
    ///
    /// **FIS-receive (FRE) is kept ON across the reset and CLB/FB must already be programmed.**
    /// The device posts an initial D2H Register FIS right after a COMRESET; the HBA only latches
    /// it (and clears PxTFD.BSY) when the receive area is armed (AHCI 10.1.2). If FRE were off /
    /// FB unset during the reset, that FIS is dropped and the port is stuck BSY forever - which is
    /// exactly what a wedge looks like. So both callers arm the receive area first: `init_port`
    /// programs CLB/FB before calling this; `recover_port` runs on an already-initialised port.
    fn port_comreset(&self, ctx: &ServiceContext) {
        // 1. Stop command processing (clear ST, wait CR clears) but keep FIS-receive ON (set FRE)
        //    so the device's post-reset initial D2H FIS is captured and PxTFD clears BSY.
        let cmd = self.pread(PX_CMD);
        self.pwrite(PX_CMD, (cmd & !CMD_ST) | CMD_FRE);
        let _ = wait::until(ctx, ENGINE_STOP_WAIT, || self.pread(PX_CMD) & CMD_CR == 0);
        // 2. Assert COMRESET: PxSCTL.DET = 1, hold >= 1 ms.
        let sctl = self.pread(PX_SCTL);
        self.pwrite(PX_SCTL, (sctl & !0xF) | 0x1);
        self.comreset_delay(ctx);
        // 3. De-assert: PxSCTL.DET = 0 (the controller runs COMRESET; the device re-establishes).
        let sctl = self.pread(PX_SCTL);
        self.pwrite(PX_SCTL, sctl & !0xF);
        // 4. Wait for the PHY to (re)establish communication: PxSSTS.DET == 3.
        let _ = wait::until(ctx, LINK_WAIT, || self.pread(PX_SSTS) & 0xF == 3);
        // 5. Clear latched SATA error + interrupt status (write-1-to-clear).
        self.pwrite(PX_SERR, 0xFFFF_FFFF);
        self.pwrite(PX_IS, 0xFFFF_FFFF);
        // 6. Wait for the device's initial D2H FIS to clear PxTFD.BSY, then restart the engine (ST).
        //    Each wait here proceeds after its bound, as before: a port that does not answer is left
        //    to the command that follows, which reports it.
        let _ = wait::until(ctx, LINK_WAIT, || self.pread(PX_TFD) & TFD_BSY == 0);
        let cmd = self.pread(PX_CMD);
        self.pwrite(PX_CMD, cmd | CMD_ST);
    }

    /// Stop the port, point it at our command list / FIS in the arena, COMRESET it, restart it.
    fn init_port(&self, ctx: &ServiceContext) {
        // Idle: clear ST + FRE, wait for CR + FR to clear.
        let cmd = self.pread(PX_CMD);
        self.pwrite(PX_CMD, cmd & !(CMD_ST | CMD_FRE));
        let _ = wait::until(ctx, ENGINE_STOP_WAIT, || self.pread(PX_CMD) & (CMD_CR | CMD_FR) == 0);
        // Program the command-list + received-FIS base (physical addresses) BEFORE the reset, so
        // the device's post-COMRESET initial D2H FIS lands in a valid receive area and PxTFD clears
        // BSY (AHCI 10.1.2 port-init order: arm FB/CLB before bringing the engine up).
        let cl = self.cmd_list.phys();
        self.pwrite(PX_CLB, cl as u32);
        self.pwrite(PX_CLBU, (cl >> 32) as u32);
        let fb = self.rx_fis.phys();
        self.pwrite(PX_FB, fb as u32);
        self.pwrite(PX_FBU, (fb >> 32) as u32);
        // Hard-reset the port (COMRESET) so EVERY (re)start clears a wedged port the way a cold boot
        // does - the soft path can't, and a chaos-soaked controller can boot BSY. With CLB/FB armed
        // above, port_comreset captures the reset's initial FIS and restarts the engine (FRE + ST).
        self.port_comreset(ctx);
    }

    /// Issue a single-PRDT command (slot 0) transferring `data_bytes` to/from the
    /// arena's `data` part (refused when larger than it). Builds the command header, command table FIS,
    /// and PRDT.
    fn issue(
        &self,
        ctx: &ServiceContext,
        ata_cmd: u8,
        lba: u64,
        count: u16,
        write: bool,
        data_bytes: u32,
    ) -> Result<(), &'static str> {
        // Wait until the port is idle (BSY + DRQ clear).
        if wait::until(ctx, CMD_IDLE_WAIT, || self.pread(PX_TFD) & (TFD_BSY | TFD_DRQ) == 0).is_err() {
            return Err(PORT_BUSY);
        }

        // THE DEVICE IS TOLD HOW MANY BYTES TO MOVE (the PRDT below), and nothing on the CPU side can stop
        // it going past the data part once it is told. So the count is checked here, against the part.
        if data_bytes as usize > self.data.len() {
            return Err("transfer larger than the data part");
        }

        // Command header[0]: CFL=5 dwords (H2D register FIS); PRDTL=1 if there's
        // data, 0 for no-data commands (e.g. FLUSH).
        let prdtl = if data_bytes > 0 { 1u32 } else { 0 };
        let dw0 = 5u32 | (if write { 1 << 6 } else { 0 }) | (prdtl << 16);
        self.cmd_list.write32(0, dw0);
        self.cmd_list.write32(4, 0); // PRDBC
        let ctba = self.cmd_tbl.phys();
        self.cmd_list.write32(8, ctba as u32);
        self.cmd_list.write32(12, (ctba >> 32) as u32);

        // Command table - H2D Register FIS (clear the 64-byte CFIS area first).
        for i in 0..16 {
            self.cmd_tbl.write32(i * 4, 0);
        }
        let dev: u32 = if ata_cmd == ATA_IDENTIFY { 0 } else { 0x40 }; // 0x40 = LBA
        // DW0: type 0x27 | C(byte1 bit7)=0x80 | command | featurel(0)
        self.cmd_tbl.write32(0, 0x27 | (0x80 << 8) | ((ata_cmd as u32) << 16));
        // DW1: lba[7:0] | lba[15:8] | lba[23:16] | device
        self.cmd_tbl.write32(
            4,
            (lba as u32 & 0xFF)
                | (((lba >> 8) as u32 & 0xFF) << 8)
                | (((lba >> 16) as u32 & 0xFF) << 16)
                | (dev << 24),
        );
        // DW2: lba[31:24] | lba[39:32] | lba[47:40] | featureh(0)
        self.cmd_tbl.write32(
            8,
            ((lba >> 24) as u32 & 0xFF)
                | (((lba >> 32) as u32 & 0xFF) << 8)
                | (((lba >> 40) as u32 & 0xFF) << 16),
        );
        // DW3: count[7:0] | count[15:8]
        self.cmd_tbl.write32(12, (count as u32 & 0xFF) | (((count >> 8) as u32 & 0xFF) << 8));

        // PRDT[0]: data base + (byte count - 1). Only for data commands.
        if data_bytes > 0 {
            let dba = self.data.phys();
            self.cmd_tbl.write32(PRDT_AT, dba as u32);
            self.cmd_tbl.write32(PRDT_AT + 4, (dba >> 32) as u32);
            self.cmd_tbl.write32(PRDT_AT + 8, 0);
            self.cmd_tbl.write32(PRDT_AT + 12, data_bytes - 1);
        }

        // Issue command slot 0 and wait for it to clear.
        self.pwrite(PX_CI, 1);
        if wait::until(ctx, CMD_DONE_WAIT, || self.pread(PX_CI) & 1 == 0).is_err() {
            return Err(COMMAND_TIMEOUT);
        }
        // Check the task-file error bit.
        if self.pread(PX_TFD) & 1 != 0 {
            return Err("ATA error (TFD.ERR)");
        }
        Ok(())
    }

    /// Clear the port's error state so a retried command can run: clear PxSERR + PxIS
    /// (write-1-to-clear), and if the command engine halted on the error (CR clear while ST is
    /// still set), restart it (toggle ST). Best-effort - used only on the retry path.
    fn recover_port(&self, ctx: &ServiceContext) {
        self.pwrite(PX_SERR, 0xFFFF_FFFF); // W1C all SATA error bits
        self.pwrite(PX_IS, 0xFFFF_FFFF);   // W1C all port interrupt-status bits
        let cmd = self.pread(PX_CMD);
        if cmd & CMD_ST != 0 && cmd & CMD_CR == 0 {
            // Engine halted on the error - stop fully, then restart.
            self.pwrite(PX_CMD, cmd & !CMD_ST);
            let _ = wait::until(ctx, ENGINE_STOP_WAIT, || self.pread(PX_CMD) & CMD_CR == 0);
            self.pwrite(PX_SERR, 0xFFFF_FFFF);
            let cmd2 = self.pread(PX_CMD);
            self.pwrite(PX_CMD, cmd2 | CMD_ST);
        }
        // ESCALATE: if the port is STILL stuck after the soft recovery above - either BSY, or a
        // command still latched in PxCI (a "command timeout (CI stuck)" that never set BSY - the
        // wedge a garbage/out-of-range LBA read leaves) - the controller is wedged in a way only a
        // real port reset clears. A soft recovery cannot clear a hardware-owned PxCI bit; a COMRESET
        // (what a cold boot does) resets the port and frees it. Gating this on BSY alone let a
        // CI-stuck-without-BSY wedge retry into the identical stuck state forever (Bug 2). Do it so a
        // RUNNING driver self-heals a wedged port without waiting for a restart - Commandment VIII in
        // the driver: a persistent stuck command is a failure-truth we must act on, not spin on.
        if self.pread(PX_TFD) & TFD_BSY != 0 || self.pread(PX_CI) != 0 {
            self.port_comreset(ctx);
        }
    }

    /// Test-only fault injection (`io-error-test` build): force a read/write command to fail so
    /// the retry path runs. Returns `Some(Err)` to inject, `None` to issue for real. A no-op
    /// (always `None`) in production.
    #[cfg(feature = "io-error-test")]
    fn maybe_inject(&self, ata_cmd: u8) -> Option<Result<(), &'static str>> {
        if self.forced_fails.get() > 0 && (ata_cmd == ATA_READ_DMA_EXT || ata_cmd == ATA_WRITE_DMA_EXT) {
            self.forced_fails.set(self.forced_fails.get() - 1);
            return Some(Err("injected I/O error (io-error-test)"));
        }
        None
    }
    #[cfg(not(feature = "io-error-test"))]
    fn maybe_inject(&self, _ata_cmd: u8) -> Option<Result<(), &'static str>> { None }

    /// Issue an ATA command with **bounded retries + port recovery** (Phase H). A transient
    /// error is recovered transparently (logged so it's visible); a persistent one is reported
    /// loudly (§3.12) and returns Err. All data read/write/zero commands go through here.
    fn issue_io(&self, ctx: &ServiceContext, op: &str, ata_cmd: u8, lba: u64,
                count: u16, write: bool, data_bytes: u32) -> Result<(), &'static str> {
        if !self.on_disk(lba, count) {
            ctx.log_fmt(format_args!("block-driver: {} lba {} REFUSED - the disk has {} blocks", op, lba, self.sectors.get()));
            return Err("past the end of the disk");
        }
        if self.gave_up.get() { return Err("given up on until it is asked about again"); }
        let mut last = "unknown error";
        for attempt in 1..=MAX_IO_ATTEMPTS {
            let r = self.maybe_inject(ata_cmd)
                .unwrap_or_else(|| self.issue(ctx, ata_cmd, lba, count, write, data_bytes));
            match r {
                Ok(()) => {
                    if attempt > 1 {
                        ctx.log_fmt(format_args!(
                            "block-driver: {} lba {} recovered after {} attempt(s)", op, lba, attempt));
                    }
                    return Ok(());
                }
                Err(e) => {
                    last = e;
                    ctx.log_fmt(format_args!(
                        "block-driver: {} lba {} failed (attempt {}/{}): {} - recovering, will retry",
                        op, lba, attempt, MAX_IO_ATTEMPTS, e));
                    self.recover_port(ctx);
                    if self.used.get() == Used::No && (e == COMMAND_TIMEOUT || e == PORT_BUSY) {
                        ctx.log_fmt(format_args!("block-driver: AHCI port {}: this disk does not answer, and is left alone until `drives` asks again", self.port));
                        self.gave_up.set(true);
                        return Err(e);
                    }
                }
            }
        }
        ctx.log_fmt(format_args!(
            "block-driver: {} lba {} FAILED after {} attempts: {} (reporting error, §3.12)",
            op, lba, MAX_IO_ATTEMPTS, last));
        Err(last)
    }

    /// Is all of it on the disk? A command has 48 bits for a block's number, so a larger one would reach another block than was asked for.
    fn on_disk(&self, lba: u64, count: u16) -> bool {
        lba.checked_add(u64::from(count)).is_some_and(|end| end <= self.sectors.get())
    }

    /// IDENTIFY DEVICE → (what it says of itself, total sectors).
    fn identify(&self, ctx: &ServiceContext) -> Result<(Said, u64), &'static str> {
        self.issue(ctx, ATA_IDENTIFY, 0, 0, false, 512)?;
        // Model: words 27..47, each word's two bytes ATA-swapped.
        let mut model = [b' '; 40];
        for w in 0..20 {
            let word = self.data.read16((27 + w) * 2);
            model[w * 2] = (word >> 8) as u8;
            model[w * 2 + 1] = (word & 0xFF) as u8;
        }
        // LBA48 sector count: words 100..104. Fall back to LBA28 (words 60..62).
        let lba48 = (self.data.read16(100 * 2) as u64)
            | ((self.data.read16(101 * 2) as u64) << 16)
            | ((self.data.read16(102 * 2) as u64) << 32)
            | ((self.data.read16(103 * 2) as u64) << 48);
        let sectors = if lba48 != 0 {
            lba48
        } else {
            (self.data.read16(60 * 2) as u64)
                | ((self.data.read16(61 * 2) as u64) << 16)
        };
        Ok((Said { model, turns: self.data.read16(217 * 2) }, sectors))
    }

    /// Read one 512-byte sector at `lba` into `out` (READ DMA EXT), with bounded retry.
    fn read_block(&self, ctx: &ServiceContext, lba: u64, out: &mut [u8; 512]) -> Result<(), &'static str> {
        self.issue_io(ctx, "read", ATA_READ_DMA_EXT, lba, 1, false, 512)?;
        self.data.read_into(0, out);
        Ok(())
    }

    /// Read `count` consecutive sectors from `lba` into `out` (`count` x 512 bytes) in ONE READ DMA EXT,
    /// with `read_block`'s bounded retry (`OP_READ_BLOCKS`). `count` is at most `MAX_PER`, the
    /// `data` part's size.
    #[cfg_attr(feature = "volatile-cache-test", allow(dead_code))]
    fn read_blocks(&self, ctx: &ServiceContext, lba: u64, out: &mut [u8], count: usize) -> Result<(), &'static str> {
        self.issue_io(ctx, "read", ATA_READ_DMA_EXT, lba, count as u16, false, (count * 512) as u32)?;
        self.data.read_into(0, &mut out[..count * 512]);
        Ok(())
    }

    /// Record a sector this driver just wrote: its ORDER, its LBA and its bytes
    /// (`write-tap` build only; compiled to nothing otherwise).
    ///
    /// **A tap, not a valve.** It runs AFTER the write has succeeded and changes nothing about what
    /// was written or when, which is the whole reason this exists rather than a fault injector: an
    /// injector can only tear where somebody chose, and it perturbs the very path under test. With
    /// the order and the content in hand, the host can build the disk state after ANY prefix of an
    /// operation's writes - which is not an approximation of a power cut, it is exactly what one
    /// produces - and boot each of them. `docs/gsfs-carnage.md` 3.1.
    ///
    /// Emitted as 8 lines of 64 bytes because the SDK renders a log line through a fixed 256-byte
    /// stack buffer (26.6.1); 512 bytes of hex is 1024 characters and would be truncated in silence.
    /// One self-describing line shape, so the host parses one regex:
    ///
    /// ```text
    /// btap <seq> <lba> <chunk 0-7> <128 hex chars>
    /// ```
    #[cfg(feature = "write-tap")]
    fn write_tap(&self, ctx: &ServiceContext, lba: u64, data: &[u8; 512]) {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let seq = self.tap_seq.get().wrapping_add(1);
        self.tap_seq.set(seq);
        for chunk in 0..8usize {
            let mut line = [0u8; 128];
            for i in 0..64usize {
                let b = data[chunk * 64 + i];
                line[i * 2] = HEX[(b >> 4) as usize];
                line[i * 2 + 1] = HEX[(b & 0xf) as usize];
            }
            // Every byte written above is one of HEX, so this cannot fail; `unwrap_or` keeps the
            // no-panic rule rather than asserting it (Commandment V).
            let hex = core::str::from_utf8(&line).unwrap_or("?");
            ctx.log_fmt(format_args!("btap {} {} {} {}", seq, lba, chunk, hex));
        }
    }
    #[cfg(not(feature = "write-tap"))]
    fn write_tap(&self, _ctx: &ServiceContext, _lba: u64, _data: &[u8; 512]) {}

    /// Write one 512-byte sector of `data` to `lba` (WRITE DMA EXT, no flush - see below), with bounded retry.
    fn write_block(&self, ctx: &ServiceContext, lba: u64, data: &[u8; 512]) -> Result<(), &'static str> {
        self.data.write_from(0, data);
        self.issue_io(ctx, "write", ATA_WRITE_DMA_EXT, lba, 1, true, 512)?;
        // Only on the success path: a write that failed did not reach the medium, so recording it
        // would hand the host a disk state that never existed.
        self.write_tap(ctx, lba, data);
        // NO FLUSH HERE. Ordering is the CALLER's to declare, and `fs` already declares it.
        //
        // This issued a full FLUSH CACHE EXT after every 512-byte sector. A journal transaction is
        // several writes - staged blocks, the commit record, the checkpoint, both superblock copies -
        // so one `write /sc/a.txt hello` paid a stack of full device flushes. Measured on x86: writes
        // 40-57 s against reads at 8.8 s, and reads issue no flush. The Pi never showed it because
        // the USB backend issues no PER-WRITE flush - there was nothing there to be slow. (This line
        // used to attribute that to the stick refusing SYNCHRONIZE CACHE outright; it does not refuse
        // it - §6.1, amendment 2026-09-23. The reason the Pi was quiet is the per-write flush this
        // driver used to do and the USB path never did.)
        //
        // The flushes that MATTER are still issued, explicitly, by the layer that knows where the
        // ordering points are: `fs` flushes at BARRIER 1 (staged blocks durable before the commit
        // record that authorises replaying them) and BARRIER 2 (commit record durable before any home
        // block is overwritten), and `format` flushes before it returns. Those two barriers ARE the
        // atomicity §6.1 claims; a flush after every sector adds nothing to them.
        //
        // What changes: a data-block write not followed by a barrier may sit in the drive cache, so a
        // power cut can lose the tail of freshly written FILE DATA. Metadata stays crash-consistent,
        // which is exactly what §6.1 claims and no more. OP_FLUSH still issues a real flush.
        Ok(())
    }

    /// Write `count` consecutive sectors from `lba` (`data`, `count` x 512 bytes) in ONE WRITE DMA EXT, with
    /// `write_block`'s bounded retry and, for its reason, no flush (`OP_WRITE_BLOCKS`). `count` is at most
    /// `WRITE_RUN_MAX`, well inside the `data` part (`MAX_PER` sectors).
    #[cfg_attr(feature = "volatile-cache-test", allow(dead_code))]
    fn write_blocks(&self, ctx: &ServiceContext, lba: u64, data: &[u8], count: usize) -> Result<(), &'static str> {
        self.data.write_from(0, &data[..count * 512]);
        self.issue_io(ctx, "write", ATA_WRITE_DMA_EXT, lba, count as u16, true, (count * 512) as u32)?;
        for s in 0..count {
            let mut sec = [0u8; 512];
            sec.copy_from_slice(&data[s * 512..(s + 1) * 512]);
            self.write_tap(ctx, lba + s as u64, &sec);
        }
        Ok(())
    }

    /// Write `count` zeroed sectors from `lba`, batched into multi-sector WRITE DMA EXT
    /// commands (up to MAX_PER sectors each - bounded by the arena's `data` part, `DATA_LEN`). One
    /// IPC call zeros a whole run, so `fs` can clear a big bitmap without per-block traffic.
    fn write_zeros(&self, ctx: &ServiceContext, lba: u64, count: u64) -> Result<(), &'static str> {
        if count == 0 {
            return Ok(());
        }
        // Zero the data buffer once; it stays zero across the batched commands.
        for i in 0..(MAX_PER as usize * 512 / 4) {
            self.data.write32(i * 4, 0);
        }
        let mut lba = lba;
        let mut left = count;
        while left > 0 {
            let n = left.min(MAX_PER);
            self.issue_io(ctx, "write-zeros", ATA_WRITE_DMA_EXT, lba, n as u16, true, (n * 512) as u32)?;
            lba += n;
            left -= n;
        }
        // No flush, for the reason in `write_block`: the caller declares its barriers, and the one
        // caller of this - `format` - flushes explicitly before it returns.
        Ok(())
    }

    /// Serve one block-IPC request (same protocol as the ATA PIO backend),
    /// replying through the client's `reply` cap.
    /// Buffer a write instead of issuing it. `false` = not cached, do the real write.
    ///
    /// Evicts the oldest slot by writing it THROUGH, and says so: an injector that quietly grows
    /// stronger than it claims is worse than none.
    #[cfg(feature = "volatile-cache-test")]
    fn cache_write(&self, ctx: &ServiceContext, lba: u64, data: &[u8]) -> bool {
        if let Some(i) = self.cache.find(lba) {
            self.cache.blk.borrow_mut()[i][..data.len().min(512)]
                .copy_from_slice(&data[..data.len().min(512)]);
            return true;
        }
        if self.cache.n.get() == VC_SLOTS {
            // Oldest through to the medium, so the cache stays bounded (§26.6.1).
            let (elba, eblk) = {
                let l = self.cache.lba.borrow();
                let b = self.cache.blk.borrow();
                (l[0], b[0])
            };
            let _ = self.write_block(ctx, elba, &eblk);
            self.cache.spilled.set(self.cache.spilled.get() + 1);
            if self.cache.spilled.get() == 1 {
                ctx.log("block-driver: [volatile-cache] the cache filled - oldest blocks are being written THROUGH (the model is weaker from here)");
            }
            let mut l = self.cache.lba.borrow_mut();
            let mut b = self.cache.blk.borrow_mut();
            for i in 1..VC_SLOTS { l[i - 1] = l[i]; b[i - 1] = b[i]; }
            self.cache.n.set(VC_SLOTS - 1);
        }
        let i = self.cache.n.get();
        self.cache.lba.borrow_mut()[i] = lba;
        let n = data.len().min(512);
        self.cache.blk.borrow_mut()[i][..n].copy_from_slice(&data[..n]);
        self.cache.n.set(i + 1);
        true
    }

    /// Serve a read from the cache if it holds that block - a real drive cache does.
    #[cfg(feature = "volatile-cache-test")]
    fn cache_read(&self, lba: u64, out: &mut [u8]) -> bool {
        match self.cache.find(lba) {
            Some(i) => { let b = self.cache.blk.borrow(); let n = out.len().min(512);
                         out[..n].copy_from_slice(&b[i][..n]); true }
            None => false,
        }
    }

    /// Commit everything held, then let the caller issue the real device flush.
    #[cfg(feature = "volatile-cache-test")]
    fn cache_commit(&self, ctx: &ServiceContext) -> bool {
        // THE DRIVE THAT ACCEPTS THE BARRIER AND DOES NOTHING - `CLAUDE.md` §6.1's unguaranteed
        // case. No device in this project is known to behave this way; the Pi 2's stick was named
        // here and does NOT (§6.1, amendment 2026-09-23 - it accepts the flush, and an unassisted
        // cut on that board replayed the journal). Which is exactly why this feature exists: the
        // case is real, nothing we own exhibits it, so it is MODELLED rather than waited for.
        //
        // This is what the journal's `data_crc` was built for. With an HONEST cache the check can
        // never fire: staged blocks and the commit record that authorises them land together at the
        // same barrier, so a cut leaves both or neither. Only when durability happens by EVICTION,
        // in whatever order that falls, can a commit record survive while its payload does not -
        // and that is the state `fs` must refuse to apply rather than copy garbage over live
        // metadata. Nothing had ever put it in that state.
        #[cfg(feature = "lying-flush-test")]
        {
            if !self.lied.get() {
                self.lied.set(true);
                ctx.log("block-driver: [lying-flush] this drive ACCEPTS the barrier and commits NOTHING - durability is by eviction only");
            }
            return true;
        }
        #[cfg(not(feature = "lying-flush-test"))]
        {
        let n = self.cache.n.get();
        if n == 0 { return true; }
        // A block that did not reach the medium is a barrier that did not hold: counted and said, and
        // the flush answers ERR. The results were discarded until 2026-10-10 (`backlog/fixed/80` V9).
        let mut failed = 0usize;
        for i in 0..n {
            let (lba, blk) = { (self.cache.lba.borrow()[i], self.cache.blk.borrow()[i]) };
            if self.write_block(ctx, lba, &blk).is_err() { failed += 1; }
        }
        self.cache.n.set(0);
        if failed > 0 {
            ctx.log_fmt(format_args!(
                "block-driver: [volatile-cache] barrier - {} of {} cached block(s) FAILED to commit", failed, n));
            return false;
        }
        ctx.log_fmt(format_args!("block-driver: [volatile-cache] barrier - {} cached block(s) committed", n));
        true
        }
    }

    fn serve(&self, ctx: &ServiceContext, p: &[u8], reply: crate::Reply) {
        use super::{OP_CAPACITY, OP_FLUSH, OP_READ_BLOCK, OP_READ_BLOCKS, OP_WRITE_BLOCK, OP_WRITE_BLOCKS,
                    OP_WRITE_ZEROS, READ_RUN_MAX, STATUS_ERR, STATUS_OK, WRITE_RUN_MAX};
        let err = |ctx: &ServiceContext| { reply.send(ctx, &[STATUS_ERR]); };
        if p.is_empty() {
            err(ctx);
            return;
        }
        // OP_CAPACITY carries no LBA; read/write carry [op, lba:u64 LE, (write: 512 data)].
        // The LBA is u64 so GSFS's u64 fields reach the device unchanged (persistence §6.3).
        if p[0] == OP_FLUSH {
            // Issue the flush and report what the DRIVE said. An earlier version of this branch
            // replied OK unconditionally, with a comment claiming FLUSH CACHE was "not implemented
            // here" - which was wrong about this very file. It IS implemented, right below.
            //
            // `write_block` and `write_zeros` used to flush after every write, and this comment used
            // to cite that as "durability per-write, strictly stronger than on demand". They no
            // longer do: a flush per 512-byte sector cost a journal transaction a stack of full
            // device flushes and made every file write on x86 take tens of seconds. Ordering is
            // declared by `fs` at its journal barriers, and THIS branch is how it declares it - so
            // this command is now the only flush the drive ever sees, and answering it honestly
            // matters more than it did before. Replying OK for a command never
            // sent was an ASSERTED guarantee rather than an earned one, and that is the silent
            // fallback §26.7 forbids - the caller cannot tell a flush that happened from one that
            // did not. It costs three lines to answer honestly, so it answers honestly.
            // THE BARRIER IS WHERE THE CACHE BECOMES DURABLE, which is the whole model: everything
            // acknowledged since the last one reaches the medium here and nowhere else.
            #[cfg(feature = "volatile-cache-test")]
            let committed = self.cache_commit(ctx);
            #[cfg(not(feature = "volatile-cache-test"))]
            let committed = true;
            let st = match self.issue_io(ctx, "flush", ATA_FLUSH_EXT, 0, 0, false, 0) {
                Ok(()) if committed => STATUS_OK,
                _ => STATUS_ERR,
            };
            reply.send(ctx, &[st]);
            return;
        }
        if p[0] == OP_CAPACITY {
            let mut out = [0u8; 9];
            out[0] = STATUS_OK;
            out[1..9].copy_from_slice(&self.sectors.get().to_le_bytes());
            reply.send(ctx, &out);
            return;
        }
        if p.len() < 9 {
            err(ctx);
            return;
        }
        let lba = u64::from_le_bytes([p[1], p[2], p[3], p[4], p[5], p[6], p[7], 0]); // the last byte is which disk (`disk_of`)
        match p[0] {
            OP_READ_BLOCK => {
                let mut out = [0u8; 1 + 512];
                let mut sec = [0u8; 512];
                // FROM THE CACHE IF IT IS THERE - a real drive cache serves reads, and without this
                // `fs` would read back stale blocks it had just written, making any damage an
                // artefact of the model rather than a property of the filesystem.
                #[cfg(feature = "volatile-cache-test")]
                if self.cache_read(lba, &mut sec) {
                    out[0] = STATUS_OK;
                    out[1..].copy_from_slice(&sec);
                    reply.send(ctx, &out);
                    return;
                }
                match self.read_block(ctx, lba, &mut sec) {
                    Ok(()) => {
                        out[0] = STATUS_OK;
                        out[1..].copy_from_slice(&sec);
                        reply.send(ctx, &out);
                    }
                    Err(_) => err(ctx),
                }
            }
            OP_READ_BLOCKS => {
                // [op, lba:u64, count:u8] -> [status, count x 512] - a run of consecutive blocks, one command.
                let count = p.get(9).copied().unwrap_or(0) as usize;
                if count > READ_RUN_MAX {
                    // The cache model of a test build answers block by block; the caller then asks for short runs, which it serves.
                    #[cfg(feature = "volatile-cache-test")]
                    err(ctx);
                    #[cfg(not(feature = "volatile-cache-test"))]
                    super::read_beside(ctx, lba, count, MAX_PER as usize, reply, |at, out| self.read_blocks(ctx, at, out, out.len() / 512).is_ok());
                    return;
                }
                if count == 0 {
                    err(ctx);
                    return;
                }
                let mut out = [0u8; 1 + READ_RUN_MAX * 512];
                // The cache model answers block by block, as `OP_READ_BLOCK` asks it.
                #[cfg(feature = "volatile-cache-test")]
                let ok = (0..count).all(|s| {
                    let mut sec = [0u8; 512];
                    let at = lba + s as u64;
                    let got = self.cache_read(at, &mut sec) || self.read_block(ctx, at, &mut sec).is_ok();
                    if got { out[1 + s * 512..1 + (s + 1) * 512].copy_from_slice(&sec); }
                    got
                });
                #[cfg(not(feature = "volatile-cache-test"))]
                let ok = self.read_blocks(ctx, lba, &mut out[1..1 + count * 512], count).is_ok();
                if ok {
                    out[0] = STATUS_OK;
                    reply.send(ctx, &out[..1 + count * 512]);
                } else {
                    err(ctx);
                }
            }
            OP_WRITE_BLOCK => {
                if p.len() < 9 + 512 {
                    err(ctx);
                    return;
                }
                let mut sec = [0u8; 512];
                sec.copy_from_slice(&p[9..9 + 512]);
                // ACKNOWLEDGED, NOT DURABLE. The block sits in guest RAM until `fs` asks for the
                // barrier it already declares; cutting the machine loses exactly what a real drive
                // cache would lose (carnage §3.3, CLAUDE.md §6.1).
                #[cfg(feature = "volatile-cache-test")]
                if self.cache_write(ctx, lba, &sec) {
                    reply.send(ctx, &[STATUS_OK]);
                    return;
                }
                let status = match self.write_block(ctx, lba, &sec) {
                    Ok(()) => STATUS_OK,
                    Err(_) => STATUS_ERR,
                };
                reply.send(ctx, &[status]);
            }
            OP_WRITE_BLOCKS => {
                // [op, lba:u64, count:u8, count x 512] - a run of consecutive blocks, one command.
                let count = p.get(9).copied().unwrap_or(0) as usize;
                if count == 0 || count > WRITE_RUN_MAX || p.len() < 10 + count * 512 {
                    err(ctx);
                    return;
                }
                let data = &p[10..10 + count * 512];
                // The cache model takes blocks one at a time, as `OP_WRITE_BLOCK` gives them to it.
                #[cfg(feature = "volatile-cache-test")]
                {
                    let mut ok = true;
                    for s in 0..count {
                        let at = lba + s as u64;
                        let mut sec = [0u8; 512];
                        sec.copy_from_slice(&data[s * 512..(s + 1) * 512]);
                        if !self.cache_write(ctx, at, &sec) && self.write_block(ctx, at, &sec).is_err() {
                            ok = false;
                            break;
                        }
                    }
                    reply.send(ctx, &[if ok { STATUS_OK } else { STATUS_ERR }]);
                }
                #[cfg(not(feature = "volatile-cache-test"))]
                {
                    let status = match self.write_blocks(ctx, lba, data, count) {
                        Ok(()) => STATUS_OK,
                        Err(_) => STATUS_ERR,
                    };
                    reply.send(ctx, &[status]);
                }
            }
            OP_WRITE_ZEROS => {
                // [op, lba:u64, count:u64] - zero `count` blocks from `lba`.
                if p.len() < 17 {
                    err(ctx);
                    return;
                }
                let count = u64::from_le_bytes([p[9], p[10], p[11], p[12], p[13], p[14], p[15], p[16]]);
                let status = match self.write_zeros(ctx, lba, count) {
                    Ok(()) => STATUS_OK,
                    Err(_) => STATUS_ERR,
                };
                reply.send(ctx, &[status]);
            }
            _ => err(ctx),
        }
    }
}

/// Wait (bounded) for a port's SATA PHY to establish communication (`PxSSTS.DET == 3`), COMRESET-ing
/// the port to re-run the OOB sequence if it has not. Returns `true` iff a device established.
///
/// **Why this exists.** The disk-detection loop in `run` used to read `PxSSTS.DET` exactly once, with
/// no reset and no wait, and idle forever on `DET != 3`. But the SATA PHY does not always have
/// communication established at the instant block-driver first probes - a warm reboot (no power cycle
/// to re-run OOB), or a `chaos max-carnage` soak that re-inits the HBA through rapid block-driver
/// respawns, both leave the link mid-establishment. A one-shot read then mis-declared "no SATA disk
/// found" on a disk that was physically present, `fs` never mounted, and every fs-dependent command
/// hung. This gives the link a bounded window to come up on its own, and if it still has not, forces a
/// COMRESET (pulse `PxSCTL.DET` 1 -> hold -> 0, the same OOB kick a cold boot does) and waits again.
///
/// This is bounded hardware-truth waiting (the `port_comreset` idiom, §26.6): every spin proceeds
/// after its bound, so a genuinely empty port still returns `false` **loudly** rather than wedging
/// boot. It touches only `PxSCTL`/`PxSSTS`/`PxSERR` (detection state) - the command engine and CLB/FB
/// are left to `init_port`, which runs a full `port_comreset` on the chosen port afterwards.
fn wait_port_ready(ctx: &ServiceContext, hba: &Registers, base: usize) -> bool {
    // 1. Fast path + slow-establish: a healthy, already-up link returns on the first read (zero added
    //    latency); a slow one gets `LINK_WAIT` (a clock, `gs::driver::wait`).
    if wait::until(ctx, LINK_WAIT, || hba.read32(base + PX_SSTS) & 0xF == 3).is_ok() {
        return true;
    }
    // 2. Still not up - force a COMRESET to re-run OOB: assert PxSCTL.DET = 1, hold >= 1 ms, de-assert.
    let sctl = hba.read32(base + PX_SCTL);
    hba.write32(base + PX_SCTL, (sctl & !0xF) | 0x1);
    delay::hold(ctx, COMRESET_HOLD);
    let sctl = hba.read32(base + PX_SCTL);
    hba.write32(base + PX_SCTL, sctl & !0xF);
    // 3. Wait (bounded) for the PHY to (re)establish, then clear the error bits the reset latched.
    if wait::until(ctx, LINK_WAIT, || hba.read32(base + PX_SSTS) & 0xF == 3).is_ok() {
        hba.write32(base + PX_SERR, 0xFFFF_FFFF); // W1C - init_port's COMRESET clears again
        return true;
    }
    false
}

/// Which disk a request is for: the last byte of its block number, or the byte after an operation that names no block. 0 when it does not say.
fn disk_of(body: &[u8]) -> usize {
    let at = if matches!(body.first(), Some(&(crate::OP_CAPACITY | crate::OP_FLUSH | crate::OP_DISK | crate::OP_USE))) { 1 } else { 8 };
    (body.get(at).copied().unwrap_or(0) & !crate::IN_USE) as usize
}

/// Is a request for the disk in use, whichever that is?
fn for_used(body: &[u8]) -> bool {
    let at = if matches!(body.first(), Some(&(crate::OP_CAPACITY | crate::OP_FLUSH))) { 1 } else { 8 };
    body.get(at).is_some_and(|b| b & crate::IN_USE != 0)
}

/// Take up every disk that a port reports and that is not served yet. A port is looked at and not waited for: being sure that one is empty takes
/// 0.6 s. So it costs nothing to do again whenever the list is asked for, and a disk that was slow, or was plugged in since, is found then.
fn find_others<'a>(ctx: &ServiceContext, hba: &'a Registers, ports: u32, disks: &mut [Option<Ahci<'a>>; DISKS], room: &mut godspeed::driver::arena::Layout) {
    for port in (0..32u32).filter(|p| ports >> p & 1 == 1) {
        let base = PORT_BASE + port as usize * PORT_STRIDE;
        if hba.read32(base + PX_SSTS) & 0xF != 3 || hba.read32(base + PX_SIG) != SIG_SATA { continue; }
        if disks.iter().flatten().any(|d| d.port == port) { continue; }
        let Some(free) = disks.iter_mut().find(|d| d.is_none()) else { return };
        let parts = match take_parts(room) {
            Ok(parts) => parts,
            Err(e) => { ctx.log_fmt(format_args!("block-driver: AHCI port {}: a disk, and {}; not used", port, e)); return; }
        };
        free.insert(Ahci::new(hba, port, parts, false)).introduce(ctx);
    }
}

/// The memory of one disk. The alignments are AHCI's, of the physical address.
fn take_parts(room: &mut godspeed::driver::arena::Layout) -> Result<[Part; 4], godspeed::driver::arena::NoRoom> {
    Ok([room.take("command list", CMD_LIST_LEN, 1024)?, room.take("received FIS", RX_FIS_LEN, 256)?,
        room.take("command table", CMD_TBL_LEN, 128)?, room.take("data", DATA_LEN, 4096)?])
}

/// No disk (or no DMA arena): serve block IPC with a bounded, LOUD answer instead of idling silently.
///
/// The old no-disk path was `loop { ctx.yield_cpu(); }` - it never called `recv`, so a client's
/// request sat unanswered in our queue forever. `fs`'s mount reads block on `request_with_reply`,
/// which wakes on peer *death* but not on an alive-but-silent peer, so fs blocked on the first mount
/// read, never reached its "storage-unavailable" degraded path, and every fs-dependent shell command
/// (`dir`, `cd`, history) hung. Answering loudly here fixes that at the root: we reply to `OP_CAPACITY`
/// with a true 0 sectors (fs reads `Some(0)` = genuinely no disk, its designed degraded trigger) and
/// to every read/write with `STATUS_ERR`. fs then mounts *degraded* and serves clients `FS_NOFS` - a
/// loud failure that returns to the prompt, never a hang. If a disk later appears, block-driver is
/// restarted (Phase D) and re-runs full detection from the top.
fn serve_no_disk(ctx: &ServiceContext) -> ! {
    use super::{OP_CAPACITY, STATUS_ERR, STATUS_OK};
    loop {
        let msg = gs::ipc::recv(ctx);
        let reply = match gs::ipc::take_sent_cap(ctx) {
            Some(c) => c,
            None => continue,
        };
        let raw = msg.payload_bytes();
        let (tag, p) = match raw.split_first() {
            Some((t, rest)) => (*t, rest),
            None => (0, &raw[..0]),
        };
        let reply = crate::Reply::plain(reply, tag);
        if !p.is_empty() && p[0] == OP_CAPACITY {
            // Capacity reply is [STATUS_OK, sectors:u64 LE]; sectors = 0 = "genuinely no disk".
            let mut out = [0u8; 9];
            out[0] = STATUS_OK;
            reply.send(ctx, &out);
        } else {
            reply.send(ctx, &[STATUS_ERR]);
        }
        gs::cap::remove(ctx, reply.cap);
    }
}

/// Detect the HBA + disk, init the port, IDENTIFY, read-self-test sector 0, then serve block I/O to
/// `fs` forever. With no disk or no DMA arena it serves the no-disk answers instead (`serve_no_disk`).
pub fn run(ctx: &ServiceContext, hba: &Registers) -> ! {
    let cap = hba.read32(HBA_CAP);
    let vs = hba.read32(HBA_VS);
    let mut ghc = hba.read32(HBA_GHC);
    if ghc & GHC_AE == 0 {
        hba.write32(HBA_GHC, ghc | GHC_AE);
        ghc = hba.read32(HBA_GHC);
    }
    let pi = hba.read32(HBA_PI);
    ctx.log_fmt(format_args!(
        "block-driver: AHCI HBA v{:x}.{:02x} CAP={:#010x} ({} ports, {} cmd slots) GHC={:#x} PI={:#010x}",
        (vs >> 16) & 0xffff, (vs >> 8) & 0xff, cap, (cap & 0x1F) + 1, ((cap >> 8) & 0x1F) + 1, ghc, pi
    ));

    let mut disk_port = None;
    for p in 0..32u32 {
        if pi & (1 << p) == 0 {
            continue;
        }
        let base = PORT_BASE + (p as usize) * PORT_STRIDE;
        // Wait (bounded) for the SATA PHY to establish, COMRESET-ing the port if a bare read finds it
        // not up yet. A one-shot PxSSTS.DET read misses a slow-to-establish link (warm reboot, or a
        // chaos soak that re-inits the HBA repeatedly) and mis-declared "no disk" -> idle forever.
        if !wait_port_ready(ctx, hba, base) {
            continue;
        }
        // After DET==3 the device posts its initial D2H Register FIS, which clears PxTFD.BSY/DRQ and
        // latches the signature into PxSIG. Reading PxSIG the instant DET goes up can catch it BEFORE
        // that FIS lands: observed under a heavy restart-storm as a physically-present disk reading
        // sig=0xffffffff, mis-declared "no SATA disk" (fs then degraded until a manual restart, LS1).
        // Wait (bounded) for the task file to go ready, THEN read the signature. A healthy port has
        // BSY already clear so this returns on the first read (zero added latency); an empty port never
        // reaches here (wait_port_ready fails DET first), so no empty-port waste.
        let _ = wait::until(ctx, LINK_WAIT, || hba.read32(base + PX_TFD) & (TFD_BSY | TFD_DRQ) == 0);
        let sig = hba.read32(base + PX_SIG);
        ctx.log_fmt(format_args!(
            "block-driver: AHCI port {}: device present (DET=3) sig={:#010x}{}",
            p, sig, if sig == SIG_SATA { " - SATA disk" } else { "" }
        ));
        if sig == SIG_SATA && disk_port.is_none() {
            disk_port = Some(p);
            // The machine's files are on the first, so stop there and let `fs` mount; the others are found when
            // somebody asks for them (`find_others`). Probing further is
            // pure waste - and on an empty port `wait_port_ready` spends its full slow-establish budget
            // (LINK_WAIT -> COMRESET -> LINK_WAIT) before returning false. That budget exists to catch a
            // *disk* whose PHY is slow to come up (warm reboot / chaos soak); an empty port has no
            // device to wait for. That budget is time now and the same on every machine, about 0.6 s a
            // port (`LINK_WAIT`, `COMRESET_HOLD`, `LINK_WAIT`), so an HBA implementing 6 ports (PI=0x3f)
            // would spend about 3 s on 5 empty ones before `fs` could mount. Breaking here keeps the full
            // slow-establish robustness for the disk's own port and skips the rest.
            break;
        }
    }

    let port = match disk_port {
        Some(p) => p,
        None => {
            ctx.log("block-driver: AHCI - no SATA disk found; serving I/O errors so fs degrades loudly (not a hang)");
            serve_no_disk(ctx);
        }
    };

    let arena = match godspeed::driver::arena(ctx) {
        Some(d) => d,
        None => {
            ctx.log("block-driver: AHCI - no DMA arena granted; serving I/O errors so fs degrades loudly (not a hang)");
            serve_no_disk(ctx);
        }
    };
    arena.zero();
    // The parts, in order (the alignments are AHCI's, of the physical address). One that does not fit
    // is said with its name, and the driver serves the no-disk answers rather than a half-laid arena.
    let mut parts = arena.layout();
    let laid @ [cmd_list, rx_fis, cmd_tbl, data] = match take_parts(&mut parts) {
        Ok(p) => p,
        Err(e) => {
            ctx.log_fmt(format_args!("block-driver: AHCI - {}; serving I/O errors so fs degrades loudly (not a hang)", e));
            serve_no_disk(ctx);
        }
    };
    ctx.log_fmt(format_args!(
        "block-driver: AHCI arena laid out - command list at {:#x}, received FIS at {:#x}, command table at {:#x}, data at {:#x} ({} of {} bytes)",
        cmd_list.offset(), rx_fis.offset(), cmd_tbl.offset(), data.offset(), parts.used(), parts.len()));
    let first = Ahci::new(hba, port, laid, true);
    first.introduce(ctx);
    // A CD or DVD drive on another port, with memory of its own (`optical.rs`). Not having one is the usual case and not said.
    let optical = crate::optical::find(hba, pi).and_then(|p| {
        let parts = (|| Ok::<_, godspeed::driver::arena::NoRoom>([
            parts.take("disc command list", CMD_LIST_LEN, 1024)?,
            parts.take("disc received FIS", RX_FIS_LEN, 256)?,
            parts.take("disc command table", CMD_TBL_LEN, 128)?,
            parts.take("disc data", crate::optical::DATA_LEN, 4096)?,
        ]))();
        match parts {
            Ok(parts) => {
                ctx.log_fmt(format_args!("block-driver: AHCI port {}: a CD or DVD drive, asked when somebody asks", p));
                Some(crate::optical::Optical::new(ctx, hba, p, parts))
            }
            Err(e) => { ctx.log_fmt(format_args!("block-driver: AHCI port {}: a CD or DVD drive, and {}; not used", p, e)); None }
        }
    });

    // Boot self-test: read sector 0 (proves the AHCI read/DMA path on this disk -
    // the key thing to confirm on real hardware). Non-destructive; write is proven
    // by the fs file round-trip (and by `drives flash` later on hardware).
    let mut s0 = [0u8; 512];
    match first.read_block(ctx, 0, &mut s0) {
        Ok(()) => ctx.log_fmt(format_args!(
            "block-driver: AHCI read self-test OK - sector 0 [{:02x} {:02x} {:02x} {:02x} ...]",
            s0[0], s0[1], s0[2], s0[3]
        )),
        Err(e) => ctx.log_fmt(format_args!("block-driver: AHCI read self-test FAILED: {}", e)),
    }

    // Path C (Phase 4): no self-registration - the kernel name-directory records "block-driver"
    // at spawn (refreshed on restart), so `fs` reacquires us by name via the directory (§14.3).

    // Serve block read/write requests from `fs` over IPC (READ/WRITE DMA EXT).
    ctx.log("block-driver: AHCI serving block I/O");

    // THIS DRIVER'S HALF OF A ROUND TRIP, so the other half can be attributed by subtraction.
    //
    // `fs` measures a whole block round trip and sees about a second per trip on this machine, for a
    // single 512-byte read. That second is either spent HERE - the AHCI command, this driver's own
    // work - or in the kernel and scheduler getting the request here and the reply back. Those are
    // different bugs with opposite fixes, and no amount of reading the code has settled which it is:
    // both sides block properly, both wake paths are intact, and both services sit on core 1.
    //
    // So measure the half that can be measured alone. Cycles from dequeuing a request to sending its
    // reply covers everything this driver does, device included. If that is milliseconds while `fs`
    // sees a second, this driver is innocent and the time is in the kernel path. If it IS the second,
    // the device or the command loop is, and the search moves in here.
    //
    // BOUNDED and QUIET (§26.6, §26.7): the threshold is 5 ms, which no healthy SATA command
    // approaches, so a healthy system prints nothing at all. Beyond that it prints the first few and
    // then every 64th, because the point is to learn the magnitude, not to narrate every request -
    // and a driver that logs per-request under load becomes its own bottleneck. The counter is loop
    // state, owned here, not a module static (Invariant 9).
    let slow_threshold = crate::ms_ticks(ctx, 5);
    let mut slow_seen: u64 = 0;
    // LOOP STATE, OWNED HERE, exactly as `slow_seen` above and for the same reason (Invariant 9).
    // This is the loop that actually serves `fs`; the injector was first wired into the no-disk path
    // in `main.rs` and fired zero times, which the gate caught by asserting the faults HAPPENED
    // before asserting anything about them.
    let mut chaos = crate::Chaos::new();
    let mut disks = [const { None }; DISKS];
    disks[0] = Some(first);
    loop {
        let msg = gs::ipc::recv(ctx);
        let reply = match gs::ipc::take_sent_cap(ctx) {
            Some(c) => c,
            None => continue,
        };
        // Split the correlation tag off here, once - see `crate::Reply`.
        let p = msg.payload_bytes();
        let (tag, body) = match p.split_first() {
            Some((t, rest)) => (*t, rest),
            None => (0, &p[..0]),
        };
        let op = body.first().copied().unwrap_or(0);
        let t_serve = gs::driver::wait::Since::now(ctx);
        let to = crate::Reply { cap: reply, tag, fault: chaos.fault(ctx) };
        match op {
            crate::OP_DISC | crate::OP_DISC_READ => crate::optical::serve(ctx, optical.as_ref(), body, to),
            crate::OP_DISK => {
                let n = disk_of(body);
                if n == 0 { find_others(ctx, hba, pi, &mut disks, &mut parts); }
                let d = disks.get(n).and_then(Option::as_ref);
                if let Some(d) = d { d.look_again(ctx); }
                let (kind, said, sectors) = d.map_or((0, None, 0), |d| (crate::DISK_SATA | if d.plugged() { 0 } else { crate::DISK_GONE }, Some(d.said.get()), d.sectors.get()));
                crate::answer_disk(ctx, kind, said.map_or(0, |s| s.turns), sectors, said.as_ref().map_or(&[], |s| &s.model[..]), to);
            }
            crate::OP_USE => {
                let there = disks.get(disk_of(body)).is_some_and(Option::is_some);
                let beside = body.get(2) == Some(&1);
                for (i, d) in disks.iter().enumerate().filter(|_| there) {
                    if let Some(d) = d { if i == disk_of(body) { d.used.set(Used::Yes) } else if !beside { d.used.set(Used::No) } }
                }
                to.send(ctx, &[if there { crate::STATUS_OK } else { crate::STATUS_ERR }]);
            }
            _ => match disks.get(disk_of(body)).and_then(Option::as_ref) {
                // Another one may have been put in its place. `fs` was told the error, asks what is there (`OP_DISK`), and looks for the mark again.
                Some(d) if !d.same() || d.used.get() == Used::Changed => to.send(ctx, &[crate::STATUS_ERR]),
                Some(d) if for_used(body) && d.used.get() == Used::Yes => d.serve(ctx, body, to),
                _ if for_used(body) => to.send(ctx, &[crate::STATUS_UNNAMED]),
                // The others are only read. Held here too, so that no mistake of a caller's can write to a disk that is not in use.
                Some(d) if matches!(body.first(), Some(&(crate::OP_READ_BLOCK | crate::OP_READ_BLOCKS | crate::OP_CAPACITY))) => d.serve(ctx, body, to),
                _ => to.send(ctx, &[crate::STATUS_ERR]),
            },
        }
        let spent = t_serve.elapsed_ticks(ctx);
        if slow_threshold > 0 && spent >= slow_threshold {
            slow_seen += 1;
            if slow_seen <= 3 || slow_seen % 64 == 0 {
                ctx.log_fmt(format_args!(
                    "block-driver: op {} spent {} us in the driver (slow #{})",
                    op, spent.saturating_mul(1_000_000) / crate::ms_ticks(ctx, 1_000),
                    slow_seen));
            }
        }
        gs::cap::remove(ctx, reply);
    }
}
