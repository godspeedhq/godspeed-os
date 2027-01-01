# 280. A confined device may skip the processor's caches

**Status: CLOSED 2027-01-01.** Seen on the T630: three devices confined, the self-test passed, and the sound controller read its memory and played. That a device really did skip
the caches before was never seen; the setting rules it out. On x86 a driver's DMA arena is mapped cached, and `gs::driver::arena` says that the processor and the device see the same
bytes. That holds because a PC's devices look in the processor's caches. But a PCI Express device can ask to skip them ("no snoop"), and then it reads what memory held before.

Linux's sound driver treats the T630's second sound controller, `1002:9840`, as one that does (its "snoop off" preset, sound/pci/hda/hda_intel.c, 6.12).

AMD's IOMMU has a bit in each page's entry, Force Coherent (bit 60), that makes it look whatever it asked. Linux sets it on every page it maps (`drivers/iommu/amd/io_pgtable.c`).
GodspeedOS did not. Now it does (`kernel/src/arch/x86_64/iommu.rs`, `IO_PTE_FC`), so the promise holds for every device that is confined.

**What it does not cover:** a device in passthrough, or on a PC with no AMD IOMMU. There a driver must not let its device skip the caches.
