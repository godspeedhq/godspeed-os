# Porting a driver: reading a C driver and writing ours

A Godspeed driver is a small userspace service. Most hardware it will drive already has a working driver
somewhere else, in Linux, a BSD, u-boot or a bare-metal library, and that driver is the best description
of the hardware there is. This guide is how we read one and write ours, shown on every driver in the tree.

The rule it applies is CLAUDE.md 26.14, "borrow the mechanism, never the model", and the short form of it
in `kernel/src/arch/README.md` ("Porting a driver: the method"). The library a driver is written with is
`gs::driver` (`docs/driver-library.md`). This guide sits between them: what to do, in order, and what each
step cost us when it was skipped.

## Contents

1. [The idea in one paragraph](#1-the-idea-in-one-paragraph)
2. [The method, step by step](#2-the-method-step-by-step)
3. [From their kernel to `gs::driver`](#3-from-their-kernel-to-gsdriver)
4. [A worked example: restarting the RTL8168](#4-a-worked-example-restarting-the-rtl8168)
5. [Every driver in the tree](#5-every-driver-in-the-tree)
6. [Testing it, and shipping it](#6-testing-it-and-shipping-it)

## 1. The idea in one paragraph

The C driver tells us what the silicon wants; we implement that want as a small capability service, and
we throw away everything about how that driver talks to its own kernel. Register offsets, field layouts,
the order writes go in, magic values, delays, errata and error handling are facts about the device, and
they cross over unchanged. Where state lives, who owns it, how memory is allocated and what happens on
failure are that system's answers to that system's constraints, and ours are decided by the constitution.
The test, asked of every line you read: **is this a property of the device, or a property of their
design?**

Reimplement, never translate. A comment cites the reference's BEHAVIOUR and names its function; it never
pastes its code. This is also what decides a driver's licence. Most driver services are Apache-2.0, but
`dwc2`, `wifi-driver` and `wifi-usb` contain material derived from GPL-licensed Linux or vendor drivers,
so they stay GPL-2.0-only until each piece is reimplemented or cleared (`docs/licensing.md`). A driver
written by this guide does not inherit its reference's licence; one that copies from it does.

## 2. The method, step by step

### Step 1: find the right reference, and more than one

Prefer the simplest driver that works on your part for the SEQUENCE, and use Linux for completeness and
quirks. A polled bare-metal or bootloader driver is closer to our model than an interrupt-driven one
entangled in a kernel's subsystems.

- `dwc2` (the Pi 2's USB) reads Circle for the Pi 2 init order, Linux's `drivers/usb/dwc2` for the FIFO
  layout and the channel halt, and u-boot for one host-init step (`services/dwc2/src/core.rs`).
- `nic-driver`'s dwmac path (the VisionFive) reads Linux's `stmmac` for the register map, and
  `dwc_eth_qos.c`, "the driver that brings this exact IP up on this exact board", for the ring tail
  (`services/nic-driver/src/dwmac_ring.rs`).
- `wifi-driver` on the Pi 4 reads Linux's `brcmfmac`, the vendor's own `cyw43-driver` for the clock word
  and the core reset, and OpenBSD's `bwfm` for the bus bring-up, because Linux's `sdio.c` "truncates on
  every fetch" (`services/wifi-driver/src/bus.rs`).
- A spec counts as a reference when it is the best one. `block-driver`'s AHCI path cites the AHCI 1.3.1
  specification and no driver at all (`services/block-driver/src/ahci.rs`); `audio-driver` cites the HD
  Audio 1.0a spec for the controller and Linux's `patch_realtek.c` for the codecs.

When two references disagree, say which one you followed and why. `wifi-usb` follows `rtl8xxxu` for the
power-on and `rtlwifi` for the key table, because `rtl8xxxu`'s layout lost group frames on a real access
point (`backlog/fixed/79-the-dongle-sometimes-joins-and-decrypts-nothing.md`).

### Step 2: read it before the first hardware attempt, headers included

The cheapest moment to read the reference is before the first boot, not after the third failure.
Register field ORDER and WIDTH are exactly the facts that are cheap to read and impossible to derive, and
a wrong one produces a driver that looks correct at every checkpoint.

Read the headers in the same pass as the source: the source shows the sequence, the header pins the bits.

- **The Pi 2 keyboard behind the hub.** The split-transaction register `HCSPLT` had the hub address and
  the hub port swapped. Circle's `dwhci.h` plainly declares the port in bits 6:0 and the hub address in
  13:7. Several boots went to ruling out other causes first (`backlog/fixed/98`, section 0). Ours is now
  `hcsplt` in `services/dwc2/src/chan.rs`:

  ```rust
  pub fn hcsplt(hub_addr: u8, hub_port: u8) -> u32 {
      if hub_port == 0 {
          return 0;
      }
      (hub_port as u32 & 0x7F) | ((hub_addr as u32 & 0x7F) << 7) | (0b11 << 14) | (1 << 31)
  }
  ```

- **The T630's keyboard on an odd hub port.** `ehci` shifted the queue head's port number by 22 where
  Linux's `ehci.h` masks `QH_HUBPORT` at bit 23, so every odd port read one low
  (`backlog/fixed/80`, item D1; the comment in `control` in `services/ehci/src/main.rs`).

### Step 3: copy the value the reference writes; never assemble one from bit names

Which bits go together is itself a hardware fact. A value built from names that "look sufficient" is a
guess.

The Pi 4 radio is the case that made this a rule. Its clock-request register wants
`FORCE_HW_CLKREQ_OFF | ALP_AVAIL_REQ | FORCE_ALP`, which is `0x29`, on the SDIO transport. The driver
wrote `0x28`: the SPI transport's value plus one bit, which is neither. Six boots went by, and five wrong
explanations were ruled out, before one read of the vendor driver found it (`docs/wifi.md`, section 20,
"What was actually wrong: one bit"). The constant is `clk::INIT` in
`services/wifi-driver/src/backplane.rs`, and its comment quotes the reference's value beside the names so
a reader can check one against the other.

Where the reference writes a literal, keep the literal. `wifi-usb`'s `power_on` writes `0x0812` to
`APS_FSMCO` "(both drivers write this literal)". Where it has a table, keep a table: `armcr4::rambase` in
`services/wifi-driver/src/armcr4.rs` is the TCM base per chip, as `brcmf_chip_tcm_rambase` has it, not a
formula. A large table can be generated from the reference by a script, as
`services/wifi-usb/src/rtl_tables.rs` is from `rtl8xxxu`, recording the hashes of the files it read. That
is exact, and it is the reference's text: the file carries `rtl8xxxu`'s licence, GPL-2.0-only, and so
does the driver that compiles it (section 1).

### Step 4: check how the reference USES a constant, and which device it describes

An offset copied from a header is only half the fact; the other half is what the code adds to it.

- `genet` wrote the MDIO command register at `0x614`. Linux's `bcmgenet_umac_writel()` adds the UMAC
  block's own offset, so the register is at `0x800 + 0x614`. The wrong address answered every read with a
  clean `0x0` and no error, a well-formed answer from a register that is not the MDIO controller
  (`UMAC_MDIO_CMD` in `services/nic-driver/src/genet.rs`).
- Check that the value describes YOUR device. `docs/arm32-usb-userspace.md` records a value taken from the
  wrong USB device on the Pi 2 board; a reference driver often covers several parts and several boards.
- Board values come from the board's device tree, not the reference's defaults. The dwmac path takes its
  burst length, bus mode, threshold mode and PHY delays from the VisionFive's device tree and quotes the
  property at each constant. "Eight was a guess dressed as caution" is what its old burst length says
  about itself (`services/nic-driver/src/dwmac_ring.rs`).

### Step 5: keep the silicon's order, and hand over last

Order is a hardware fact. Write a reference's sequence in its order, and when ours differs, find out why.

- A reference's order can also be wrong for us. r8169's `rtl_hw_start` switches the RTL8168 on FIRST and
  programs receive AFTER, and ours copied that. On the Wyse the chip then lost most of the first packets after
  a boot (`backlog/fixed/173`). Ours now programs receive first, and why r8169 gets away with it is not known.
  When a borrowed order is changed, write down what was measured (section 4).
- `dwc2` programs a channel as `HCTSIZ`, `HCSPLT`, then `HCCHAR` last, because `HCCHAR` carries the enable
  bit, which is Linux's order (`program_ping` in `services/dwc2/src/chan.rs`).
- Every ring hands ownership over last: the descriptor's address and length first, then its OWN bit, the
  producer index or the tail pointer. `genet` and the dwmac path both say so where they do it.

### Step 6: bound every wait by time, and take the reference's budget or a longer one

A reference polls a bit N times M microseconds apart; that is a duration, and ours is a
`gs::driver::wait` budget of at least that long. A count of loop iterations is not a duration: the RTL8168
reset was bounded by 300,000 yields, which on the T630 meant more than twelve seconds (`RESET_WAIT` in
`services/nic-driver/src/main.rs`, which now allows ten times r8169's 10 ms). The dwmac's DMA reset failed
its first hardware boot on a bound of 200 yields and now has Linux's full second (`RESET_US`).

A pause that waits for nothing observable is a hold, `gs::driver::delay::hold`, never a spin.

### Step 7: read back what you wrote, and mask what is status

Read every register you write back, and log what came back. The Wyse's converter amplifier has no mute
bit, which QEMU's model has; the read-back is what caught it (`docs/audio.md`). `genet` verifies its DMA
base by writing and reading it back (`verify_dma_base`).

Mask a read-back to the bits the host writes. The Pi 4 radio's clock register read back `0x68` after
`0x28` was written, and the driver called the write failed: `0x40` was the chip saying the clock was
available. The mask is `clk::REQUEST_BITS` (`docs/wifi.md`, section 18).

### Step 8: write down every deliberate difference, where it is made

Doing something differently from the reference is normal. Doing it silently is how a port acquires bugs
nobody can explain. Each of these says, at the line, what the reference does, what we do and why, and
names CLAUDE.md 26.14:

- The RTL8168 transmits through ONE descriptor rather than a ring, because the frame path is strictly one
  at a time and a ring only let the chip's transmit head fall out of step (`realtek_serve`).
- The dwmac path does not set the bus's low-power-idle bit although the device tree asks for it: that is a
  power policy, not a property of the bus (`_DMA_AXI_EN_LPI`, `services/nic-driver/src/dwmac_ring.rs`).
- `pwm-audio` uses Circle's DMA transfer word "less INTEN", because the DMA engine's interrupt lines are
  shared between channels and routing one would hand over the others' (`DMA_TI_BASE`).
- `genet` has no cache maintenance because its arena is mapped uncached; the kernel driver it replaced had
  one bad bug from getting that maintenance wrong (`services/nic-driver/src/genet.rs`).
- `wifi-driver` uploads the Pi 4 radio's firmware on the slow clock, where Linux asks for the fast one
  first, because on this chip the fast clock is never granted while the CPU is halted: measured, every
  load (`upload::run`).

### Step 9: read the source, not a summary of it, and not a memory of it

A paraphrase of a reference is not the reference.

- The Pi 4 radio's first frame-batch reader followed a summary of `brcmf_sdio_rxglom` that assumed
  something the code never did (`docs/wifi.md`: "The references never made that assumption; the summary
  did").
- `wifi-usb`'s design once said a step could be skipped "since `rtlwifi` does not set them before the
  download either". That "was asserted, not read, and it is false" (`docs/wifi-usb.md`, R2). It was caught
  before it reached a board.
- `dwc2`'s network adapter sets a bulk-in delay that is not Linux's value; the reasoning for it "was
  recorded, the reference was not read" (`SMSC_BULK_IN_DLY` in `services/dwc2/src/net.rs`).

"The reference does not do X" is a claim about code. Make it after reading the code.

### Step 10: QEMU is not silicon

QEMU proves the logic. It does not prove the hardware facts, and some of the costliest bugs passed in
QEMU every time:

- The dwc2 `HCSPLT` swap: QEMU's keyboard sits on hub port 1, where the hub address is also 1, so the
  swapped fields were equal (`backlog/fixed/98`).
- The SD card's `CMD55` was encoded as "no response". QEMU models no line conflict, so it never noticed;
  the card did (`CMD_APP_CMD` in `services/block-driver/src/sdhci.rs`).
- The AHCI port's stuck command bit is T630-only; QEMU's controller never raises it (`docs/ahci.md`).

So a driver is done when it works on the board, after QEMU (section 6).

## 3. From their kernel to `gs::driver`

What a C driver asks its kernel for, and where a Godspeed driver gets it. None of these needs a
capability to be handled by hand: the contract names the device, and the kernel resolves and grants it at
spawn.

| In a Linux driver | In a Godspeed driver |
|---|---|
| a PCI or platform match table, `probe` | the contract: `hw_pci_class`, `hw_pci_id` for one chip or a list of them, and `hw_pci_bar`, or `hw_device` for an SoC block |
| `ioremap`, `readl`, `writel` | `gs::driver::registers`: offsets within the granted window, never an address |
| `dma_alloc_coherent`, `kmalloc` for DMA | `gs::driver::arena`: one granted region laid out by name and alignment |
| `request_irq` and a handler | `gs::driver::irq`: the service waits on its interrupt and re-arms it |
| `readl_poll_timeout`, a retry loop | `gs::driver::wait::until` with a `Budget` |
| `msleep`, `udelay` | `gs::driver::delay::hold` |
| a USB class driver on `usbcore` | `gs::driver::bus`: the USB host serves its transfers |
| `kmalloc` for state, a global struct | fixed arrays and the service's own stack (CLAUDE.md 26.6.1) |
| a workqueue, a kernel thread | the service's own serve loop |
| `dev_err` | `ctx.log_fmt`, and a failure the caller can read |

A contract names its device by class or kind and asks for an arena by size. `audio-driver`'s, in full:

```toml
[capabilities]
# `hw_pci_bar` is an INDEX, not an address: HD Audio puts its registers in BAR0.
hw_pci_class = "040300"
hw_pci_bar = 0
# NO VECTOR NUMBER: the driver declares only that it needs an interrupt, and the kernel allocates one
# from its MSI pool at spawn (routing a vector is authority - see the same line in xhci's contract).
hw_pci_irq = true
# The arena: a SIZE, never an address. 68 KiB used, rounded up to 96: the command rings (CORB 1 KiB,
# RIRB 2 KiB), the buffer descriptor list, and a 64 KiB ring of sound - about a third of a second at
# 48 kHz stereo (docs/audio.md). Confined behind the IOMMU where there is one (CLAUDE.md 6.4): every DMA
# the controller makes is inside it, so nothing it does legitimately is refused.
hw_dma = "96KiB"
ipc_send    = ["fs"]
ipc_receive = ["audio-driver"]
log_write   = true
```

An SoC block is named by kind instead: `pwm-audio` asks for `hw_device = "audio_pwm"`.

Three things the contract does NOT do for you, each raised by a stranger following this guide
(`docs/stranger-test.md`, runs 5 to 7):

- **`hw_pci_bar` must name a MEMORY BAR.** Registers are granted as a memory window; an I/O-port BAR is
  never granted. Many cards put I/O ports in BAR 0 and the same registers again in a memory BAR (QEMU's
  RTL8139 in BAR 1; the RTL8168 in BAR 2), and a reference driver that can use either will not say which
  one you want. `hw_pci_bar = "auto"` asks for the first memory BAR, which is what `nic-driver`'s contract
  does. Today a contract that names an I/O BAR is given NO registers and nothing says why:
  `gs::driver::registers` returns `None`, so check it and say so in your log.
- **A class alone does not say which device.** A driver for one ethernet chip that names only the class is given
  the first ethernet controller on the bus, whichever chip it is: GDCS's machine always has an e1000, and an RTL8139
  driver run there was handed it and wrote its registers into it (`docs/stranger-test.md`, run 6). A driver for one
  chip names the chip: `hw_pci_id = "10ec:8139"`, vendor and device, beside `hw_pci_class`. It is then started on that
  device or not at all. A driver for a standard interface (xHCI, HD Audio) names only the class and drives any of it.
  One that drives several chips alike names each, `hw_pci_id = ["8086:10ea", "8086:10eb"]`, up to 16 on one line. It is given
  the first of them the machine has, and `gs::driver::device::pci_id` says which. `hw_usb` takes a list the same way.
- **It is not where bus mastering is turned on.** A driver cannot write PCI configuration space. The
  kernel enables the device's bus mastering and memory decoding when it starts a driver it grants DMA (on
  x86 the boot log says `bus-master + memory-space ENABLED for DMA driver spawn`).

The API itself is the source of `stdlib/rust/src/driver/`, one module per row of the table above, each
documented where it is defined; `docs/driver-library.md` is how it came to be.

What does NOT cross: their locking, their power management framework,
their sysfs and debugfs, their reference counting, and their retry policies, which are judgements and
are ours to make.

## 4. A worked example: restarting the RTL8168

The T630's network chip, driven by `nic-driver` (`realtek_main` and `realtek_serve` in
`services/nic-driver/src/main.rs`). It shows most of section 2 in about thirty lines.

**The failure.** After a chaos storm killed `nic-driver` mid-transfer, the respawned driver logged
`reset OK link UP` and then timed out every transmit, while receive missed 1029 frames. DHCP got no offer
for five minutes, and only a reboot brought the network back (`backlog/fixed/19`).

**What the reference knew.** Two things the driver did not do:

1. A respawned driver does not meet an idle chip. Killing the old driver stops new DMA, but the chip still
   has receive and transmit enabled and descriptors in flight. Writing the reset bit into that asks the
   chip to reset underneath its own work. So stop it first: mask interrupts, turn receive and transmit
   off, let a burst retire, clear what latched, and only then reset (steps 5 and 6).
2. r8169's `rtl_hw_start` writes the C+ command and maximum transmit size registers on every start rather
   than trusting a reset's defaults (step 3). It also enables the engine before programming receive and
   transmit, which was copied in the same change; which of the changes cured the fault was not separated.

**What we wrote.** The take-down, before the reset:

```rust
mmio.write16(RTL_IMR, 0x0000);              // no interrupts while we take the chip down
mmio.write8(R_CR, 0x00);                    // Rx and Tx OFF - stop the engine before resetting it
delay::hold(&ctx, Budget::ms(RTL_QUIESCE_MS));
mmio.write16(RTL_ISR, 0xFFFF);              // drop anything latched by the work we just stopped
mmio.write8(R_CR, CR_RST);
let reset_ok = wait::until(&ctx, RESET_WAIT, || mmio.read8(R_CR) & CR_RST == 0).is_ok();
```

And the start. Receive was programmed after the enable here, as r8169 does it, until `backlog/fixed/173`:

```rust
mmio.write16(RTL_CPCR, RTL_CPCR_VALUE);
mmio.write8(RTL_MTPS, RTL_MTPS_VALUE);
mmio.write8(RTL_9346CR, 0x00);              // lock the config registers before starting the engine
// ORDER, AND IT IS NOT ARBITRARY. The receive configuration goes in BEFORE the receiver is switched on: [...]
mmio.write32(RTL_RCR, rtl_rcr_for(tcr));
mmio.write8(RTL_CR, RTL_CR_RE | RTL_CR_TE); // enable receiver + transmitter
mmio.write32(RTL_TCR, RTL_TCR_VALUE);
```

**What stayed ours.** The single transmit descriptor; polling with interrupts masked, and restarting the
receiver when the chip stops it; promiscuous receive, so a reply arrives whatever address `net-stack`
used; a reset budget ten times r8169's. Each is written down where it is made.

**What it bought.** On the T630, 5 transmit timeouts and 15 "no offer" lines before, none after
(`backlog/fixed/19`).

## 5. Every driver in the tree

Each entry: the device and boards, the references read, a few facts that crossed (with where they live),
where we differ, and what a fact cost to learn. The design notes linked from each go deeper.

### `nic-driver`: four network chips

One service, four chips, chosen by the board the kernel reports rather than by ISA
(`backlog/fixed/21`). Design note: `docs/networking.md`.

**Realtek RTL8168** (the T630, the Wyse 5070). `services/nic-driver/src/main.rs`. Reference: Linux r8169.
Section 4 is this chip. Also from r8169: a received frame is taken only when its error summary is clear and
it is both the first and last segment (`rtl_rx_sound`, r8169's `RxRES`). There is no QEMU model, so
everything here was learned on hardware.

**Intel 82540EM, "e1000"** (QEMU on x86 and RISC-V). Same file. It cites no reference, and its facts were
found by measurement. The costliest: the receive ring's length in bytes must be a multiple of 128. At 64
bytes the chip "simply never used the ring", and four theories about the receiving side were all
downstream of a ring the device had rejected (`RX_RING_BYTES`). A stale status bit in an arena that was
not zeroed gave one frame per driver lifetime. The receiver is enabled once and left on; switching it off
and on around each send was "only this driver's habit".

**Broadcom GENET v5** (the Pi 4). `services/nic-driver/src/genet.rs`, ported out of the kernel. Reference:
Linux `drivers/net/ethernet/broadcom/genet/`, `unimac.h`, and `bcm54xx_config_clock_delay` for the PHY.
Facts: the part powers up with a software reset bit set in `SYS_RBUF_FLUSH_CTRL` that discards every
command write until cleared (Linux's `reset_umac`; `release_sw_reset`, "That combination cost several
boots"); the MDIO offset of step 4; the DMA ring registers sit past the descriptors (`DMA_RINGS_SIZE`;
leaving it out meant "four rounds of diagnostics reported it running" while the engine was never on).
Differs: no cache maintenance (step 8); a station address adopted from what the firmware left, since the
firmware mailbox is deliberately not granted (`station_address`); hardware filters instead of promiscuous
receive (`set_rx_filter`).

**Synopsys DesignWare MAC "dwmac"** (the VisionFive 2). `services/nic-driver/src/dwmac.rs`,
`dwmac_ring.rs`. References: Linux `stmmac`, `dwc_eth_qos.c`, Linux `motorcomm.c` for the YT8531 PHY, and
the board's device tree. Facts: the MDIO sequence and field masks from `stmmac_mdio_access` (`mdio_read`);
the receive tail pointer is inclusive, the address of the last descriptor (`eqos_get_desc`), and writing
it one past the end made "a sixteen-deep ring behave as a one-deep one"; the PHY's receive delay has a
fine and a coarse field, and leaving the coarse bit on asked for 3400 ps where 1500 was meant
(`configure_phy_delays`). Differs: no low-power idle (step 8); a fixed MDIO clock divider rather than one
derived from a guessed rate; a locally administered MAC, recorded as not globally unique (`LOCAL_MAC`).

### `xhci`: the USB 3 host

The Pi 4 (VIA VL805), the VisionFive 2, the Wyse, the T630 and QEMU. `services/xhci/src/main.rs`,
`radio.rs`, `msc.rs`. Design notes: `docs/xhci-topology.md`, `docs/xhci-split.md`, `docs/usb-hub.md`.
References: the xHCI specification, Linux's xHCI quirks and USB hub code, and the kernel driver it
replaced. Facts: after a controller reset, touch nothing but the status register until "controller not
ready" clears (xHCI 5.4.1); reading the command register early "WEDGED THE PCI BUS" on the Wyse. The
scratchpad count is split across two fields, high bits first (xHCI 1.1 Table 5-11); decoded backwards,
the VL805 asked for 992 buffers where it wanted 31 (`max_scratch`). The event-handler-busy bit is
cleared on every pass, as Linux's handler does, or the interrupt fires once and never again. The VL805
reads past the end of a ring (Linux's `XHCI_TRB_OVERFETCH`, `XHCI_AVOID_DQ_ON_LINK`). A USB 3 hub is
recognised by its device protocol and needs a Set Hub Depth request (Linux's `hub_is_superspeed`,
`hub_activate`). Differs: on a hub that will not recover, every port's power is cut where Linux cuts one,
because what drops with it has a recovery; a radio whose control endpoint cannot be repaired is contained
to its port (`backlog/fixed/83`).

### `ehci`: the USB 2 host

The T630's back sockets, and QEMU. `services/ehci/src/main.rs`; the firmware handoff is in the kernel
(`ehci_bios_handoff`, `kernel/src/arch/x86_64/pci.rs`). References: the EHCI 1.0 specification and Linux's
`ehci.h`. Facts: the queue head's endpoint capabilities layout (step 2); the async list address may change
only while the async schedule is off, followed by the doorbell (`control`); a port reset is held at least
50 ms (`reset_root_port`). Differs: the handoff silences the firmware's SMIs BEFORE claiming ownership,
the reverse of the usual order, because the ownership write raises an SMI that hung a single-core machine
(`backlog/fixed/11`, after four wrong theories). Control transfers are retried in software, because this
controller, unlike xHCI with its error count of 3, does not retry them itself (`control_retry`).

### `dwc2`: the Pi 2's USB

`services/dwc2/src/` (`core.rs`, `chan.rs`, `hub.rs`, `net.rs` for the board's SMSC network adapter).
References: Circle, Linux `drivers/usb/dwc2`, u-boot, Linux's USB hub code, Linux and u-boot `smsc95xx`.
Facts: the `HCSPLT` layout (step 2); the channel write order (step 5); a channel is aborted by writing
enable and disable together, and clearing enable alone leaked a request-queue entry until transmit "worked
584 times, then degraded, then stopped forever" (`halt`); the BCM2835 FIFO sizes and burst length are
Linux's values for this part (`reset_and_host_mode`, `GAHBCFG_HBSTLEN_BCM`); a transfer error re-runs the
STAGE, as Linux does (`STAGE_XACTERR_TRIES`). Differs: one channel per known stream instead of a free list
(`CH_BULK`), since there are three streams and a pool would be speculative; split transfers are sequenced
one packet at a time. Design notes: `docs/arm32-usb-userspace.md`, `docs/arm32-status.md`.

### `wifi-driver`: the SDIO radios

Design notes: `docs/wifi.md`, `docs/wifi-aic8800.md`.

**Broadcom CYW43455** (the Pi 4). `services/wifi-driver/src/` (`backplane.rs`, `bus.rs`, `aicore.rs`,
`armcr4.rs`, `upload.rs`, `host.rs`). References: Linux `brcmfmac`, Infineon's `cyw43-driver`, OpenBSD
`bwfm`, Linux's MMC core and `sdhci-iproc`, u-boot's SDHCI. Facts: the clock word (step 3) and its masked
read-back (step 7); firmware is chosen by chip id and a revision mask, not by the SDIO device code; the
radio's ARM core is reset HALTED, not disabled, because a core held in reset does not answer accesses to
its own memory (`brcmf_chip_disable_arm`; `aicore::reset`); the reset vector is the image's first four
bytes, which came from `bwfm` after Linux's source truncated three times; function block sizes are set
before the function is enabled (`set_block_size`, `lib/wifi/src/sdio.rs`: "A step this driver never
performed, and the reference performs first"). Differs: firmware uploaded on the slow clock (step 8); a
respawn adopts a running firmware rather than reloading it, and recovers a stopped one by power-cycling
the radio, as `brcmf_sdio_bus_reset` does (`backlog/fixed/69`). Its record: "Every fix that worked came
from a quoted source" (`docs/wifi.md`).

**AICSemi AIC8800D80** (the VisionFive 2 Lite). `services/wifi-driver/src/aic.rs`, `aic_station.rs`,
`dwmmc.rs`. References: the vendor driver at a pinned commit, Linux `dw_mmc`. Facts: the function setup
and wake handshake (`aic::setup`, `aic::wake`, from `aicwf_sdiov3_func_init` and `aicwf_sdio_wakeup`); the
host's FIFO depth comes from the device tree, because the register the driver had itself written read
128, 64 and 32 across three resets, exactly as Linux's `dw_mci_probe` warns (`FIFO_DEPTH_WORDS`).
Differs: polled where the vendor driver is interrupt-driven, since this host takes no interrupts;
transmit power 20 dBm where the vendor's table says 30, because Linux's regulatory code lowers it and
this driver has none (`CHAN_TX_POWER_DBM`); it stops at a failed confirmation where the vendor's sender
carries on. An open question is recorded rather than guessed: the vendor source never lowers the bus
clock for the upload, but StarFive's build does (`docs/wifi-aic8800.md`, section 5).

### `wifi-usb`: the RTL8188CUS dongle

Behind any USB host on any board. `services/wifi-usb/src/` (`rtl8188.rs`, `rtl_tables.rs`, `rtl_tx.rs`).
This service holds no hardware; its host carries its transfers (`gs::driver::bus`). Design note:
`docs/wifi-usb.md`. References: Linux `rtl8xxxu`, with Realtek's `rtlwifi` beside it where they disagree.
Facts: registers are reached by vendor control request `0x05` (`VENDOR_REQ`); the power-on sequence and
its literals (`power_on`, from `rtl8192cu_power_on`); the firmware download and start
(`download_firmware`); the transmit queues are set up BEFORE the download (step 9); the init tables,
generated (step 3). Differs: the key table and `SECURITY_CFG` follow `rtlwifi` (step 1); EAPOL frames go
at a fixed low rate rather than the firmware's rate mask (`rtl_tx.rs`); firmware blocks are sent exactly
once, as Linux sends them, because a host that re-sent a block on a failed status stage stopped the
checksum ever being reported.

### `block-driver`: storage

Design notes: `docs/ahci.md`, `docs/persistence.md`.

**AHCI** (the PCs). `services/block-driver/src/ahci.rs`. Reference: the AHCI 1.3.1 specification only.
Facts: the command list, received-FIS area and command table each need their own physical alignment (4.2);
the engine is given 500 ms to stop (10.1.2, `ENGINE_STOP_WAIT`); a link reset holds `DET` for at least
1 ms with the FIS receiver kept on, or the drive's first answer is dropped (`port_comreset`,
`COMRESET_HOLD`). The lessons came from hardware soaks, not a reference: a port left busy by a driver
killed mid-command, and a stuck command bit QEMU never raises (`recover_port`). Differs: not confined by
the IOMMU, because the controller keeps a stale DMA pointer from the firmware (CLAUDE.md 6.4); flushes
only at the journal's barriers.

**SD card on the Pi 2** (`services/block-driver/src/sdhci.rs`, NOT COMPILED). References: a bare-metal
Raspberry Pi tutorial's `sd.c`, the BCM2835 peripherals datasheet, the SDHCI and SD specifications, Linux
`sdhci-iproc`. It is kept for its lessons: `CMD55` must be encoded as answering (step 10); the card clock
divider must be computed from the platform's base clock, because a divider measured on one board ran the
"400 kHz" identification clock at 961 kHz on another (`divider_for`); the controller loses two writes to
one register close together, which Linux's `sdhci-iproc` spaces out (`set_clock`). It is withdrawn because
using the boot card as storage destroyed two cards (`services/block-driver/src/main.rs`).

**USB storage** (`usbdisk.rs`, `xhciblk.rs`) drives no hardware; its host service speaks the USB storage
protocol.

### `audio-driver`: Intel HD Audio

The Wyse (Realtek ALC225), the T630 (ALC255) and QEMU. `services/audio-driver/src/main.rs`. Design note:
`docs/audio.md`. References: the HD Audio 1.0a specification, Linux's HDA controller and Realtek codec
code, QEMU's model. Facts: the response ring's interrupt count must be set even though interrupts are
polled, or the controller stops after one command (`RIRB_RINTCTL`: "It is not optional in practice,
whatever its name suggests"); the reset holds (`reset`); per-codec vendor coefficients as Linux sets them
at probe (`PLAYABLE`); the ALC255's headphone power-up from Linux's `alc256_init`, which with Linux's
headphone pin value made the silent T630 play. Differs: every budget is longer than Linux's, the
headphone waits are always taken, and configuration space is never written.

### `pwm-audio`: the Pis' headphone jack

The Pi 2 and the Pi 4. `services/pwm-audio/src/main.rs`. References: Circle's PWM sound classes, the
BCM2835 and BCM2711 datasheets. Facts: the PWM's DMA enable word and thresholds (`PWM_DMAC_RUN`); the DMA
transfer word (`DMA_TI_BASE`); 32-byte control blocks (`CB_BYTES`); the DMA engine sees RAM through a bus
alias and, on the Pi 4, only its first gigabyte (`DMA_REACH`); a 2 ms settle after each PWM change, as
Circle waits (`PWM_SETTLE`). Differs: no interrupt (step 8); the ring never stops, playing mid-scale
silence when idle so there is no click; the pin routing and PWM clock are set by the kernel as part of
the grant. Its own addition: before the ring is looped, one period is played through a terminating block
to prove the engine is paced, because QEMU's model ran the whole transfer inside the write that started
it and froze the machine (`start`).

### `console` and `hw-enumerator`

Neither is a port of a reference driver. `console` draws on a framebuffer the kernel grants
(`hw_device = "framebuffer"`), and its hardware facts are its own measurements: reading back an uncached
framebuffer cost about 130 ms per scrolled line on the T630, so it repaints from its own copy
(`SLOW_PAINT_FLOOR_US`). `hw-enumerator` reads PCI configuration space by the PCI specification (`scan`,
`slots_on`); its lesson was a device whose function 0 is hidden, found by diffing its list against the
kernel's.

### The libraries beside them

`lib/usb` decodes the boot keyboard report for all three USB hosts and touches no hardware. `lib/wifi`
holds the SDIO layer both SDIO radios share (`lib/wifi/src/sdio.rs`, from Linux's MMC core) and the
802.11 code all three radios share. A fact that belongs to a device CLASS rather than one chip goes in a
library like these, never in `gs::driver` (`docs/driver-library.md`).

## 6. Testing it, and shipping it

**In QEMU first.** QEMU has models for the e1000, xHCI, EHCI, AHCI, HD Audio and the Pi 2's USB, and a
driver's logic is proved there before a board sees it.

**Then on the board, one change at a time.** A hardware run tests one change, so a failure names its
cause. Most of the lessons in section 5 were found this way, and most of them are things no model has.

**A driver from outside the tree** is a package: `godspeed new driver` makes one on `gs::driver`, its
contract asks for the device and the operator approves the grant at install (CLAUDE.md 14.1). The driver
conformance suite, [godspeed-gdcs](https://github.com/godspeedhq/godspeed-gdcs), checks a package and then
installs and runs it on a fresh machine, together with probes that try to reach what it was not granted.
Its examples are small drivers written the way this guide describes.
