# 274. `about sbom` leaves out what was installed

**Status: FIXED - 2027-01-01.** Seen on the X201, 21 packages, and on the T630, three, each with its licence.

`about sbom` lists the image's 104 components and none of the packages installed on the machine. That was chosen when a package was something added to a complete system. On the X201 most of what drives
the hardware is a package, so its list of what it is made of left out most of its drivers.

Two things were missing:

1. The rows. `godspeed list installed` now gives `kind` and `licence` too, from each package's signed manifest, and `about sbom` adds those rows after the image's.
2. The licences. 22 of the 23 packages made for these machines state none, because the line for it in what `godspeed new` writes is a comment. An empty licence is not a licence, so `godspeed package`
   says when it is missing. The 22 have theirs now.

Not part of this: the crates linked into a package. A package does not name them.
