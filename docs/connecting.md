# Connecting to the computers

How to see each machine's text, type on it, and start it on a new build, from one Windows PC. Every machine here has reached
`gsh>` this way.

Status: in use (2026-12-29). The ThinkPad has been started this way twice; the others many times.

## The short version

Run these from the root of the repository. The first stays open in a window of its own.

1. `python scripts/board_console.py open --allow-danger --port <port>` shows the machine, logs it and types on it.
2. `python scripts/board.py <board> --development` builds the image.
3. The network boot command from the table starts the machine on it.

| Machine | `<port>` | `<board>` | Network boot |
|---|---|---|---|
| Raspberry Pi 2 | `COM5` | `pi2` | `python scripts/pi_netboot.py --board pi2` |
| Raspberry Pi 4 | `COM5` | `pi4` | `python scripts/pi_netboot.py --board pi4` |
| VisionFive 2 Lite | `COM5` | `visionfive` | `python scripts/visionfive_netboot.py` |
| HP T630 | `COM4` | `x86` | `python scripts/x86_netboot.py --mac <mac>` |
| Dell Wyse 5070 | `COM4` | `x86` | `python scripts/x86_netboot.py --mac <mac>` |
| Lenovo ThinkPad X201 | `amt:<address>` | `x86` | `python scripts/x86_netboot.py --mac <mac> --power --no-serial` |

`<mac>` is the machine's network card and `<address>` its place on the network. Both are left out of this repository. Windows
chooses the COM numbers and may change them: Device Manager lists them under Ports.

## What carries the text

- **The Pis and the VisionFive: the 3.3 V debug probe**, on the board's serial pins. `COM5` here.
- **The T630 and the Wyse: the RS-232 serial cable and its USB adapter**, on the socket at the back. `COM4` here.
  **Never connect the 3.3 V probe to these two.** RS-232 uses higher voltages and would damage it.
- **The ThinkPad: its network cable.** It has no serial port. Intel AMT, a small separate computer inside it, offers Godspeed a serial
  port and carries it over the network (Serial-over-LAN). It must be enabled in the laptop's MEBx screen, with a password.

All serial lines are 115200 8N1; the console sets that itself.

## The console window

- One can be open at a time, for one machine. Close it before moving to another: `Ctrl+]` or F10 in the window, or
  `python scripts/board_console.py close` from any other.
- **A second machine beside it** takes a name, before the command: `python scripts/board_console.py --name t630 open --port COM4`,
  and then `--name t630` on every `send`, `put` and `status` meant for it. Its text goes to `build/serial_output-t630.log`.
  `scripts/x86_netboot.py --name t630` starts that one; start one machine at a time.
- The text goes to `build/serial_output.log`, which is emptied each time the console opens.
- A second program can type while it is open:
  `python scripts/board_console.py send "about" --until "gsh>" --timeout 15`
- `--allow-danger` lets `send` erase disks and stop the machine. Leave it off for a machine whose disk matters, and type
  `reboot now` in the window yourself: `send`, and so the network boot scripts, are then refused it.
- `python scripts/board_console.py put driver-0.1.0.gsp` puts a file on the machine's disk over this console, with no
  network (`download serial`, `utilities/65_download.md`). The whole route, from package to running driver, is in
  `docs/driver-library.md`, "Trying your driver on a real machine".
- `python scripts/board_console.py status` says which port is open and how long the machine has been quiet.
- `python scripts/board_console.py restart` switches a machine with Intel AMT off and on, even one whose kernel has crashed. It needs
  `--allow-danger`. `python scripts/x86_netboot.py --name x201 --mac <address> --restart` does it while offering a kernel, and
  `--kernel <file>` offers another than the one just built, such as the last one that worked.

**The ThinkPad's console asks for the AMT password.** It is not shown, logged or saved. The session drops when the laptop
restarts and is opened again by itself. After a refused password, close the window and open it again. The laptop allows one session
at a time, so nothing else may hold it. `python scripts/amt_sol.py <address>` shows the same text without the rest of the
console.

## Network boot

The PC must be on the same network, and the machine needs its network cable in. The scripts work beside the router and write nothing to the
machine. They check nobody's identity, so use them only on a network you trust.

A machine at `gsh>` is asked to reboot by the script. If it is off or stuck, add `--power`, wait for `Switch it on now`, then
switch it on. The VisionFive's script has no `--power`: it needs the board at `gsh>`, or stopped at U-Boot's prompt with
`--at-prompt`.

| Machine | Before the first time | In the machine |
|---|---|---|
| Raspberry Pi 2 | Prepare the card: [`pi2-deploy.md`](pi2-deploy.md) | That card. It does not boot without the PC |
| Raspberry Pi 4 | Change its boot order once: [`pi4-netboot.md`](pi4-netboot.md) | No card, or the card starts instead |
| VisionFive 2 Lite | Nothing | Its card, for the device tree. A plain reboot starts the card |
| HP T630 | Network boot on, in its setup | USB stick out, or the stick starts instead |
| Dell Wyse 5070 | Network first in Boot Sequence, Secure Boot off | Nothing |
| Lenovo ThinkPad X201 | Nothing was needed | Its Windows disk; see below |

**The ThinkPad's disk holds Windows.** Godspeed sees a disk that is not its own and leaves it alone. Never use `force` with `drives` on
it. `--power --no-serial` keeps the script from typing on whichever machine the console has open.

## Without network boot

| Machine | How |
|---|---|
| Raspberry Pi 2, Pi 4 | Card in the PC: `powershell -File scripts/deploy_pi.ps1 -Board <board> -Drive <letter>` |
| VisionFive 2 Lite | Card in the PC, from an elevated window: `pwsh -File scripts/deploy_visionfive.ps1` |
| The PCs | Write `build/os-usb.img` to a USB stick, as a raw image |

## When something is wrong

| What you see | What to do |
|---|---|
| `one is open already` | Close the other console window |
| `cannot open COM4` | Close any other terminal program using it; then unplug the adapter and plug it in again |
| The port is open, and no text | Is this the cable of the machine you mean? Then press Enter |
| The script waits and nothing asks | Is the network cable in, and is the machine trying the network? Try `--power` |
| The ThinkPad shows nothing before Godspeed starts | Expected: its BIOS does not write to that serial port |
