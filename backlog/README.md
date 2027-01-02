# backlog/

Open work that is **recorded rather than closed** (CLAUDE.md 26.7), one file per item, and the index of all of
them. CLAUDE.md is law, `docs/` is reasoning, `audits/` is evidence; this folder is what is still open, and the
only place an item's status lives. A design note may explain an item; it links here rather than restating it.
A limitation that is the current law of the system (CLAUDE.md 6.1's backend-conditional recovery, for example)
stays in CLAUDE.md and is not a backlog item.

## Rules for an entry

- **It earns a file** when it is real, evidenced and not being fixed now. It carries its **evidence** (a log line,
  a measurement), **what is ruled out**, and **the next concrete step**.
- **A status line** in its first 12 lines: `**Status:` with OPEN, CLOSED, RESOLVED or FIXED in capitals.
- **One number space** across this folder, `fixed/` and `not_required/`; a new entry takes the next number after
  the highest. A citation is `backlog/NN`, `backlog/fixed/NN` or `backlog/not_required/NN`.
- **Nothing is deleted.** A fixed item moves to `fixed/` with its number and gains its post-mortem, which is
  often worth more than the item was. One that is fixed but still owes something (a hardware card, a residual)
  stays here until that is done. One no longer needed (a deferral nothing pulled, a duplicate, a premise gone)
  moves to `not_required/` with its status saying why.
- **Work on the ThinkPad X201** (from 179 on) starts its title with `X201:` and names `backlog/178`, the entry it is part of.
- **Every entry is linked below.** `scripts/backlog_check.py` (in every `osdev build`) fails on an entry this
  index does not link, a number used twice, or a missing status line.

## Open

- [4](04-serial-splice.md) The kernel splices one log line into another under load
- [13](13-ehci-holds-core-when-unplugged.md) EHCI holds a core while a device is unplugged, and xHCI `Enable Slot` timeouts
- [22](22-pi4-display-blanked-while-the-system-stayed-up.md) Pi 4: the display went blank during `selfcheck` while the system stayed fully alive
- [23](23-recorder-crashed-and-selfcheck-did-not-notice.md) `recorder` jumped to address 0, and four `selfcheck` assertions passed while it was dead
- [24](24-adversarial-faults-run-on-one-port.md) The adversarial fault tests (CLAUDE.md 22) have only ever run on x86-64, under QEMU
- [25](25-pci-selector-layout-is-packed-above-the-kernel.md) `hw-enumerator` bit-packs a hardware config selector, which is the kernel's job
- [28](28-listener-release-is-the-client-s-job.md) A listener's port is released by the CLIENT, and sometimes is not
- [32](32-the-fs-suites-run-in-no-gate.md) The `fs` suites run in no gate, and two of them were red
- [34](34-no-non-x86-port-can-reach-a-disk-in-qemu.md) No non-x86 port can reach a disk in QEMU, so storage is testable on one architecture
- [35](35-six-copies-of-the-service-list-and-no-two-agree.md) Six copies of "the services", and no two of them agree
- [38](38-tab-completion-of-a-file-path-times-out-about-one-run-in-three.md) Tab completion of a file path times out about one run in three, and takes the next case with it
- [43](43-fs-all-is-not-reproducible-on-a-loaded-host.md) `fs-all` is green, and not REPRODUCIBLY green on a loaded host
- [46](46-resource-invoke-has-no-reply-matched-form.md) Resource capability invocation has no bounded, correlated reply
- [49](49-five-wedge-detectors-halt-the-machine-on-lateness.md) Five wedge detectors halt the machine on LATENESS, and cannot tell it from a fault
- [50](50-nic-driver-read-100-percent-on-the-t630.md) `nic-driver` read 100% CPU on the T630
- [53](53-the-build-workflow-is-four-months-stale.md) `build.yml` is four months stale, and fails to BUILD rather than failing to RUN
- [61](61-the-process-friction-the-first-dogfood-feature-measured.md) The process friction the first dogfood feature measured
- [62](62-the-shell-suite-varies-between-zero-and-six-failures.md) `osdev test shell` varies between 0 and 6 failures on the same binary
- [64](64-the-wifi-driver-does-not-answer-a-group-key-rekey.md) The wifi driver does not answer a group-key rekey, so the link drops at the access point's rekey interval
- [68](68-after-826-chaos-rounds-and-a-kill-all-services-the-pi4-display-went-black.md) After 826 rounds of chaos and a `kill all-services`, the Pi 4's display went black and the console's paint took 595 ms
- [71](71-a-v1-compatibility-promise-is-not-credible-yet-and-the-path-to-one.md) A v1 "no breaking changes" promise is not credible yet - and the path to one: reshape, freeze, gate, soak
- [78](78-a-device-behind-the-wyse-usb3-hub-wedges-the-xhci-command-ring.md) A device behind the Wyse's USB3 hub wedges `xhci`'s command ring, and the keyboard is lost until a root port changes
- [90](90-adversarial-verification-and-executable-commandments.md) Adversarial verification of the kernel, and the commandments made more executable
- [93](93-downloads-are-not-yet-at-the-speed-of-the-link.md) Downloads are not yet at the speed of the link: what is left on the radios, the RTL8168 and `download`
- [104](104-miscis-certification.md) MISCIS and supervisor certification readiness: make the trusted base independently assessable (post-v1, zero-cost first)
- [112](112-the-package-registry-s-address-cannot-change.md) The package registry's address cannot change, and the default one carries a personal name
- [125](125-main-does-not-require-the-code-owners-review.md) `main` does not require the code owner's review: `CODEOWNERS` asks, nothing enforces
- [141](141-a-broken-download-starts-again-from-nothing.md) A broken download starts again from nothing, and is not retried
- [133](133-the-tcp-windows-were-the-limit-again.md) The TCP windows were the limit again once the upload was fixed: a 256 KiB send ring and a 1 MiB receive window
- [148](148-a-machine-cannot-be-logged-in-to-from-another.md) A machine cannot be logged in to from another: `remote`, over SSH (after v1)
- [150](150-trying-a-new-kernel-needs-a-card-or-stick-swap.md) Trying a new kernel or supervisor needs a card or stick swap
- [153](153-tab-stops-completing-deeper-in-a-command.md) Tab stops completing deeper in a command, file paths above all (very low priority)
- [160](160-a-wifi-dongle-killed-mid-start-stays-dead-until-a-reboot.md) A WiFi dongle whose driver is killed while starting it stays dead until a reboot
- [155](155-chaos-proves-only-that-the-kernel-survived.md) `chaos` proves only that the kernel survived: no work under the storm, no verdict, no stuck service
- [171](fixed/171-a-quiet-cable-loses-the-frame-that-breaks-the-silence.md) A quiet cable lost the frame that broke the silence: FIXED, the receiver is restarted only when frames arrive and do not land
- [172](fixed/172-asking-the-time-held-up-every-download-on-x86.md) Asking the time held up every download on x86: FIXED, the kernel gives its last answer again for up to 10 ms
- [173](fixed/173-the-wyse-s-network-card-lost-most-of-its-first-packets.md) The Wyse's network card lost most of its first packets after a boot: FIXED, the receive settings go in before the receiver is on
- [187](fixed/187-x201-dir-put-a-long-name-out-of-line.md) X201: `dir` put a long name out of line: FIXED
- [188](fixed/188-x201-a-changed-driver-of-the-same-version-ran-the-old-one.md) X201: a changed driver of the same version ran the old one: FIXED
- [189](fixed/189-x201-nothing-showed-the-battery-the-lid-or-the-heat-on-every-machine.md) X201: nothing showed the battery, the lid or the heat on every machine: FIXED
- [186](fixed/186-x201-a-packages-long-name-did-not-fit-two-tables.md) X201: a package's long name did not fit two tables: FIXED
- [185](fixed/185-x201-tab-did-not-complete-about-sbom.md) X201: Tab did not complete `about sbom`: FIXED
- [183](fixed/183-x201-the-console-scrolls-slowly.md) X201: the console scrolls slowly: FIXED
- [184](fixed/184-x201-restart-core-is-not-used-for-a-package.md) X201: `restart` with a core was not used for a package
- [182](fixed/182-x201-a-key-could-not-be-trusted-on-a-new-disk.md) X201: a key could not be trusted on a new disk: FIXED
- [181](fixed/181-x201-a-driver-could-not-be-put-on-a-machine-with-no-network.md) X201: a driver could not be put on a machine with no network: FIXED
- [180](fixed/180-x201-network-boot-waited-for-a-card-with-no-address.md) X201: network boot waited for a card with no address: FIXED
- [179](fixed/179-x201-network-boot-gave-up-on-a-machine-that-was-restarting.md) X201: network boot gave up on a machine that was restarting: FIXED
- [177](fixed/177-the-pi-4-s-serial-text-stopped-until-a-key-was-pressed.md) The Pi 4's serial text stopped until a key was pressed, and lost rows: FIXED
- [176](fixed/176-the-iommu-refused-the-network-card-its-own-memory.md) The IOMMU refused the network card its own memory: FIXED, the kernel no longer switches its coherent bit off
- [178](178-a-thinkpad-x201-is-to-be-fully-supported-from-outside.md) A ThinkPad X201 is to be fully supported, from outside the tree
- [190](fixed/190-x201-a-packages-network-driver-gave-the-machine-no-network.md) X201: a package's network driver gave the machine no network: FIXED
- [191](191-x201-a-usb-driver-can-reach-the-other-devices-on-its-controller.md) X201: a USB driver can reach the device another driver was given, if both are on one controller
- [192](fixed/192-x201-the-columns-of-observe-did-not-line-up.md) X201: the columns of `observe` did not line up with their headings: FIXED
- [193](fixed/193-x201-no-usb-device-answers-on-its-controllers.md) X201: no USB device answers on its controllers: each transfer descriptor needed more room, and a queue was cleared while the controller read it: FIXED
- [194](194-x201-sound.md) X201: sound
- [195](195-x201-every-usb-socket.md) X201: every USB socket, on both controllers
- [208](208-a-usb-package-turned-down-a-host-newer-than-itself.md) A USB package turned down a host newer than itself
- [211](211-a-driver-that-asks-for-more-memory-than-its-first-start-is-refused.md) X201: a driver that asks for more memory than at its first start is refused
- [212](212-one-loss-slows-an-upload-for-seconds.md) One loss slows an upload for seconds
- [220](220-a-busy-service-keeps-a-program-off-its-core.md) A busy service keeps a program off its core
- [221](221-a-gigabit-cable-carries-a-tenth-of-what-it-could.md) A gigabit cable carries a tenth of what it could
- [225](225-nothing-makes-a-file-of-a-given-size.md) Nothing makes a file of a given size
- [226](226-no-file-larger-than-116-mb-can-be-made.md) No file larger than about 116 MB can be made
- [231](231-x201-more-from-the-webcam-and-bluetooth-commands.md) X201: more from the `webcam` and `bluetooth` commands
- [230](230-x201-fn-keys-and-the-keyboard-light.md) X201: the blue Fn keys, and the light over the keyboard
- [236](236-t630-sound-over-the-monitors-cable.md) T630: sound over the monitor's cable
- [235](235-a-command-for-whichever-driver-the-machine-has.md) A command for whichever driver a machine has
- [234](fixed/234-t630-temperature-and-memory-sticks.md) T630: how hot it is, and what its memory sticks are: CLOSED
- [228](228-x201-usb-memory-sticks.md) X201: USB memory sticks
- [227](227-x201-three-beeps-over-and-over-from-the-speaker.md) X201: three beeps, over and over, from the speaker
- [222](222-a-late-answer-from-the-network-driver-is-taken-for-another.md) A late answer from the network driver is taken for the answer to something else
- [219](219-files-given-to-another-machine-go-unencrypted.md) Files given to another machine go unencrypted
- [218](218-a-machine-cannot-give-its-files-to-another.md) A machine cannot give its files to another
- [196](196-x201-sending-a-capability-waits-and-an-answer-is-matched-by-a-byte.md) X201: a capability cannot be sent without waiting, and a request through one finds its answer by a byte
- [197](197-x201-wifi.md) X201: WiFi
- [199](fixed/199-x201-a-utility-that-takes-a-while.md) X201: a utility that takes a while was ended after 5 seconds: FIXED
- [245](245-nothing-says-which-package-drives-a-device.md) Nothing says which package drives a device
- [248](248-spawn-storm-starts-one-task-and-calls-it-the-ceiling.md) `chaos spawn-storm` starts one task and calls it the ceiling: OPEN
- [244](244-a-storm-s-spawns-can-all-be-refused-with-no-reason-seen.md) A storm's memory-pressure spawns can all be refused, and the reason is not seen
- [250](fixed/250-x201-a-bar-for-the-brightness-keys.md) X201: a bar for the brightness keys, and for what has a most: FIXED
- [251](fixed/251-x201-the-laptops-picture-on-the-docks-monitor.md) X201: the laptop's picture on the dock's monitor: FIXED
- [252](fixed/252-x201-displays-by-number-and-a-turned-one.md) X201: displays by number, their margin, and one that is turned: FIXED
- [249](fixed/249-x201-larger-text-by-its-key.md) X201: larger text on the screen, by its own key: FIXED
- [247](fixed/247-plain-hardware-did-not-fit-a-screen.md) Plain `hardware` did not fit a screen: FIXED
- [246](fixed/246-records-had-no-toml-and-paginate-did-nothing-without-saying-so.md) Records had no TOML, and `paginate` did nothing without saying so: FIXED
- [243](fixed/243-how-the-machine-is-doing-was-in-about-and-not-in-hardware.md) How the machine is doing was in `about`, and not in `hardware`: FIXED
- [242](fixed/242-the-sound-test-blamed-the-driver-for-what-qemu-dropped.md) The sound test blamed the driver for sound QEMU had dropped: FIXED
- [224](fixed/224-x201-no-random-numbers-so-no-secure-connections.md) X201: no random numbers, so no secure connections: FIXED
- [241](fixed/241-net-says-nothing-of-the-link-with-no-card.md) `net` said nothing of the link on a machine with no network card: FIXED
- [240](fixed/240-the-shell-outgrew-the-largest-image-the-supervisor-holds.md) The shell outgrew the largest image the supervisor holds: FIXED
- [239](fixed/239-hardware-compare-read-the-old-columns.md) `hardware compare` read the report by its old columns: FIXED
- [238](fixed/238-packages-past-the-thirty-second-were-left-out.md) Packages past the thirty-second were left out: FIXED
- [233](fixed/233-t630-graphics.md) T630: which monitor is connected: FIXED
- [229](fixed/229-x201-hardware-says-no-driver-for-parts-a-package-drives.md) X201: `hardware` says "no driver" for parts an installed package drives: FIXED
- [232](fixed/232-x201-the-management-engine-link.md) X201: the link to the management engine: FIXED
- [200](fixed/200-x201-bluetooth.md) X201: Bluetooth: FIXED
- [201](fixed/201-x201-fingerprint-reader.md) X201: the fingerprint reader: FIXED
- [202](fixed/202-x201-a-ninth-package-could-not-be-installed.md) X201: a ninth package could not be installed: FIXED
- [203](fixed/203-x201-webcam.md) X201: the webcam: FIXED
- [205](205-x201-graphics.md) X201: the graphics chip, its outputs and the brightness: OPEN
- [253](fixed/253-ctrl-plus-and-minus-change-the-size-of-the-text.md) Ctrl with + and - changes the size of the text: FIXED
- [256](256-nothing-says-which-packages-are-official.md) Nothing says which packages are official: OPEN
- [257](fixed/257-the-screen-shows-a-question-mark-for-an-arrow.md) The screen shows a question mark for an arrow: FIXED
- [258](258-the-screen-shows-plain-ascii-and-one-style.md) The screen shows plain ASCII, and one style: OPEN
- [254](fixed/254-an-installed-driver-has-nowhere-to-keep-a-setting.md) An installed driver has nowhere to keep a setting: FIXED
- [255](fixed/255-settings-that-are-forgotten-at-a-restart.md) Settings that are forgotten at a restart: FIXED
- [259](fixed/259-the-scrollback-is-small.md) The scrollback is small: FIXED
- [260](fixed/260-a-utility-that-speaks-at-once-is-taken-for-refused.md) A utility that speaks at once is taken for refused: FIXED
- [261](fixed/261-a-driver-for-a-device-the-machine-has-not-got.md) A driver for a device the machine has not got fails with `InvalidArgument`: FIXED
- [262](262-one-utility-many-drivers.md) One utility cannot ask whichever driver the machine has: OPEN
- [264](fixed/264-a-terminals-answer-is-taken-for-keys.md) A terminal's answer is taken for keys: FIXED
- [265](fixed/265-a-full-screen-view-draws-for-every-key.md) A full-screen view draws a page for every key waiting: FIXED
- [266](fixed/266-scrolling-by-a-line-sends-a-page.md) Scrolling by a line sends a whole page: FIXED
- [267](fixed/267-hardware-says-no-driver-for-the-kernels-own-serial-port.md) `hardware` says no driver for the serial port the kernel uses: FIXED
- [268](fixed/268-hardware-answers-who-drives-it-in-the-state-column.md) `hardware` says who drives a device in the wrong column, and has no list of drivers: FIXED
- [269](fixed/269-no-way-to-drop-repeats.md) No way to drop repeats from a list (`unique`): FIXED
- [270](270-two-cores-stopped-during-a-chaos-run-in-qemu.md) Two cores stopped during a chaos run, in QEMU, once: OPEN
- [271](271-a-usb-stick-makes-no-sound.md) A USB stick, a keyboard and a mouse make no sound when they are plugged in: OPEN
- [273](273-x201-the-card-reader-does-not-show-itself.md) X201: the card reader does not show itself: OPEN
- [274](fixed/274-about-sbom-leaves-out-installed-drivers.md) `about sbom` leaves out what was installed: FIXED 2027-01-01
- [276](276-a-stick-from-another-system-cannot-be-read.md) A stick from Windows, a Mac or a camera cannot be read, and is called "not formatted": OPEN
- [282](282-several-drives.md) Several drives: names from the hardware, one in use, and what each holds
- [284](284-a-served-folder-used-as-a-drive.md) A folder served by another GodspeedOS machine, used as a drive
- [285](285-there-are-no-users-yet.md) There are no users yet: a person is a folder and a set of capabilities
- [286](286-one-refused-read-by-the-t630s-network-card-at-start.md) T630: the network card makes one read that the IOMMU refuses, at each start
- [289](fixed/289-a-pc-whose-own-clock-is-wrong-kept-the-wrong-time.md) a PC whose own clock is wrong kept the wrong time, and said it was the network's
- [287](fixed/287-a-machine-held-still-was-taken-for-a-stuck-core.md) a machine held still from outside was taken for one with a stuck core, and stopped
- [283](fixed/283-the-prompt-does-not-say-that-you-are-on-another-drive.md) The prompt does not say that you are on another drive
- [281](fixed/281-an-installed-utility-did-not-say-its-version.md) An installed utility did not say its version
- [277](277-x201-the-movement-sensor.md) X201: the movement sensor: OPEN, designed
- [280](fixed/280-a-confined-device-may-skip-the-processors-caches.md) A confined device may skip the processor's caches
- [237](fixed/237-t630-security-processor.md) T630: the security processor: FIXED 2027-01-01
- [279](fixed/279-the-pi-2-image-no-longer-fits.md) The Pi 2's image no longer fits below the services: CLOSED
- [278](fixed/278-riscv64-a-pci-drivers-registers-began-four-bytes-in.md) RISC-V: a PCI driver's registers began four bytes in: FIXED 2027-01-01
- [263](fixed/263-a-dying-driver-could-take-the-stick-bus-back.md) T630: a driver being killed could take the memory sticks' bus back: FIXED
- [204](fixed/204-x201-a-package-that-needs-a-usb-driver-was-not-started-at-boot.md) X201: a package that needs a USB device's driver was not started at boot: FIXED
- [206](fixed/206-a-small-register-window-began-at-its-page.md) a register window smaller than a page began at the start of the page
- [207](fixed/207-x201-memory-sticks.md) X201: which memory is in the slots
- [209](fixed/209-nothing-on-screen-says-a-usb-device-was-plugged-in.md) Nothing on the screen says a USB device was plugged in
- [210](fixed/210-the-test-suites-took-too-long.md) The test suites took too long
- [213](fixed/213-the-prompt-takes-one-command-a-line.md) The prompt takes one command a line
- [223](fixed/223-a-download-cut-short-is-filled-up-with-zeros.md) A download cut short is filled up with zeros
- [217](fixed/217-a-frame-to-send-waits-for-an-answer-each-time.md) A frame to send waits for an answer each time
- [216](fixed/216-plain-text-has-no-columns-and-no-replace.md) Plain text cannot be given columns, or have words replaced
- [198](fixed/198-x201-a-package-past-the-thirty-second-could-not-be-installed.md) X201: a package past the thirty-second could not be installed: FIXED
- [175](fixed/175-a-laptop-has-no-com1-and-godspeed-stopped-there.md) A laptop has no COM1, and Godspeed stopped there: FIXED, with the console on Intel AMT's network serial port

## Fixed

Each file's name says what it was.

[1](fixed/01-placement-invalid-never-enforced.md) [2](fixed/02-single-core-support.md) [3](fixed/03-pi4-shell-stack-smash.md)
[5](fixed/05-pi2-clock-floor-never-persists.md) [6](fixed/06-kernel-ring-not-drainable.md)
[8](fixed/08-d3-assignment-vs-reenumeration.md) [11](fixed/11-ehci-bios-handoff.md)
[12](fixed/12-xhci-probe-blocks-input.md) [14](fixed/14-riscv64-port.md)
[16](fixed/16-riscv64-chaos-liveness-wedge.md) [17](fixed/17-riscv64-port-shared-surface.md)
[18](fixed/18-unsafe-audit-misses-the-sdk.md) [19](fixed/19-networking-does-not-recover-from-a-chaos-storm.md)
[20](fixed/20-audit-followups-code-and-config.md) [21](fixed/21-nic-backend-chosen-by-isa.md)
[26](fixed/26-visionfive-uboot-cannot-load-large-files.md)
- [174](fixed/174-a-pc-s-processor-stays-at-the-speed-its-firmware-chose.md) a PC's processor stays at the speed its firmware chose: FIXED 2027-01-01, on the X201 and the T630
- [272](fixed/272-x201-the-docks-dvd-writer.md) X201: the dock's DVD writer is not looked for: FIXED 2027-01-01, a disc is seen and read
- [275](fixed/275-busy-time-is-sampled-and-misses-message-work.md) busy time is sampled, and work that ends in a wait is missed: FIXED 2027-01-01
[29](fixed/29-the-wyse-tcp-big-that-never-left-the-shell.md)
[31](fixed/31-net-stack-blocked-48s-on-a-live-nic-driver.md)
[33](fixed/33-a-directory-listing-stops-at-one-block-and-says-nothing.md)
[36](fixed/36-selfcheck-second-run-races-events-persist-status.md)
[37](fixed/37-console-took-over-two-seconds-to-answer-a-scroll.md) [40](fixed/40-selfcheck-is-out-of-room.md)
[41](fixed/41-a-throwaway-shell-for-the-commands-that-cannot-detach.md)
[42](fixed/42-the-pi2-stick-accepted-the-flush-6-1-says-it-refuses.md)
[45](fixed/45-the-published-book-has-no-stdlib-section.md) [47](fixed/47-selfcheck-is-at-the-baked-script-ceiling.md)
[48](fixed/48-chaos-max-carnage-panicked-the-kill-path-bound.md)
[54](fixed/54-stack-fit-is-blind-on-a-frameless-binary.md)
[55](fixed/55-the-released-crates-carry-the-previous-version.md)
[56](fixed/56-fs-shouts-ten-times-about-an-expected-transient.md)
[57](fixed/57-the-flush-verdict-cannot-see-past-block-driver.md)
[58](fixed/58-a-camelcase-name-in-a-comment-is-invisible-to-the-gate.md)
[59](fixed/59-set-clock-is-a-capability-nothing-checks-and-a-log-line-that-blames-the-kernel.md)
[60](fixed/60-the-riscv32-size-study-stopped-compiling-and-the-doc-still-says-zero-errors.md)
[63](fixed/63-ehci-finds-the-t630-keyboard-then-loses-it-and-waits-forever.md)
[65](fixed/65-the-kernel-drops-a-message-for-a-blocked-receiver-whose-queue-is-full-and-says-ok.md)
[66](fixed/66-a-status-exchange-on-core-1-takes-its-whole-second-once-net-stack-polls.md)
[67](fixed/67-the-sdk-reclaims-a-reply-cap-slot-the-kernel-already-emptied.md)
[69](fixed/69-the-pi4-radio-does-not-survive-a-respawn-without-a-power-cycle.md)
[70](fixed/70-the-shell-cannot-tell-whose-late-reply-is-in-its-mailbox.md)
[72](fixed/72-pi4-tasks-fault-on-their-own-code-under-chaos.md)
[73](fixed/73-a-full-send-cap-cache-dropped-a-reacquired-peer-and-said-ok.md)
[76](fixed/76-pi2-hardware-rng-first-read-fails-and-is-now-fed-to-crypto.md)
[77](fixed/77-a-misplaced-cfg-gates-time-instead-of-block-driver.md)
[79](fixed/79-the-dongle-sometimes-joins-and-decrypts-nothing.md)
[80](fixed/80-code-defects-found-by-the-2026-10-09-audits.md)
[81](fixed/81-churn-verify-says-storage-unavailable-after-a-detached-churn.md)
[82](fixed/82-code-defects-found-by-the-2026-10-12-ask-audit.md)
[83](fixed/83-pi4-dongle-download-fault-leaves-the-xhci-bus-unaddressable.md)
[84](fixed/84-code-defects-found-by-the-second-2026-10-12-ask-audit.md)
[85](fixed/85-the-pi4-and-visionfive-pcie-xhci-window-is-not-sized-from-its-bar.md)
[88](fixed/88-nic-driver-probes-a-dead-wifi-usb-cap-once-a-second.md)
[89](fixed/89-waits-that-trap-the-user-without-q-quit.md)
[94](fixed/94-visionfive-core-takes-timer-interrupts-and-never-ticks.md)
[95](fixed/95-a-core-switched-into-a-task-pinned-to-another-core-once.md)
[96](fixed/96-a-cross-core-reply-to-the-bsp-never-reaches-its-receiver.md)
[97](fixed/97-an-intermittent-kernel-page-fault-at-rip-0-after-idle.md)
[98](fixed/98-dwc2-split-transactions-fail-for-a-low-speed-keyboard-behind-the-hub.md)
[99](fixed/99-the-prompt-did-not-come-back-after-chaos-on-the-visionfive.md)
[101](fixed/101-storage-never-came-back-after-a-storm-on-the-visionfive.md)
[102](fixed/102-the-privilege-table-was-not-tied-to-the-known-privileges.md) [103](fixed/103-the-licence-does-not-follow-the-architecture.md)
[105](fixed/105-the-gsh-language-runs-only-in-a-script.md) [106](fixed/106-every-key-appears-twice-after-an-app-closes.md)
[107](fixed/107-the-reply-cap-was-a-capability-only-below-the-whole-kernel.md)
[108](fixed/108-a-wakeup-could-be-lost-between-ipc-and-the-scheduler.md)
[109](fixed/109-memory-steps-were-not-tied-to-the-running-task.md)
[110](fixed/110-interrupt-life-was-not-one-for-one-with-spawn-and-death.md)
[111](fixed/111-the-handshake-model-was-not-joined-to-the-scheduler-model.md)
[113](fixed/113-a-registry-of-your-own-needs-the-official-worker.md)
[114](fixed/114-the-registry-settings-are-a-fixed-table-the-program-rewrites.md)
[115](fixed/115-only-one-registry-is-searched-at-a-time.md)
[116](fixed/116-the-registry-move-follows-machines-that-do-not-exist.md)
[117](fixed/117-a-requirement-could-come-from-another-registry.md)
[118](fixed/118-the-supervisor-did-not-ask-who-sent-a-command.md)
[120](fixed/120-the-registry-settings-were-edited-by-remembering-their-path.md) [121](fixed/121-who-can-hold-a-privilege-is-pinned-but-not-proved.md)
[122](fixed/122-who-can-send-to-a-service-is-not-proved-and-wired-peers-arrive-grantable.md)
[123](fixed/123-the-section-22-tests-and-the-lean-proofs-are-not-mapped.md)
[124](fixed/124-the-tools-were-reviewed-as-gently-as-the-library.md)
[126](fixed/126-there-is-no-guide-to-porting-a-driver-only-the-rule.md)
[128](fixed/128-one-core-or-many-the-same-system.md) [129](fixed/129-the-kernel-still-chose-devices-for-drivers.md) [130](fixed/130-the-kernel-still-made-five-small-choices.md) [119](fixed/119-there-is-no-way-to-measure-the-network-s-speed.md) [131](fixed/131-the-t630-xhci-would-not-reset-until-the-dongle-was-pulled.md) [132](fixed/132-an-upload-ran-at-9-kib-s-whatever-the-link.md) [134](fixed/134-the-wyse-double-faulted-half-a-second-into-chaos.md)
[86](fixed/86-a-client-sends-to-events-one-generation-late-after-a-kill-storm.md) [87](fixed/87-the-wyse-serial-echo-corrupts-what-was-typed.md) [138](fixed/138-godspeed-pm-stays-gpl-for-one-dependency-pin.md) [136](fixed/136-the-pi-4-s-radio-is-held-by-its-window-then-its-one-line-bus.md) [139](fixed/139-what-136-left-open-on-the-pi-4-s-network.md) [140](fixed/140-there-is-no-upload-utility.md) [144](fixed/144-a-storage-driver-adopted-without-its-disk-is-left-without-it.md) [145](fixed/145-an-upload-hands-over-one-kib-at-a-time.md) [142](fixed/142-a-resource-owner-is-not-told-its-last-capability-is-gone.md) [146](fixed/146-the-pi-4-s-cable-driver-restarts-with-its-ring-counts-at-zero.md) [143](fixed/143-a-driver-asked-for-while-the-bus-reporter-is-down-is-never-started.md) [147](fixed/147-a-respawned-supervisor-starts-a-driver-on-a-card-a-package-holds.md) [149](fixed/149-a-fix-to-one-built-in-service-needs-a-whole-new-image.md) [151](fixed/151-restart-says-it-failed-when-it-worked.md) [152](fixed/152-net-list-and-net-use-choose-the-link.md) [154](fixed/154-the-usb-wifi-dongle-is-slow-and-stops-on-a-busy-channel.md) [158](fixed/158-a-core-going-idle-could-install-a-dead-task-s-page-table.md) [157](fixed/157-one-core-and-is-it-fast-enough.md) [159](fixed/159-a-usb-driver-that-died-took-file-writes-with-it.md) [161](fixed/161-the-network-has-only-been-tried-on-a-good-link.md) [162](fixed/162-selfcheck-had-not-run-on-the-visionfive-s-latest-build.md) [165](fixed/165-ssh-from-a-script-gets-no-answer.md) [164](fixed/164-a-slow-wait-between-commands-would-crash-the-shell.md) [166](fixed/166-a-y-typed-early-answers-the-next-question.md)
[135](fixed/135-the-visionfive-s-radio-ran-at-400-khz-on-one-line.md) [137](fixed/137-the-pi-2-s-cable-takes-a-tenth-of-its-link.md) [169](fixed/169-selfcheck-ran-the-shell-off-its-stack-on-the-pi-4.md) [170](fixed/170-turning-the-keyboard-off-left-the-wifi-dongle-dead.md) [167](fixed/167-the-first-net-use-wifi-after-a-boot-is-refused.md) [156](fixed/156-net-hides-the-choice-while-the-cable-carries.md) [163](fixed/163-the-machine-cannot-say-what-it-is-made-of.md)
- [168](fixed/168-a-usb-device-cannot-be-turned-off-from-the-shell.md) A USB device cannot be turned off from the shell: `hardware <device> off` and `on`
- [288](fixed/288-a-stick-could-call-itself-the-next-drive.md) a stick could call itself the next drive in use
- [290](290-no-driver-for-an-nvme-disk.md) There is no driver for an NVMe disk
[75](fixed/75-one-directory-lists-the-same-name-twice.md) [127](fixed/127-a-pci-driver-package-cannot-name-its-device.md)
[214](fixed/214-after-a-restart-net-stack-opens-from-the-port-it-opened-from-before.md) [215](fixed/215-a-lost-syn-ack-was-never-sent-again.md)

## Not required

[7](not_required/07-events-remote-sink.md) [9](not_required/09-constrained-targets-and-sizing.md)
[10](not_required/10-ipc-efficiency.md) [44](not_required/44-commandment-viii-has-no-mechanised-check.md)
[52](not_required/52-the-shell-suite-flakes-on-sock-and-serve.md) [51](not_required/51-a-display-only-status-region-in-the-console.md)
[15](not_required/15-nic-rx-coverage.md) [27](not_required/27-silent-clock-fallback.md)
[30](not_required/30-chaos-flood-storm-xhci-flakes-under-host-load.md) [39](not_required/39-a-reset-that-is-a-spin-loop-on-two-more-arch-paths.md)
[74](not_required/74-on-every-board-image-the-last-services-spawned-get-no-reply-mailbox.md) [91](not_required/91-a-driver-is-replaced-cold-and-a-hot-handover-for-drivers-is-designed-not-built.md)
[100](not_required/100-drivers-that-still-poll-where-the-hardware-has-an-interrupt.md) [92](not_required/92-an-app-cannot-be-backgrounded-and-so-cannot-be-told-of-a-newer-version.md)
