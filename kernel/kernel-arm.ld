/* ARMv7-A linker script for the Raspberry Pi 2 Model B (BCM2836, Cortex-A7).
 *
 * The Pi firmware loads `kernel7.img` (the `7` means ARMv7 - it selects the image
 * BY NAME) as a FLAT BINARY at 0x8000 and branches to the first byte, so `_start`
 * must be physically first in the image. `.text.boot` + KEEP + ENTRY pin it there.
 *
 * No higher-half: the MMU is off at boot, so we run identity-mapped at this low
 * physical address until page tables exist. 948 MiB is usable below the VideoCore
 * split (Linux on this board reports mem 0x0-0x3b3fffff), so the stack placed
 * just past BSS is comfortably inside RAM.
 */

ENTRY(_start)

SECTIONS {
    . = 0x8000;

    .text : ALIGN(0x1000) {
        __text_start = .;
        KEEP(*(.text.boot))     /* _start first - the firmware branches to byte 0 */
        . = ALIGN(32);          /* VBAR ignores the low 5 bits: the table MUST be 32-byte aligned */
        KEEP(*(.text.vectors))
        *(.text .text.*)
    }

    /* Page-aligned starts, so the kernel map can make `.text` read-only+executable and `.rodata`
       read-only at 4 KiB, and everything else never-executable (W^X, backlog/90 D21). */
    /* `[!0]`: all but `.rodata.0supervisor`, which is placed below. No symbol begins with a digit. */
    .rodata : ALIGN(0x1000) { __rodata_start = .; *(.rodata .rodata.[!0]*) }
    .data   : ALIGN(0x1000) { __data_start = .; *(.data .data.*) }
    __kernel_data_end = .;

    /* KERNEL MEMORY MUST NOT SIT WHERE A SERVICE'S PAGES DO. The kernel reaches its own memory at its
     * physical address, through the identity map every service's L1 copies - but a service's OWN pages
     * take precedence in its table, and every service is linked at 0x400000 with its context page at
     * 0x3ff000. So kernel memory between 0x3ff000 and the top of the largest image is, while that
     * service's table is installed, not the kernel's: it is the service's code. BSS used to start
     * right after .data and covered that whole range, and kernel stack slot 15 (0x3ff000..0x40f000)
     * landed on the image of whatever ran in slot 15 - `ask`'s entry page was the top of its own
     * kernel stack, and the first push on it rewrote `ask`'s code (Pi 2, 2026-10-12). So BSS starts
     * above the window, and nothing of the kernel's is below it but text, rodata and data, which end
     * before the context page. `PageTable::map` (`arch/arm/page_tables.rs`) refuses a user page that would land on kernel memory,
     * so an image that grows past the window fails its spawn loudly rather than corrupting this. */
    ASSERT(__kernel_data_end <= 0x003FF000, "arm32: kernel text+rodata+data reach the service context page at 0x3ff000")
    /* THE SUPERVISOR'S IMAGE, which holds every other service's, lives above the window too (backlog/fixed/279). In
     * the file it follows .data, so the file has no hole in it; `_start` copies it up before anything else
     * runs. It was in .rodata, and on 2027-01-01 the whole no longer ended below 0x3ff000. It has its megabytes
     * to itself, so they can be read-only (`arch/arm/mmu.rs`). */
    .supervisor 0x00800000 : AT(ALIGN(__kernel_data_end, 32)) { __supervisor_start = .; *(.rodata.0supervisor) }
    __supervisor_end = .;
    __supervisor_load = LOADADDR(.supervisor);
    ASSERT(__supervisor_load + SIZEOF(.supervisor) + 32 <= 0x00800000, "arm32: the supervisor's image in the file reaches the place it is copied to")
    . = ALIGN(0x100000);
    __bss_start = .;
    .bss : AT(ADDR(.bss)) { *(.bss .bss.*) *(COMMON) }
    . = ALIGN(8);
    __bss_end = .;

    /* 512 KiB boot stack (SVC mode), top-aligned. AAPCS wants SP 8-byte aligned;
     * the ALIGN(8) above plus a multiple-of-8 size keeps __stack_top aligned. */
    . = ALIGN(8);
    . += 0x80000;
    __stack_top = .;

    /* One 4 KiB stack per exception mode. ARMv7 banks SP per mode, and at reset
     * those banked registers hold garbage - a handler that pushes before its
     * stack exists faults INSIDE the fault, which is an unrecoverable silent
     * loop. 4 KiB each is ample for report-and-halt and keeps the bound visible
     * (§26.6.1). Grow these when handlers start saving full context. */
    . = ALIGN(8);
    . += 0x1000;
    __abt_stack_top = .;
    . += 0x1000;
    __und_stack_top = .;
    . += 0x1000;
    __irq_stack_top = .;
    . += 0x1000;
    __fiq_stack_top = .;

    /DISCARD/ : { *(.comment) *(.note*) *(.eh_frame*) *(.eh_frame_hdr) *(.ARM.exidx*) *(.ARM.attributes) }
}
