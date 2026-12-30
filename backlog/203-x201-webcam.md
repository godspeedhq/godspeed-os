# 203. X201: the webcam

**Status: OPEN - the camera says how it takes pictures, 2026-12-30. It takes none yet.** Part of `backlog/178`.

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

## What is left

- Pictures. They come over isochronous transfers, which no host here carries: a slot in every frame, with no retry. `ehci` needs a periodic schedule of them,
  and a way to hand a stream to a driver that is not one message for each packet.
- Starting the camera is then its owner's to ask for, each time.
