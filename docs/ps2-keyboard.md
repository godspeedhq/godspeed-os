# A laptop's built-in keyboard

**Status: BUILT 2026-12-29, and working on a ThinkPad X201.** The driver is a package, kept in the laptop's own repository. The prototype that measured the call (section 9) is not
part of it. Part of `backlog/178`.

## 1. What is missing

A ThinkPad X201 boots, and its own keyboard does nothing. Every machine before it used a USB keyboard.

A PC's built-in keyboard usually sits behind a **keyboard controller** (Intel's 8042, or something that behaves as one). It is not on PCI
or USB. The processor reaches it through two I/O ports, a data port at 0x60 and a status and command port at 0x64, and it
interrupts on two fixed lines, 1 for the keyboard and 12 for the pointer. The TrackPoint and touchpad use the second.

Three things stop a driver today:

1. No driver can use an I/O port. The kernel had a grant for ports once, and it was removed with the old disk driver that needed it.
2. The kernel routes no interrupt that is not from PCI, but for the ports it uses itself.
3. A driver package can ask only for a PCI or a USB device.

## 2. The danger that shapes the design

**One command to this controller, 0xFE, resets the machine.** The kernel uses it that way itself, as the second of its three ways to
reboot. So a driver given the raw ports holds the power to reboot, whatever its contract says. CLAUDE.md 6.4 is plain that a
keyboard driver must not.

So the ports are not simply handed over. The kernel stands between, and refuses any command that could reach beyond the device it
granted. That is a limit on authority, and not an opinion about keyboards: the driver does not hold the power to reboot, so it
cannot be given it by another name.

## 3. The ways considered

| Way | Verdict |
|---|---|
| The driver in the kernel | No. Drivers are services (CLAUDE.md 4.4) |
| Let the driver execute port instructions itself, with the processor's per-task port map | No. The map can allow a port, and not a command. It cannot stop 0xFE |
| The kernel opens the ports to one trusted service, which serves the drivers over IPC | No. IPC is fast enough; authority is the trouble. The kernel must still change to open a port, and that service would hold the reset, for ever and for every driver, where today only the shell can reboot |
| The kernel reads the chip on each interrupt and passes the key code along | No new call, and the least a driver could hold. But the kernel sets up and reads the chip itself, which is more device work in the kernel, and the TrackPoint and touchpad need commands sent to them, so the call would follow anyway |
| The kernel does the port access for a service that was granted the device | **Chosen** |

This is the rule of CLAUDE.md 4.4: a kernel mechanism that narrows an all-powerful channel is smaller than giving the channel away.

## 4. The kernel's part

**One new device kind, the keyboard controller.** A spawn request names it as it names the framebuffer: by kind, never by port.
It exists only where the machine says so: the ACPI table's flag for an 8042 (FADT offset 109, bit 1), and a status that does not
read as all ones, which is what an absent port gives. Asked for on any other machine, the spawn is refused.
A table older than ACPI 2.0 has no such flag and reads as zero, so there the port alone answers. QEMU's usual machine is one.

**One new system call, `DevicePort`, 59.** It acts on the caller's granted device and on nothing else, and names no device, so
a later one that answers at ports needs a kind and its facts, and no call of its own:

| Operation | What it does |
|---|---|
| read status | returns the status byte |
| read data | returns the data byte |
| write data | sends a byte to the data port |
| write command | sends a byte to the command port, **if it is on the list** |

The caller never gives a port number. The capability for it is minted at spawn from the device grant, to that one holder, as the
capability for a device's power is. It is not a privilege bit and cannot be asked for.

**The list**, from the commands Linux's driver uses: read and write the controller's configuration (0x20, 0x60), test the
controller (0xAA) and each port (0xAB, 0xA9), turn each port on and off (0xAE, 0xAD, 0xA8, 0xA7), and send to the pointer (0xD4).
**Every other command is refused, and logged with the caller's name.** Each entry is there because it reaches no further than the
controller and what is plugged into it. It is a list of what is allowed because a controller may have commands nobody wrote down, and
an unknown one must count as unsafe.

**Two lines, one interrupt.** Lines 1 and 12 are routed to the driver's endpoint as one vector, because the status byte says which port
a byte came from. They differ from a PCI line in one way: that one is held until the device is served, and these are a single
pulse. A pulse that comes while a line is masked is lost, and the controller sends no other until its byte is read. So they are never
masked, and the driver empties the controller each time it is woken. Where firmware moves a line, the ACPI interrupt table says
so and is followed.

**When the driver dies**, a byte waits in the controller, and it sends no more. Nothing can storm, so there is nothing to mask. The next
driver empties it.

Other ports answer that they have no such device. The kernel knows that there is a keyboard controller, at which ports, and which
commands stay within it. It does not know what a key, a TrackPoint or a touchpad is, or what any byte means.

**Is it a seventh responsibility?** No. It is access to a granted device, and interrupt routing, both of which the kernel already does.
It is a wider surface, by one call and one device kind, so CLAUDE.md 4.4 and 12.3 are amended and the Commandments baseline records it.

**The questions it was held to:**

| Question | Answer |
|---|---|
| Does the call know which device it serves? | No. The kernel does: one file in `arch/` holds each such device's ports, lines and allowed commands |
| Is access by capability? | Yes, minted with the device grant, and it cannot be asked for by itself |
| Do isolation and the invariants hold? | One device to a grant, and no DMA. MISCIS-Lean proves the grant is made only at a spawn, and who may type |
| Is it mechanism? | Yes, while the list only bounds reach. A command that is unwise and stays within the device must be allowed |
| Do other devices gain from it? | Any that answers at ports. Each needs an entry in that file, and no new call |
| Must it be the kernel? | For the refusal, yes. The processor can open a port to a program, and cannot withhold one command written to it |
| Does a new device add facts, or behaviour? | It must be facts only. One that needs the kernel to wait, retry or choose is not to be added this way |

## 5. The driver's part

A new driver, written on `gs` alone.

- **`gs::driver::ports` is the matching piece:** status, data and command. A refused command answers `false`, which the
  author must look at. `gs::driver::irq` and `gs::driver::wait` do the waiting, as for any driver.
- **It asks for** its device, the right to log, and the right to type into the console. No DMA, so it cannot reach memory that is not
  its own, on any machine. That makes it a safer keyboard driver than any USB one here.
- **It turns the controller's key codes into the same report a USB keyboard sends**, and hands that to the decoder the USB drivers
  share (`lib/usb/src/hid.rs`). So Shift, Caps Lock, arrows, repeat, the volume chord and Ctrl+Alt+Del behave the same, from one
  place. The table from one code to the other is plain data, tested on the PC.
- **At the start it assumes nothing.** It turns both ports off, empties the controller, sets it up, and turns the keyboard on.
  So a restarted driver finds a working keyboard, and a key held during the restart is taken as released.
- **If an interrupt is lost** it looks again on a slow timer, so one missed pulse cannot leave the keyboard dead.
- **It never writes a key to the log.** What is typed can be a password.

`hardware` lists it, with its driver and state, beside the USB devices.

**The pointer scrolls (2026-12-29).** The console has no pointer, so the driver turns two fingers on the touchpad, or the TrackPoint pushed with its
middle button held, into the up and down arrows.

- The X201's touchpad is a Synaptics, and the TrackPoint is wired to it and not to the controller: its bytes come inside the touchpad's packets.
- Only a Synaptics touchpad is known. With any other pointer, QEMU's mouse among them, the keys work, the pointer is left off, and the log says so.
- In QEMU every key was typed, and typed again after the driver was killed. On the X201 the scrolling was tried by hand.

## 6. How it is tested

1. **On the PC:** the key table, every key pressed and released, and codes cut short.
2. **In QEMU**, which has this controller: type every key; hold one; Ctrl+Alt+Del; kill the driver while typing.
3. **Attacks:** the reset command from the driver itself is refused, and the machine stays up. The call from a service without the
   device is refused. A machine without the controller refuses the spawn.
4. **On the X201:** type for a minute, kill the driver and type again, then `chaos`.
5. **On the Wyse and the T630:** nothing changes for a USB keyboard. The Wyse is expected to have no such controller.

QEMU first, and the kernel and the driver are carded together, since neither can be seen without the other.

## 7. The decisions

**A. The new system call and device kind: yes.** It is the smallest grant that gives a keyboard and not a reset button. It is to serve the
embedded controller too (section 8), once its commands are understood.

**B. A package, and what it may hold: a package, which may type.** It is made as any contributor would make it: the `godspeed` command line,
`godspeed-gdcs`, the public interfaces, and the registry. An earlier version of this page advised building it in. Two things were in the
way, and both have an answer:

- *A package needs a keyboard to be installed.* Once only, and the serial or network console does it. It starts at every boot after.
- *A keyboard driver can type commands, which is all that the person at the machine can do. No package could hold that.* It is allowed for a
  package that asks for the keyboard controller (`hw_device = "keyboard_controller"`, `console_push = true`), and for no other, with
  an install question of its own that says so in plain words. This is trust handed to a publisher.

A disk erased, or a machine with no disk, has no built-in keyboard until the package is installed again.

## 8. What this does not cover

- **Battery, lid, fan, brightness and volume keys, ThinkLight.** They sit behind the embedded controller, on other ports. The same
  call is to serve it, with a kind and a list of its own. Its commands can affect cooling and power, so that list is studied and
  shown before it is opened, and how it signals an event is not known yet.
- **Keyboards on I2C**, which newer laptops use.
- **Layouts other than US.** The shared decoder is US only, for USB keyboards too.

## 9. What the call costs, measured

On the ThinkPad X201 itself, 2026-12-29, 2,526 cycles to a microsecond. Two kernels from one source, with the call and without. 2,000
samples a row, three runs that agree to within 1%. The cost of taking the time is taken off.

**Size**

| | Without | With | Difference |
|---|---|---|---|
| Kernel code | 134,639 bytes | 135,183 bytes | **544 bytes**, 0.4% |
| Read-only data | 3,320,120 | 3,320,392 | 272 bytes |
| Working memory | 24,998,678 | 24,998,678 | none |
| Lines of kernel code | | | 52, two of them `unsafe`, in `arch/` |

The two interrupt lines are not in the prototype, and will add to this.

**Time**

| | Median |
|---|---|
| A call that exists (reading a capability's rights), without the new one | 0.27 us |
| The same, with the new one | 0.27 us: **no slower** |
| The new call, touching nothing | 0.29 us |
| Read the status | 2.7 us |
| Read a byte that is waiting | **248 us** |
| Send a command | **595 us**; 1 in 100 takes about 870 us |

**The kernel's part is 0.3 us. The rest is the machine.** One read of the data port stops that processor core for a quarter of a millisecond,
whoever does it, so every way in section 3 that supports this keyboard pays it. It looks like the firmware stepping in on each access.
That is a guess, and not checked. If it is right, all four cores stop, and not one.

**What it means for typing.** Pressing and letting go of an ordinary key is two bytes, so about half a millisecond. Ten keys a second costs about 0.5% of
a core. Setting the controller up is about ten commands, so some 6 ms, once at each start of the driver. The scheduler's turn is 10 ms, so
one access never outlasts it.

**What it changes in the design.** The driver reads the data port only when the status says a byte is there, because an empty read costs as
much as a full one. Its slow timer looks at the status alone.

**And the refusal works.** On the X201 the prototype refused the reset command (0xFE) and an unknown one (0x01), logged both, and the machine
stayed up. The controller answers, and its settings read 0x47: both interrupts on, both ports on, key codes translated.
