# 203. X201: the webcam

**Status: FIXED 2026-12-31. The camera takes a picture, and one was looked at.** Part of `backlog/178`.

The camera in the laptop's lid is `17ef:4816`, high speed, of the USB video class. Two packages in the X201 repository: `thinkpad-webcam`, the driver, and
`webcam`, the command that shows which camera it is and every way it can take pictures.

## What stood in the way

A camera describes itself in one answer. A USB device sends its configuration from the start or not at all, and a host gave a driver at most 256 bytes of a
control transfer. `ehci` now gives 3584, which is what fits one message (`gs::driver::bus::wire::CONTROL_IN_MAX`). `xhci` and `dwc2` still give 256, and
answer `BadRequest` past that. Their boards are packed away.

## On the laptop, 2026-12-30

```
thinkpad-webcam: ready, "Integrated Camera" on ehci, 16 ways of taking pictures

FORM     WIDTH  HEIGHT  A_SECOND
YUY2       640     480        30
YUY2      1600    1200         5
MJPEG      640     480        30
MJPEG     1600    1200        15
```

Four of the sixteen. The camera compresses the picture itself in the second form, and so sends the largest three times as often.

## Pictures, 2026-12-31

A camera sends its pictures over isochronous transfers: a place in every microframe, and no second try. `ehci` had no such thing. It now keeps a ring of 128
frames in its periodic schedule for one device at a time and collects what came; the driver asks for it in lots of up to 64 KiB
(`UsbDevice::stream_start`, `stream_in`, `stream_stop`; `services/ehci/src/stream.rs`). The kernel did not change. `ehci`'s contract asks for 640 KiB to
share with the controller where it asked for 64.

| Command | What it does |
|---|---|
| `webcam` | which camera, and its 16 ways of taking pictures |
| `webcam test` | takes one picture, checks that it is whole, wipes it |
| `webcam take to /<file>.jpg` | takes one and keeps it in a file that is not there yet |

```
picture   MJPEG, 640 by 480, 33105 bytes
result    whole, and wiped: it was not kept, shown or sent
camera    on for 2421 ms, off now
lost      0 packets, and 0 damaged
```

- Nine pictures were asked for in a row and nine came whole. The first said that 528 packets were lost: the ring was started before the camera had taken its
  setting, and what passed meanwhile was counted. It starts after, now.
- One picture was kept, sent to another machine with `serve` and looked at: a picture, dark and soft.
- **The driver was killed while the camera was on.** The host found that nobody collected and turned the camera off, and the new driver was ready at once:
  `ehci: nobody collects the stream any more - stopped`. Had it lived, 2 seconds without a request do the same.

- **60 rounds of `chaos max-carnage all-services`** killed the USB hosts and every driver package on the laptop again and again. All eleven packages were
  running afterwards, and the next picture came whole.

The host puts the camera in its sending setting and takes it out again, not the driver, so that a dead driver leaves no camera on.

## What this does not do

- More than 2048 bytes a microframe. The camera asked for 3060 and was given a setting of 1936, which is enough for a compressed picture of 640 by 480.
- `xhci` and `dwc2` carry no streams, and still give 256 bytes of a control transfer.
- A better picture, a choice of size, or moving pictures: `backlog/231`.
