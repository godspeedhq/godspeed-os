# 237. T630: the security processor

**Status: FIXED 2027-01-01.** `hardware` lists 00:08.0, `1022:1578`, as `encryption`. It is the processor inside AMD's processor that checks the firmware.
The package `godspeed/carrizo-security`, in the laptop's repository, drives it for the random numbers its generator makes.

## It was closed as not required, and that was wrong

On 2026-12-31 this entry said that Linux's driver does not list this chip, that AMD had published nothing for it "that was found", and so that it was left alone.
The search behind that was not a proper one. What there is:

- AMD's own manual for these processors is public (50742, "BKDG for AMD Family 15h Models 60h-6Fh"). It names the security processor and describes the unit it is part
  of in a paragraph. It has no section for 00:08.0 and none of its registers.
- coreboot drives the same device, `1022:1578`, on the next processor of the family (`soc/amd/stoneyridge`), through a mailbox for firmware. Its commands are in a document
  that AMD gives under an agreement only. They tell the processor about sleep and start-up, and nothing here sends one.
- Linux's `ccp` driver has the chip before it, `1022:1537`, with its registers at 0x20000 in its third window.

So the registers of the older chip were read on this one, and never written, to see if they hold.

## What the T630 answered

| Read | Answer |
|---|---|
| The window | 0x100000 bytes |
| Random numbers, 1000 reads | none 0, none all ones, none the same as the one before, 16169 of 32000 bits set |
| Queues for encryption | none (0x00000000) |

The generator works. The encryption engine has no queue that a system may use, so there is nothing to drive there, and GodspeedOS encrypts on the main processor.

## What the driver does

Every five minutes it reads 128 bytes, checks that they change, and offers them to `random`. That mixes them into what every key is made from and counts them for nothing
(`docs/random-numbers.md`, 3), so a bad generator can spoil no key. The driver writes no register and asks for no DMA. `random status` on the T630 then says `offered 2 time(s)`.

What it does not show: that the numbers are good. A count of bits cannot say that, which is why they are counted for nothing.

Found on the way: `hardware <device>`, for a device that nothing drives, said that its host does the work. It now says nothing of a driver there.
