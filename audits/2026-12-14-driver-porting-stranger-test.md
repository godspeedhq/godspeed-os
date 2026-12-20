# Evidence, 2026-12-14: the driver porting guide, tested by strangers in QEMU and GDCS

**What this is.** The console output behind `docs/stranger-test.md` runs 5 to 7, which test
`docs/driver-porting.md` (backlog/fixed/126) by having the least capable model available port a device the tree
does not drive. Every console line below is copied from the serial log by a script (ANSI escapes and carriage
returns removed, nothing else), never retyped. The full logs are not committed. The SHA-256 of each raw log is
given so a copy can be matched, and the runs can be repeated with the commands at the end.

## The task

The same brief, word for word, for every run:
- **The device:** the RTL8139 as QEMU provides it (`-device rtl8139`, PCI `10ec:8139`), which no driver in the tree drives.
- **What the driver must do:**
  1. reset it;
  2. log its MAC;
  3. send one broadcast frame of EtherType `0x88B5`, carrying `godspeed rtl8139 stranger` and padded to 60 bytes;
  4. log whether the chip reported the transmit complete, within a bounded time.
- **Who and how:**
  - The stranger is `haiku`, with a fresh context and no coaching.
  - It may read the guide and what it points to, `gs::driver`'s source, and two GPL reference drivers (Linux `8139too.c` and u-boot's `rtl8139.c`), which it is told not to copy.
  - It may not read `kernel/`, `services/supervisor/`, `sdk/` or `osdev/`.
  - It works with the `godspeed` CLI (`new driver`, `check`, `package --local`, the throwaway test key).
  - It cannot run anything. Someone else boots its package and reports.

## The tools

- **Commits.** The OS tree is at `feec0ae5` (feat/net-speed, with the guide merged), plus the guide's "three things" paragraph from run 6. The GDCS tree is at `ef36142`.
- **Tool versions.** `godspeed` 0.5.0. QEMU 11.1.91.
- **The harness.** It boots `build/os.img` with the package on a data disk, with `-cpu qemu64,+rdrand -smp 2 -m 512M -netdev user,id=n0 -device rtl8139,netdev=n0`. It dumps every frame the card sends to a pcap with `-object filter-dump`.
- **The operator's steps,** typed at `gsh>`:
  1. `godspeed config`
  2. `godspeed trust add godspeed ed25519:7721d361...396b3d`, answered `y`
  3. `godspeed install /rtl8139-0.1.0.gsp yes`
  4. `status`
- **GDCS:**
  - `gdcs check <gsp> --platform <file> --source <project>`, and `gdcs run`, on this tree's own `osdev image` (`build/os-usb.img`).
  - The platform file is made by `scripts/platform_file.py` at `feec0ae5`.
  - GDCS's machine always has an e1000 NIC, plus the devices the driver's `gdcs.toml` declares.

**The harness was checked first** on the CLI's own template driver, on `-device edu`:

```
tc-driver: device id 0x010000ed, alive true, 5! = 120 by interrupt, 64 bytes through DMA and back intact
```

## Run 5: without the guide (the tester's error)

The guide had been committed on another branch, and the tree the stranger was pointed at did not have it, so
this run is a control: what a stranger does WITHOUT the guide. It found `nic_vendor_device` and the `"auto"` BAR
by reading `gs::driver`'s source. It wrote no `gdcs.toml`.

Console, raw log SHA-256 `b3dbe47db5c341dffaf51b227319ef4382770c2afa8a406f8f5110c92e947314`:

```
hw-enumerator: 00:04.0 class 0x020000 vendor 0x10ec device 0x8139 bar0 0x0000c001 irq 11
supervisor: nic-driver stood down - the installed godspeed/rtl8139 drives its device until it is uninstalled
spawn[mmio]: 'godspeed/rtl8139' BAR 0xfebd2000 -> VA 0x100000000, 256 bytes, the BAR's own size
spawn[dma]: 'godspeed/rtl8139' arena phys 0x44a9000 -> VA 0x200000000 (4 KiB)
task: 'godspeed/rtl8139' spawned OK on core 1 (slot 12)
rtl8139: found 10ec:8139, the RTL8139
rtl8139: step 1 done - chip reset
rtl8139: step 2 done - MAC address 52:54:00:12:34:56
rtl8139: step 3 - frame of 60 bytes in the arena at 0x44a9000, dst ff:ff:ff:ff:ff:ff, ethertype 0x88b5
rtl8139: step 4 DONE - the chip reports the broadcast frame TRANSMITTED (tx status 0x0008a03c)
```

Pcap, SHA-256 `4b75320d88e37c4bff1f7e91b9ea34c5aec12bd0b9d46d1a0b49f565b66e4fc6`:

```
frame 1: 60 bytes  dst ff:ff:ff:ff:ff:ff  src 52:54:00:12:34:56  type 0x88b5  payload b'godspeed rtl8139 stranger'
```

`gdcs check`: 14 run, 14 passed, CONFORMANT (offline).

## Run 6: with the guide as committed in 3523ed64

### As the stranger wrote it

Its contract named `hw_pci_bar = 0`. The RTL8139's BAR 0 is I/O ports (`bar0 0x0000c001`, bit 0 set), and an I/O
BAR is never granted, so it was given a DMA arena and no registers. There was no `spawn[mmio]` line, and nothing
in the log says why.

Console, raw log SHA-256 `45c9cfa088dd8509002620edbfbd2a1cbe1c4e1cfa16426d765ebd93d0b61dbf`:

```
supervisor: nic-driver stood down - the installed godspeed/rtl8139 drives its device until it is uninstalled
spawn[dma]: 'godspeed/rtl8139' arena phys 0x44a9000 -> VA 0x200000000 (4 KiB)
task: 'godspeed/rtl8139' spawned OK on core 1 (slot 12)
rtl8139: no device was granted - nothing to drive
```

Pcap, SHA-256 `653932defd05743054207942b60e946cfd591200e6ab808d058e382a8999d9fc`: header only, no frames.

### With one line changed by the tester

`hw_pci_bar = "auto"`, and nothing else changed. The stranger's code ran unchanged. Console, raw log SHA-256
`eb863a8bd5c9bc1eabebcb09397baf5482cee44878e379d41d2c4784e3c552de`:

```
spawn[mmio]: 'godspeed/rtl8139' BAR 0xfebd2000 -> VA 0x100000000, 256 bytes, the BAR's own size
rtl8139: reset complete (ChipCmd reset bit cleared)
rtl8139: MAC address 52:54:00:12:34:56
rtl8139: transmit enabled: ChipCmd 0x05 (want TX bit 0x04 set), TxConfig 0x77800600 (wrote 0x03000600)
rtl8139: transmitting one broadcast frame: 39 bytes of frame, padded to 60; buffer at bus address 0x44a9000
rtl8139: descriptor 0 address reads back 0x044a9000 (wrote 0x044a9000)
rtl8139: TRANSMIT COMPLETE - the chip reported the frame sent (TOK set): TxStatus0 0x0008a03c, 60 bytes on the wire with the FCS
```

Pcap, SHA-256 `03dde38c45eda6e8983781ceeaec960db5ff3f1fe090656fe7e8baa8e5b76627`:

```
frame 1: 60 bytes  dst ff:ff:ff:ff:ff:ff  src 52:54:00:12:34:56  type 0x88b5  payload b'godspeed rtl8139 stranger'
```

### Under `gdcs run`, which adds an e1000

This driver has no identity check, and it was granted the e1000, the first ethernet controller. It wrote RTL8139
register offsets into an Intel card. Its read-backs, which the guide's step 7 asks for, are what make that
visible. `S3.behaviour` FAILED, 27 of 29 passed, NOT CONFORMANT. Serial SHA-256
`d94f02f128c8abed7c756f2c62e182791696e65ae3f8f2be0add0787384b29e3`:

```
hw-enumerator: 00:04.0 class 0x020000 vendor 0x8086 device 0x100e bar0 0x81040000 irq 11
hw-enumerator: 00:05.0 class 0x020000 vendor 0x10ec device 0x8139 bar0 0x0000c001 irq 10
nic-driver: e1000 up  link UP  MAC 52:54:00:12:34:56
supervisor: nic-driver stood down - the installed godspeed/rtl8139 drives its device until it is uninstalled
spawn[mmio]: 'godspeed/rtl8139' BAR 0x81040000 -> VA 0x100000000, 131072 bytes, the BAR's own size
rtl8139: reset complete (ChipCmd reset bit cleared)
rtl8139: MAC address 60:60:60:60:00:00
rtl8139: transmit enabled: ChipCmd 0x00 (want TX bit 0x04 set), TxConfig 0x00000000 (wrote 0x03000600)
rtl8139: transmitting one broadcast frame: 39 bytes of frame, padded to 60; buffer at bus address 0x53a1000
rtl8139: descriptor 0 address reads back 0x50000000 (wrote 0x053a1000)
rtl8139: TRANSMIT NOT REPORTED COMPLETE within 100 ms - TxStatus0 0x000001bc, HOST_OWNS clear, TOK clear; the frame may not have gone out
```

## Run 7: with the guide's "three things the contract does NOT do"

This run used the guide after the paragraph that runs 5 and 6 led to: a memory BAR (`"auto"`), the identity
check, and bus mastering. It needed no change from the tester. Its notes call the BAR note "the most useful" part
of the guide.

Console, raw log SHA-256 `8ad703216a135ecbda0061e5ca0b059a9c1b0810779a9e3be64871abe28f7cf2`:

```
spawn[mmio]: 'godspeed/rtl8139' BAR 0xfebd2000 -> VA 0x100000000, 256 bytes, the BAR's own size
task: 'godspeed/rtl8139' spawned OK on core 1 (slot 12)
rtl8139: reset done
rtl8139: MAC address 52:54:00:12:34:56
rtl8139: transmitting one broadcast frame, 60 bytes (payload 25 bytes, padded), from buffer 0x44a9000
rtl8139: transmit COMPLETE - the chip reports the frame sent (TSD0 0x0008a03c, OK true, buffer released true, ISR 0x0004)
rtl8139: done; idling
```

Pcap, SHA-256 `79e9a58890275042f4d2f9f3d2051be5cc19bdeb7dd79a049e12df25ab564bd1`:

```
frame 1: 60 bytes  dst ff:ff:ff:ff:ff:ff  src 52:54:00:12:34:56  type 0x88b5  payload b'godspeed rtl8139 stranger'
```

`gdcs check`: 14 run, 14 passed, CONFORMANT (offline).

**Under `gdcs run`:** it was handed the e1000, as run 6 was, and its identity check refused it. `S3.behaviour`
FAILED, 27 of 29 passed, NOT CONFORMANT. That is the right result for the driver and a finding about the
platform, below. Serial SHA-256 `be0017b824aad5f7f67bfe66217fc197ecf2a9b474ad6ded4b2ec80171eff31b`:

```
hw-enumerator: 00:04.0 class 0x020000 vendor 0x8086 device 0x100e bar0 0x81040000 irq 11
hw-enumerator: 00:05.0 class 0x020000 vendor 0x10ec device 0x8139 bar0 0x0000c001 irq 10
nic-driver: e1000 up  link UP  MAC 52:54:00:12:34:56
supervisor: nic-driver stood down - the installed godspeed/rtl8139 drives its device until it is uninstalled
spawn[mmio]: 'godspeed/rtl8139' BAR 0x81040000 -> VA 0x100000000, 131072 bytes, the BAR's own size
rtl8139: the kernel's NIC is 0x100e8086 (vendor:device), not the RTL8139 0x813910ec - not my device, stopping
```

## What the evidence shows

1. **The guide works when it says enough.** Run 7 followed it, and produced a driver that sent the right frame
   on the first boot with no help. The pcap is the proof that the frame left the card.
2. **Two gaps the guide did not cover, found by running rather than reading.** Run 6 named an I/O BAR and was
   given no registers, silently. Run 6 without an identity check, given the wrong card, wrote into it. Both are
   now in the guide, and run 7 is the confirmation.
3. **A platform limitation the guide can only record.** A PCI contract asks by class, and with two of a class
   the package is granted the first. Installing a driver for the second also stood down the in-tree `nic-driver`
   that was driving the first, so the machine lost its network to a package that then refused the device. A
   contract cannot name a PCI device by vendor and product, as `hw_usb` does for USB. Recorded in the guide; not
   fixed here.
4. **GDCS caught what the single-NIC harness could not.** Every package passed in a machine with one network
   card. Only GDCS's machine, which always has an e1000, exposed the identity gap and the platform limitation.

## To repeat it

```
osdev test kinds                          # builds build/os.img; the positive control (20 passed)
osdev script-disk build/tests/s.img <package.gsp>
# boot build/os.img (ide) with the data disk on ich9-ahci, the flags above, and
#   -object filter-dump,id=dump0,netdev=n0,file=<out.pcap>; type the four operator steps
osdev image                               # build/os-usb.img, for GDCS
py scripts/platform_file.py --out godspeed-platform.toml --commit "$(git rev-parse HEAD)"
gdcs check <package.gsp> --platform godspeed-platform.toml --source <project>
gdcs run   <package.gsp> --platform godspeed-platform.toml --source <project> --image build/os-usb.img --out <dir>
```
