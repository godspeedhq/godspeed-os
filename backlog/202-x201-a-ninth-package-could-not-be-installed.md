# 202. X201: a ninth package could not be installed

**Status: OPEN - fixed in code 2026-12-30.** Part of `backlog/178`.

## What was seen

With a driver for its keyboard, fan, battery, network, WiFi, Bluetooth and fingerprint reader, the laptop had seven packages, and the first command that asks one
of them was the eighth. The next:

```
supervisor: installed godspeed/fingerprint 0.1.2 NOT started: 8 packages are installed already, the most this machine runs
```

## What was done

- **32 packages**, from 8. The list of them has room for 32 of the longest names, and is still written in one message, so a power cut leaves the old list or
  the new one. It was 1 KiB. The supervisor's answer to "what is installed", which every command typed is looked up in, has the same room.
- The refusal of a package whose requirement is installed in another version said to upgrade the requirement, also when that was the newer of the two. It now
  says to upgrade whichever is behind.

What bounds a machine after this is its 96 IPC endpoints: this laptop had 62 free with everything above running, and a utility holds one only while it runs.
