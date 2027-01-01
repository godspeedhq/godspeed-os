<!-- SPDX-License-Identifier: Apache-2.0 -->
# `hardware` - what this machine is, and what drives each part of it

Implementation shape: **shell built-in**, asking each device's owner - the kernel's introspection for
the cores and memory, `hw-enumerator` for the PCI bus, and the supervisor (`supcmd::DEVICES`) for which
service it runs for which device. Read only but for one pair of verbs, `off` and `on` (section 6). The design, including everything not built yet,
is `docs/hardware-design.md`.

## Status, as built and honest (2026-10-08)

**Step 1 of the design's build order is built: the facts that already exist, no kernel change.** Run in
QEMU (`osdev test shell`), and on hardware on 2026-10-08: the Dell Wyse 5070 and the HP T630, where
the T630's view at `86f4e60c` reads right against its boot log - 22 PCI devices, every driver on the
device it drives, the dongle in `usb`.

Three runs to get there, each finding what QEMU could not. The Wyse showed its xHCI controller
driverless (the supervisor's answer left out the USB hosts, `c2bae9a1`). The T630 then lost every row
after the 24th: the commit that fixed it says the T630 has 19 PCI devices, which was the number the
truncated view SHOWED - it has 22, and the three hidden were two host bridges and the RTL8168, so the
NIC was missing too. It also showed `ehci`'s controller driverless and `audio-driver` on both HD audio
controllers (`86f4e60c`).

Built: the overview, the sections `cpu`, `memory`, `pci`, `soc`, `display` and `usb`, a comma list of
them, one device in full, the vendor and class names, and records when piped.

**Step 2 is built too, and with NO kernel change - by the operator's rule for this utility (2026-10-08):
`hardware` is read only and takes what the system already answers.** It adds, to one device in full,
the live command register, every BAR and the interrupt route, the capabilities its driver holds, and
what the driver's spawn asked for; and the views `<device> debug`, `<section> debug`, `interrupts`,
`why <device>` and `report`. QEMU-verified (`osdev test shell`), and on the HP T630 at `2149fc8c`:
`interrupts` read `xhci` and `audio-driver` on MSI vectors 0x30 and 0x31 to APIC 18, and `ehci`,
AHCI and the RTL8168 on legacy lines; `00:10.0 debug` decoded the xHCI controller's configuration
space - its MSI capability enabled, its MSI-X present but off - and its raw dump began `22 10 14 79`;
`why` named `xhci`'s confinement and `ehci`'s passthrough with their reasons. `report` ran there too:
every driven device in full - `xhci` holding `console_push`, asking for class 0x0c0330 with
confinement and an interrupt; `block-driver` BAR 5 unconfined; `ehci` by kind - and the cores. It
said of `wifi-usb` that the kernel "logged" a grant at spawn, when `wifi-usb` is granted no hardware at
all; a driver with no device word now says so instead.

Where those come from: the device's configuration space, read live by `hw-enumerator` (its op 4 - the
bus is where the kernel wrote each device's interrupt route, so reading it there needs no kernel
query); the driver's capabilities (`TaskCaps`, as `caps` reads them); each core's scheduler counts
(InspectKernel 6 and 7, as `observe` reads them); and, for `why`, the supervisor's spawn decision and
the reason it keeps beside its spawn rows (`supcmd::WHY`).

**What it does NOT show, because the kernel does not report it, and each view says so where it would
be:** the addresses of the grant as the kernel recorded them (a device's BARs are shown as the device
reports them; the kernel's own record of the window, the DMA arena and whether the IOMMU confined it
is in its boot log - `events log boot | match <driver>`, which the view names); how often each
interrupt fires; per-device IOMMU fault counts; each core's timer mode. A BAR's SIZE is not shown
either: reading it means writing all ones to the BAR, and this utility never writes.

**Step 3 is built (2026-10-09), still with no kernel change:** `problems`, `tree`, `firmware`, `compare`
and `events`, and the hardware invariants in `selfcheck hardware`. QEMU-verified (`osdev test shell`
and the `selfcheck` suite), and on hardware: the T630 at `f54aafef` ran `problems`, `firmware`,
`events` and `selfcheck hardware`; the Pi 2 and the Pi 4 ran the whole `selfcheck` after 1000 chaos
rounds; the VisionFive ran `hardware firmware` (`67c759f9`). `tree` and `compare` have run only in
QEMU. `selfcheck hardware` is the existing part 3 of `selfcheck`, which also checks `hw-enumerator`'s
authority and the lifecycle guardrails - including a supervisor kill, which starts the supervisor's
event record afresh before the hardware checks run. Where each comes from:

- `problems` - the same answers the overview uses: a driver named but not running, a device of a class
  whose driver took another, a device nothing drives (bridges left out - they are the bus), a driver
  that has restarted, a driven device whose memory decoding is off, and a spawn that asked for an
  interrupt on a device showing no MSI enabled (the kernel gives such a driver an MSI vector, so a legacy
  line there means the route was not set up). It says, every time, that IOMMU faults and interrupt counts were
  not checked.
- `tree` - a PCI device on a bus behind a bridge hangs under that bridge, by the secondary bus number in
  the bridge's own configuration space; a USB device hangs under the host that bound it.
- `firmware` - each radio's driver already reports its chip and firmware (`wifi hardware <radio>`); this
  asks them. A controller's own ROM is not read, and the view says only firmware this OS loads is listed.
- `compare <report>` - reads a saved `hardware report` and lists devices added,
  removed, or with a different kind, driver or state. The detail column is not compared: it holds live
  numbers, such as free memory, that differ on every run.
- `events` - the supervisor keeps a bounded record of what it sees happen to the devices it drives: a
  driver's death and restart (or failed restart, or a death the sweep found), a USB device attached or
  removed. The newest 32, with a count of any overwritten; lost when the supervisor restarts, and the
  view says from when its record runs. What the kernel does on those occasions - granting, confining,
  releasing, resetting - is not recorded.

**Not built**, answering `designed, not built yet` rather than being mistaken for a device: `power`.

A USB device is named by its IDs (`0bda:8176`), and two alike by the port as well (`0bda:8176@3`). The `usb` section lists
everything plugged in, whoever drives it (`backlog/fixed/168`).

## 1. Verbs

| Verb | Kind | What it does |
|---|---|---|
| `hardware` | report, pipes | a line for the machine, then every section this machine has |
| `hardware status` | report, pipes | how the machine is doing now (section 2a); records `part`, `name`, `value`, `from` |
| `hardware <section>[,<section>...]` | report, pipes | those sections; one this machine lacks says so |
| `hardware <device>` | report, pipes as lines | one device in full, named as `hardware` names it: its live registers, interrupt and authority |
| `hardware <device> debug` | report, pipes as lines | the device as the hardware sees it, read now: configuration space decoded, its capability list, and the raw 256 bytes |
| `hardware <section> debug` | report, pipes as lines | debug for every device in the section; `cpu debug` is each core's scheduler counts |
| `hardware interrupts` | report, pipes | each PCI device's interrupt route - MSI vector and target APIC, MSI-X, or legacy line - and its driver; records `device`, `route`, `driver` |
| `hardware why <device>` | report, pipes as lines | who drives it, why that service, and the reason the supervisor records beside its spawn row |
| `hardware report` | report, pipes as lines | everything, for a bug report: the overview, problems, interrupts, firmware, events, every driven device in full, the cores |
| `hardware drivers` | records | a line for each driver that has a device here: `driver`, `state`, `from` (`built in`, `package` or `kernel`), `devices` |
| `hardware inventory` | records | what this machine has, for a program to read (section 2b) |
| `hardware problems` | report, pipes | what is wrong now; records `severity`, `device`, `problem`, `detail` |
| `hardware tree` | report, pipes | every device by how it connects; records `device`, `parent`, `kind`, `driver` |
| `hardware firmware` | report, pipes | each radio's chip and firmware, as its driver reports them; records `device`, `driver`, `chip`, `firmware` |
| `hardware compare <report>` | report, pipes | what changed since a saved report; records `change`, `device`, `was`, `now` |
| `hardware events` | report, pipes | what happened to the devices, as the supervisor saw it; records `time`, `device`, `event`, `detail` |
| `hardware <device> off` | verb | stop using a USB device that misbehaves, as if it were pulled out (section 6) |
| `hardware <device> on` | verb | use it again |
| `hardware help` / `hardware version` | | the house conventions |

## 2. Sections, and a section that is not there

`cpu`, `memory`, `pci`, `soc` (devices granted by kind on the Pis and the VisionFive), `display` and
`usb`, printed in that order.

- **The bare view leaves out a section the machine does not have.** A Pi 2 has no PCI bus, and a
  heading with nothing under it on every run is noise.
- **A section asked for by name is always answered**: `pci: none on this machine (no PCI bus the OS
  can read)`. Asking is not an error. In a pipe it is no rows, and the sentence goes to the console.
- **A section that is there but empty shows its heading and says so**: `usb` with nothing attached
  prints `(nothing plugged in)`. "The bus is not there" and "the bus is there with
  nothing on it" are different facts.

```
gsh> hardware
x86_64 - 4 core(s), 8 GiB

SECTION  DEVICE     KIND            DRIVER                     STATE       DETAIL
cpu      4 cores    cpu core        kernel                     up
memory   ram        system RAM      kernel                     in use      7953 MiB total, 7925 MiB free
pci      00:02.0    display (VGA)   godspeed/ironlake-display  running     Intel 8086:0046
         00:16.3    communication   none                       not in use  Intel 8086:3b67
         ...
         and 6 that need no driver - hardware pci lists them
usb      147e:2016  USB device      godspeed/upek-finger       running     Upek, on ehci, port 1.3
         ...

20 device(s) with a driver, 1 without - hardware <device> for one in full
```

**Everything is under one heading, to fit a screen.** Cores that are all the same are one line, and what needs no driver is a count. A section asked for by name (`hardware pci`,
`hardware cpu`) has every row, with its interrupt line, and so has `hardware report`, which is the one to save for `hardware compare`. In a pipe, `hardware` is a record for each device, all of them.

**Only what the hardware says is shown.** The kind is the device's own class code, the maker is its vendor number looked up in the public list, and what a device does not say is left out.

**An installed package is named as a driver**, by its whole name, on the PCI device, the USB device or the device on no bus that it holds. The columns are as
wide as the names shown. The two columns answer two questions, who drives it and what it does:

| DRIVER | STATE | |
|---|---|---|
| a service or a package | `running`, ... | it is driven |
| `kernel` | `in use` | the kernel uses it itself |
| `none` | `not in use` | it is there and nobody drives it |
| `not needed` | `set by firmware` | a **bridge**, which is the bus itself: it works as the firmware left it, and it is counted neither way |

```
  DEVICE       KIND                 DRIVER                       STATE       DETAIL
  00:1b.0      HD audio             audio-driver                 running     Intel 8086:3b56, IRQ line 11
  00:1f.6      thermal sensor       godspeed/ibex-thermal        running     Intel 8086:3b32, IRQ line 11
```

**Which device a driver drives.** A driver the supervisor names by PCI class is given the FIRST device
of that class on the bus (the T630 has two HD audio controllers: the first shows `audio-driver`, the
second `none`). A USB host asked for by kind (`ehci`, `xhci`) is shown on its PCI controller
where the kernel resolves the kind on the bus, and in `soc` where it does not. A view that cannot hold
every row says how many it left out.

**One device in full**, as the QEMU machine's network card reads:

```
gsh> hardware 00:03.0
device     00:03.0
section    pci
kind       ethernet
id         8086:100e (Intel)
class      0x020000
revision   0x03
driver     nic-driver
state      running, on core 1, restarted 0 time(s)
command    0x0107 (memory on, I/O on, bus master on, INTx on)
bar0       0xfebc0000 (32-bit memory)
bar1       0xc000 (I/O ports)
interrupt  INTx pin A, IRQ line 11
authority  nic-driver holds log_write, and 3 endpoint(s)
asked      class 0x020000, the first memory BAR, no confinement
granted    the kernel does not report its grant's addresses; it logged them at spawn - events log boot | match nic-driver
why        hardware why 00:03.0
```

## 2a. `hardware status`: how the machine is doing now

`hardware` says what is in the machine and what drives it. `hardware status` says how it is doing. (It was `about machine` until 2026-12-31; `about` is GodspeedOS itself.)

The values here are an example, on a ThinkPad X201 with its driver packages installed:

```
gsh> hardware status
power
  battery             100%, full          [####################]
  voltage             12.46 V
  charger             connected
lid and cooling
  lid                 open
  fan                 3779 rpm
temperature
  processor core      50.4 C
  processor package   54.0 C
  chipset             59.0 C
  processor           54 C
in use
  memory              24 MiB of 7953 MiB  [--------------------]
  disk                200 MiB of 447 GiB  [--------------------]
  disc drive          CD-ROM of 11 MiB
  network             up via the cable
  sound               speaker, volume 80  [################----]
  running for         1 h 18 min
  screen brightness   15 of 15            [####################]

gsh> hardware status | where name=battery | select value
100%, full
```

A CD or DVD drive has a row only where there is one. It can take half a minute to get a new disc ready; `hardware status` waits a second for it and then says so.

- **A bar** (`gs::io::Bar`) stands beside a value that says how much and of how much. A fan's speed, a voltage and a temperature name no most, so they have none, and neither has a muted sound.
  It is for the screen only: in a pipe or a file there are the values.
- **Always there:** battery, voltage, charger, lid, fan, processor, chipset, and everything under `in use`. What nothing here can tell is `N/A`, which is an answer: a
  desktop has no lid.
- **Memory, disk, network, sound and the time** the system knows itself: the kernel, `fs`, `nic-driver` and the audio driver are asked.
- **The rest a driver tells.** No driver is known by name. The supervisor says which installed packages declare `machine_facts = true` in their contract, and each that runs
  is asked, for at most 2 seconds, up to four of them (`gs::driver::machine`). A driver may add rows of its own.
- **One that is there and could not tell is a failure:** it is named, with its reason, and the command fails.
- Nothing is kept between two runs. In a pipe, `from` is who said it.
- **A laptop may have a key for it.** On a ThinkPad X201 the ThinkVantage key shows it at the prompt, and what was being typed comes back under it (`gs::io::keys::STATUS_SIGNAL`).

## 2b. `hardware inventory`: what this machine has, for a program to read

One record for the machine, then one for each device: `bus`, `at`, `id`, `class`, `manufacturer`, `kind`, `driver`, `state`. It is
what a driver is looked for by (`docs/driver-discovery.md`), here or on another machine. Two of the ThinkPad X201's, as
`hardware inventory | to toml` writes them:

```toml
[[record]]
bus = "machine"
id = "x86_64"
kind = "GodspeedOS 0.35.0"
state = "all listed"

[[record]]
bus = "pci"
at = "00:02.0"
id = "8086:0046"
class = "030000"
manufacturer = "Intel"
kind = "display (VGA)"
driver = "godspeed/ironlake-display"
state = "running"
```

- **The machine's own record** has its architecture as `id`, as a package's manifest names it, and its release as `kind`. Its
  `state` is `all listed`, or says that there is no USB host, that no PCI bus was read, or how many devices did not fit. A part on no bus is listed
  only while something drives it, since nothing else reports it.
- `id` is the maker and the part on PCI and USB, and on no bus the name a driver's contract uses (`hw_device`). `manufacturer`
  is who that maker is, for the ones the shell knows, and is left out for any other. No device says what year it was made.
- A device's `driver` is who drives it, `none`, or `not needed` (a bridge). Its `state` is `running`, `not running`, `not in use`, `set by firmware`, `in use`, `off`, `not driven` (the driver has the card and cannot
  work it), or `not known` when the supervisor did not answer. **`running` says a driver runs, not that everything the device can do works.**
- It holds no serial number, network address, disk name or user name.

`hardware inventory | to json | write /machine.json` keeps it, and `hardware inventory | where driver=none` says what is missing.

## 3. Pipes (rule 12)

Every section is one record shape - `section`, `device`, `kind`, `driver`, `state`, `detail` - so any
combination pipes as one table: `hardware cpu,memory | count`, `hardware | where driver=-`,
`hardware pci | select device kind`. `interrupts` is its own table - `device`, `route`, `driver`. One
device, `debug`, `why` and `report` are labelled lines and pipe as text, to `match` or `write`; the pipe
holds 16 KiB and says when it cut a long `report`.

## 4. Failure says whose answer is missing

The supervisor not answering leaves the DRIVER column at `-` and the overview says so in a line of its
own; `hw-enumerator` not answering means no `pci` section. An unknown name answers `no section or
device '<name>'` and fails. A word of the design not built yet answers that it is not built yet and
fails, so `if hardware problems` cannot be read as an answer.

## 5. Tab completion (rule 9)

The built sections and the words `interrupts`, `report`, `why`, `problems`, `tree`, `firmware`,
`compare` and `events` complete; a device name is the machine's, typed. No word completes to a path.

## 6. Switching a USB device off and on

For a peripheral that misbehaves: one that floods the bus, types on its own, or slows the others down.

```
gsh> hardware 0bda:8176 off
0bda:8176 is off. `hardware 0bda:8176 on` brings it back, and so does unplugging it and plugging it in
```

- **`off` is the same as pulling it out.** Nothing here talks to it again. Nothing is asked
  to finish first, a stick being written to included: everything that uses a USB device already recovers from losing it. It
  is not a way to remove a stick safely, because a stick needs none.
- **The socket keeps its power**, so a light on the device stays lit.
- **The rest of the bus carries on.** On the Pi 2 nothing else notices. Under `xhci` the whole bus is read again, as it is for
  every plug and unplug, so the others are out for a moment and come back by themselves.
- **It stays off** until `on`, a replug, a restart of its USB host (`restart dwc2`, `restart xhci`), or a reboot.
- **`on` resets the device and binds it afresh.** One that does not answer is said to be still off, and needs a replug. On
  the Pi 2, resetting its socket has never revived a WiFi dongle that had stopped answering.
- **The keyboard can be switched off too**, since a replug undoes it. A chip soldered to the board, such as the Pi 2's
  ethernet, is refused: it has no socket.
- **A port is shown as `4`, or as `1.4`** for port 4 of the hub on the controller's own port 1, or as `1.5.2` for port 2 of a hub
  plugged into port 5 of that one, as a laptop's dock is. Two devices with the same IDs
  are named with it: `0627:0001@1.4`.
- **`ehci` does not do this yet**, and says that it cannot switch its sockets. `dwc2` (the Pi 2) and `xhci` do.

It goes through the supervisor, which obeys only a sender holding `service_control`, the authority a restart needs.
