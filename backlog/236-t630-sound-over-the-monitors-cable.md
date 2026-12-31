# 236. T630: sound over the monitor's cable

**Status: OPEN - to be tried with somebody at the screen.** The T630 has two sound controllers. 00:09.2 is the headphone socket and speaker, and `audio-driver` drives
it. 00:01.1, `1002:9840`, sends sound along with the picture, and nothing drives it.

Read from the graphics chip on 2026-12-31 (`backlog/fixed/233`): the way out that is on runs in the DVI way, which carries a picture and no sound. So the sound controller
alone is not enough. The graphics chip has to be moved to the HDMI way, given the clock for the sound, and made to tell the monitor what is coming.

That changes the running picture's own set-up, on the machine's only screen, and a mistake is a black screen until the next start. So it wants somebody watching.
