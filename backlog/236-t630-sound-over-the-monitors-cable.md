# 236. T630: sound over the monitor's cable

**Status: OPEN - to be tried with somebody at the screen.** The T630 has two sound controllers. 00:09.2 is the headphone socket and speaker, and `audio-driver` drives
it. 00:01.1, `1002:9840`, sends sound along with the picture, and nothing drives it.

Read from the graphics chip on 2026-12-31 (`backlog/fixed/233`): the way out that is on runs in the DVI way, which carries a picture and no sound. So the sound controller
alone is not enough. The graphics chip has to be moved to the HDMI way, given the clock for the sound, and made to tell the monitor what is coming.

That changes the running picture's own set-up, on the machine's only screen, and a mistake is a black screen until the next start. So it wants somebody watching.

**2027-01-01: the monitor takes it.** The second block of what the monitor says of itself gives two channels of plain sound (`carrizo-display` 0.3.4 logs it). Its check byte is wrong, the
same at every reading, over a list that is in order; Linux takes such a block too. So what is missing is on the T630's side alone, in this order:

1. The way out is moved from DVI to HDMI, and given the sound's clock and the lines that tell the monitor what comes. This is the step that can lose the picture.
2. `audio-driver` runs a second time, for 00:01.1, and learns that a way out may be a monitor's cable and not a socket.
