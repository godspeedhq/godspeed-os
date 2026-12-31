# 252. X201: displays by number, their margin, and one that is turned

**Status: OPEN - built and tried by command 2026-12-31; a turned picture has not been looked at yet.** Part of `backlog/205`.

`display mirror on 3` meant "leave 3% free at each edge", and reads as "on display 3". Now a display has a number, and a percent has a word of its own.

```
NO  OUTPUT    STATE  SHOWS           MONITOR        LIKES      SIZE_MM    MARGIN  TURNED
1   built-in  on     1280x800        LP121WX3-TLC1  1280x800   261x163    -       -
2   VGA       off    -               -              -          -          -       -
3   port C    on     1 at 1920x1080  (a monitor)    3840x2160  1872x1053  3%      -
```

| Command | On the X201 |
|---|---|
| `display mirror on 3`, `display mirror off 3` | display 1's picture on display 3 too, and not |
| `display mirror on 3,4,5` | refused: there is no display 4 |
| `display mirror on 2` | refused: the driver sends nothing to VGA yet |
| `display margin 4 on 3` | 0 to 10 percent; 12 is refused |
| `display turn 180 on 3` | the chip reads the picture from its last point back, for display 3 alone. The registers say so |
| `display turn 90 on 3` | refused, with the reason |

A list is taken because another machine may have more. This chip has two pipes, one for each picture, and the laptop's screen has the first.

90 degrees is not something this chip does (`i915` offers 0 and 180 for it). It would need a second copy of the screen, drawn sideways by `console`.

Decided against for now: extending a desktop, since a text screen has no windows to put on the second one. What would be of use is another program there, such as
`observe` on display 3 while display 1 has the shell. It needs a `console` that holds two screens.

The packages are `ironlake-display` 0.4.3 and `display` 0.4.2, in the X201 repository.
