# Random numbers for keys

**Status: BUILT 2026-12-31.** `backlog/fixed/224`. The service is `services/random`, a program asks it through `gs::random`, and `random status` shows
where its numbers come from.

## 1. Why a service

A key is only as good as the number it is made from. Until now every program that made one asked the kernel for the processor's generator and refused to go on
without it. The ThinkPad X201's processor (2010) has none, so nothing that encrypts worked there: the package registry, `download` from an `https` address,
`serve secure`, an upgrade that hands over its state.

A simple machine may have neither a generator in its processor nor a security chip. So the answer is not one more device. It is a program that gathers from
whatever there is, mixes it, and says when it is not enough.

It is a service because what is enough is a judgement, and the kernel makes none (CLAUDE.md 26.10). The kernel gives out the processor's words, as before
(InspectKernel query 19).

## 2. Who may ask

Whoever holds a send capability to `random`: `ipc_send = ["random"]` in a contract. Today that is the package manager, `serve`'s program, the USB WiFi driver, and
the supervisor and the shell by name. The service itself holds nothing and sends to nobody: every key on the machine is made from what it gives out.

    let key: [u8; 32] = gs::random::bytes(&ctx)?;

**When there is not enough, the answer is an error, and there is no weaker substitute.** A key made from the clock works as well as a good one until somebody
guesses it. A day has 86,400 seconds, and everybody knows roughly what time it is.

## 3. What is mixed, and what counts

Everything is hashed into one 32-byte secret with SHA-256, so a poor source cannot spoil a good one. What is given out is hashed out of that secret, and the
secret is then moved on, so numbers given out say nothing about the ones before or after.

| Source | Counted for |
|---|---|
| The processor's generator, where the kernel has one to ask | 256 bits for eight words, unless it says one thing over and over |
| Timing: 16,384 small walks through memory, each timed in processor ticks | 512 bits when it passes its check, nothing when it does not |
| What a driver of a hardware generator offers (`gs::random::offer`) | nothing |

Nothing is given out until 256 bits are counted. Every request mixes in fresh timings and words too.

**An offer is counted for nothing** because the service cannot tell a generator from a program that says it has one. It can only make the numbers better: whoever
offers does not know the secret it is hashed with.

## 4. Is the timing unpredictable?

It cannot be proved, only looked at. The same work takes a slightly different number of ticks each time, because of the memory, the interrupts and the other cores.
Measured 2026-12-31 with a throwaway program, 16,384 samples a run, in 4 to 19 milliseconds. The figures are the bits a sample is worth against somebody who
always says the likeliest value, by the simple estimators of NIST SP 800-90B:

| Machine | Steps in the walk | Commonest value | Worst of the other predictors |
|---|---|---|---|
| ThinkPad X201 | 64 | 1.8 | 1.19 |
| ThinkPad X201 | 4 | 1.68 | 0.81 |
| HP T630 | 64 | 5.91 | 3.49 |
| HP T630 | 4 | 1.08 | 0.59 |

So the 64-step walk is worth about a bit or more on both. It is counted for **a thirty-second part of a bit**.

**The check at every start** (`services/random/src/health.rs`) fails a source in which one value is more than half of any 512 samples, which repeats itself at any
distance up to 32, or which is worth less than a whole bit by those two measures. A clock that counts slowly sees no difference in a short walk, so walks of 512
and 4,096 steps are tried next. A machine that fails all three goes on refusing, says so in the log, and tries again every ten seconds.

**What this does not promise (CLAUDE.md 26.7).** The check catches a source that is stuck or repeats. It cannot catch one that only looks irregular, and a program on
the same core can influence some of what is timed. That is why so little is counted.

## 5. The security chip

A PC's security chip (a TPM) has a generator of its own. The X201's is a version 1.2 chip from STMicroelectronics, at the address its specification fixes, `0xFED40000`,
and on no bus. So the kernel has one more device kind, `security_chip`:

- **It exists** where the firmware says so: a `TCPA` table, or a `TPM2` table that names these registers as the way to speak to it.
- **Its driver is given** the first of the chip's five pages. No DMA, no interrupt, no system call, no privilege.
- **What the kernel knows of it** is that address and those tables. What a command is, is the driver's.

The driver is a package, in the laptop's own repository. It asks for random numbers and offers them here every five minutes. It sends nothing that changes what the
chip keeps.

**On the X201** (2026-12-31) the chip is enabled and answers: 68 offers in one session. The service was ready without it, from timing alone, at 5.35 bits a sample.

**A driver of this kind is trusted with the whole chip.** The page it is given takes every command, and the chip holds keys and a record of how the machine started. The
operator approves that when the package is installed, as for any driver.

## 6. The generator inside an AMD processor

AMD puts a security processor of its own inside its processors, and that has a generator too. On the HP T630 (00:08.0, `1022:1578`) a package reads it and offers 128 bytes every
five minutes (`backlog/fixed/237`). It is a PCI device like any other, so the kernel has no kind for it. The T630's processor also has the generator that the kernel asks, which
is counted; this one, being offered, is not.

## 7. Not built, and why

- **A seed kept in a file**, mixed in at the next start. Anybody who may use `fs` could read it, and two machines started from one copied image would share it.
- **Events from outside**, when a key was pressed or a frame came in. Somebody on the same network can see some of them, and timing alone was enough on the machines measured.
- **`remote`** still asks the hardware alone: the library it uses asks for numbers through a hook that is given no context. On a machine without a generator it refuses, as before.
