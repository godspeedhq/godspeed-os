# osdev/fixtures

Files `osdev` QEMU suites bake into a test disk, and packages made for hardware cards. None is built here; this
says how each was made so it can be made again. The package format and install path are
`docs/developer-services-design.md` (15.6 for package files, 16 for dependencies).

## The throwaway test key

Every `.gsp` here is UNPUBLISHED and signed by a test key whose secret is printed on purpose. A machine trusts it
only after `godspeed trust add godspeed <public key>`, which the suites do and then undo.

```text
seed (secret):  7e577e577e577e577e577e577e577e577e577e577e577e577e577e577e577e57
public key:     ed25519:7721d3618c7946587c59ce0693e08876368b5cc371f06105953e68d1a1396b3d
```

Each package was made with the developer CLI ([godspeed-cli](https://github.com/godspeedhq/godspeed-cli)) against
this checkout, `--arch x86_64` unless noted:

```text
GODSPEED_OS=<this checkout> godspeed new <kind> <name> --publisher godspeed     # for the kind-* packages
GODSPEED_SIGNING_KEY=<the seed> GODSPEED_OS=<this checkout> godspeed package --arch x86_64 --local
```

Remake a package when its template changes or the OS's program layout does (the shared check refuses one built
before `LAYOUT_RELEASE`; the suite says so).

## The files

| File | Used by | What it is |
|---|---|---|
| `hello-utility-0.9.0.gsp` | `osdev test gsp`; `osdev test self-hosted-registry` publishes it into a registry made from nothing | the `hello-utility` template at a version the registry does not have |
| `dep-store-0.1.0.gsp`, `dep-user-0.1.0.gsp` | `osdev test deps` | `dep-user` requires `godspeed/dep-store ^0.1.0` and sends it one line; the log shows it started first and was reached |
| `kind-{service,utility,app,driver}-0.1.0.gsp` | `osdev test kinds` | one of each kind, exactly as the CLI scaffolds it; the driver drives QEMU's `edu` by registers, interrupt and DMA |
| `kind-slow-0.1.0.gsp` | `osdev test kinds` | the utility template, which says what it is doing with `gs::program::progress`, an escape sequence in it, is silent for 8 seconds, and prints `done` |
| `kind-keeps-0.1.0.gsp` | `osdev test kinds` | a service with `settings = true`: counts its starts in its settings file (`gs::settings`); its source is `kind-keeps/` beside it |
| `kind-absent-0.1.0.gsp` | `osdev test kinds` | what `godspeed new driver kind-absent --device processor_temperature` writes, unchanged: a driver for a device QEMU has not got |
| `kind-nic-0.1.0.gsp` | `osdev test driver-packages` | takes the ethernet device over from `nic-driver` and reads its MAC (e1000 or RTL8168), read-only |
| `kind-chip-0.1.0.gsp` | `osdev test driver-packages` | names one chip, the RTL8139 (`hw_pci_id = "10ec:8139"`), on a machine that has an e1000 first, and reads its MAC, read-only |
| `kind-nochip-0.1.0.gsp` | `osdev test driver-packages` | the same package naming the RTL8168 (`10ec:8168`), which QEMU has not got: it must not be started |
| `kind-bykind-0.1.0.gsp` | `osdev test driver-packages` | asks for its device by kind (`hw_device = "nic"`), not by class, says which card it was given and touches nothing |
| `kind-frames-0.1.0.gsp` | `osdev test driver-packages`, `osdev test net-speed` | names two chips and is given the one that is here; drives the e1000 whole and answers for it (`net_frames`), so `nic-driver` stands in front of it; its source is `kind-frames/` beside it |
| `kind-frames-0.0.9.gsp` | `osdev test driver-packages` | the same, asking for 560 KiB of device memory: more than the card is given at boot, so it is refused |
| `peer-nic-0.1.0.gsp` | `osdev test driver-packages` | a service that may send to `nic-driver` and does nothing: the operator is asked whether it may see the network |
| `kind-both-0.1.0.gsp` | `osdev test driver-packages` | names its device by class (`020000`) and by kind (`nic`) both: the install question says both. Never installed; `godspeed new driver` with only the contract changed |
| `peer-frames-0.1.0.gsp` | `osdev test driver-packages` | a service that may send to `godspeed/kind-frames`, which it requires: refused while that one carries the network |
| `kind-usb-0.1.0.gsp` | `osdev test driver-packages` | names five devices, and drives the one that is here, QEMU's FTDI serial adapter (`0403:6001`), through its host with `gs::driver::bus` |
| `kind-stick-0.1.0.gsp` | `osdev test driver-packages` | a SCSI INQUIRY to QEMU's USB stick (`46f4:0001`) through `ehci`, asked for and then told of (`notify_bulk_in`) |
| `kind-uas-0.1.0.gsp` | `osdev test driver-packages` | a second device on the same `ehci` (`46f4:0003`): reads its product name, then asks who it is every second, so that it says when it loses its device |
| `kind-any-0.1.0.gsp` | `osdev test driver-packages` | `kind-stick`, but for any USB stick (`hw_usb_class = "08"`) where that one names a model; signed with a test key of its own |
| `usb-thief-0.1.0.gsp` | `osdev test driver-packages` | a service that may send to `ehci` and `xhci` and was given no device: it asks each for its device two ways, and must be refused every time |
| `kind-cfg-0.1.0.gsp` | `osdev test driver-packages` | asks for `pci_cfg`, which no package is given; install must refuse it. The CLI now refuses to package this, so it is kept as built |
| `kind-rtl-0.1.0.gsp` | `osdev test driver-packages` (does nothing off an RTL8168), and the T630 and Wyse cards | takes the RTL8168 over and uses registers, interrupt and DMA arena, one logged step at a time |
| `kind-dongle-0.1.0.gsp` | the hardware cards only, all four architectures | takes the RTL8188CUS WiFi dongle (`0bda:8176`) over from `wifi-usb`, read-only; packaged with no `--arch` |
| `gts-root-r4.der` | `osdev test download` | Google Trust Services' GTS Root R4 (public), from `https://i.pki.goog/r4.crt`, SHA-256 `34:9D:FA:40:58:C5:E2:63:12:3B:39:8A:E7:95:57:3C:4E:13:13:C8:3F:E6:8F:93:55:6C:D5:E8:03:1B:3C:7D` |
| `sim-registry-root.der` | `osdev test self-hosted-registry` | a TEST certificate authority (P-384, "Godspeed Simulated Registry Root", 2026 to 2036) whose key was thrown away once it signed the certificate below; the suite puts it in the guest's roots folder |
| `sim-registry.pem`, `sim-registry.key` | `scripts/simulated_registry.py` | the simulated domain's certificate (P-256, `registry.10-0-2-2.sslip.io`, signed by the root above) and its private key, for the folder server. The key is a TEST secret, committed on purpose: it is trusted only by a machine whose roots folder holds `sim-registry-root.der`, which only that suite puts there |

`kind-nic`, `kind-chip`, `kind-nochip`, `kind-bykind`, `kind-usb`, `kind-stick`, `kind-rtl` and `kind-dongle` are the driver template changed in two places,
its contract (the device it names) and `src/main.rs`. `kind-usb`, `kind-stick`, `kind-any`, `kind-uas` and `usb-thief` have their sources here, in folders of their own names; build one by copying
its files into a project made by `godspeed new`. `dep-*` were made from the `hello-service` template; their
projects are kept beside the CLI's examples, outside this tree.

## `kind-rtl` and the read at `0x99300`

`kind-rtl` stops and resets the chip, points its rings at descriptors in its own arena, raises the chip's software
interrupt and has it write its tally counters into the arena by DMA, pausing two seconds after each step so the
IOMMU's late fault report lands after the step that caused it. On the T630, with the arena confined, the tally was
written but the chip made one read the IOMMU refused, at `0x99300`, outside any arena, and the chip never raised its
software interrupt (`ISR` never showed `SWInt`, in three cards). That read is placed, not explained. `nic-driver` confined on the same card shows no such fault
(CLAUDE.md 6.4).
