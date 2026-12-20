// SPDX-License-Identifier: GPL-2.0-only
//! ELF service loader - §14.1.
//!
//! Parses PT_LOAD segments from a flat byte slice (embedded in the supervisor, or in the kernel via
//! `include_bytes!(env!("SVC_*_ELF"))`) and maps each segment into a fresh `PageTable`. BSS
//! (p_memsz > p_filesz) is zero-filled automatically.
//!
//! ARCH-NEUTRAL, and BOTH ELF CLASSES. The machine and class come from the arch seam
//! (`arch::imp::ELF_MACHINE` / `ELF_CLASS`), so one loader parses 32-bit ARMv7 service ELFs and
//! 64-bit ones alike - `ehdr_size`, `phdr_size` and `rdaddr` all branch on the class. This said
//! "ELF64 ... EM_X86_64, ELFCLASS64", which named one ISA's answer as the rule.
//!
//! Only the subset used by static services is handled:
//!   - ET_EXEC, `arch::imp::ELF_MACHINE`, ELFCLASS32 or ELFCLASS64, little-endian
//!   - PT_LOAD program headers (all others are skipped)
//!   - PF_X / PF_W / PF_R flags → PageFlags

use crate::arch::imp::page_tables::{
    get_hhdm_offset, MapError, PageFlags, PageTable, VirtAddr, PAGE_SIZE,
};
use crate::memory::allocator::alloc_zeroed_placed;
use crate::memory::frame::PhysAddr;

// ---------------------------------------------------------------------------
// ELF64 constants.
// ---------------------------------------------------------------------------

const ELF_MAGIC:   [u8; 4] = [0x7f, b'E', b'L', b'F'];
const ELFCLASS32:  u8  = 1;
const ELFCLASS64:  u8  = 2;
const ELFDATA2LSB: u8  = 1;
const ET_EXEC:     u16 = 2;
const PT_LOAD:     u32 = 1;
// PF_X / PF_W / PF_R and the W^X permission decision live in `crate::elf_flags`
// (host-testable; see hardening H4a).

// The machine + class THIS build's services carry come from the arch layer, so the loader parses
// either a 32-bit ARM service ELF or a 64-bit one with no arch-specific code of its own.
use crate::arch::imp::{ELF_MACHINE, ELF_CLASS};

// ---------------------------------------------------------------------------
// Class-agnostic ELF parsing (ELF32 or ELF64).
//
// ELF32 and ELF64 share the 16-byte e_ident and the u16 e_type/e_machine, then diverge: the address
// and offset fields are u32 in ELF32 and u64 in ELF64, which shifts every later field. Rather than two
// packed structs, small little-endian field readers pull each value from its class-dependent offset -
// so one code path handles both, checked against the arch's expected class.
// ---------------------------------------------------------------------------

const EI_CLASS: usize = 4;
const EI_DATA:  usize = 5;

fn ehdr_size(class: u8) -> usize { if class == ELFCLASS64 { 64 } else { 52 } }
fn phdr_size(class: u8) -> usize { if class == ELFCLASS64 { 56 } else { 32 } }

/// Read a little-endian u16/u32/u64 from `bytes[off..]`. Callers bounds-check `off + width` first.
fn rd16(b: &[u8], o: usize) -> u16 { u16::from_le_bytes([b[o], b[o + 1]]) }
fn rd32(b: &[u8], o: usize) -> u32 { u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]) }
fn rd64(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes([b[o], b[o+1], b[o+2], b[o+3], b[o+4], b[o+5], b[o+6], b[o+7]])
}
/// An address-width field: u32 in ELF32, u64 in ELF64, widened to u64.
fn rdaddr(b: &[u8], o: usize, class: u8) -> u64 {
    if class == ELFCLASS64 { rd64(b, o) } else { rd32(b, o) as u64 }
}

/// The header fields the loader needs, normalized across classes.
struct NormEhdr { e_type: u16, e_machine: u16, e_entry: u64, e_phoff: u64, e_phentsize: u16, e_phnum: u16 }

/// Parse the executable header. Caller guarantees `bytes.len() >= ehdr_size(class)`.
fn read_ehdr(bytes: &[u8], class: u8) -> NormEhdr {
    // e_type@16, e_machine@18 are the same in both classes; e_entry@24; then the offsets diverge.
    let (phoff_off, phentsize_off, phnum_off) =
        if class == ELFCLASS64 { (32, 54, 56) } else { (28, 42, 44) };
    NormEhdr {
        e_type:      rd16(bytes, 16),
        e_machine:   rd16(bytes, 18),
        e_entry:     rdaddr(bytes, 24, class),
        e_phoff:     rdaddr(bytes, phoff_off, class),
        e_phentsize: rd16(bytes, phentsize_off),
        e_phnum:     rd16(bytes, phnum_off),
    }
}

/// The program-header fields the loader needs, normalized across classes.
struct NormPhdr { p_type: u32, p_flags: u32, p_offset: u64, p_vaddr: u64, p_filesz: u64, p_memsz: u64 }

/// Parse a program header at `off`. Caller guarantees `off + phdr_size(class) <= bytes.len()`.
fn read_phdr(bytes: &[u8], off: usize, class: u8) -> NormPhdr {
    if class == ELFCLASS64 {
        // ELF64 phdr: p_type@0, p_flags@4, p_offset@8, p_vaddr@16, p_filesz@32, p_memsz@40.
        NormPhdr {
            p_type: rd32(bytes, off), p_flags: rd32(bytes, off + 4),
            p_offset: rd64(bytes, off + 8), p_vaddr: rd64(bytes, off + 16),
            p_filesz: rd64(bytes, off + 32), p_memsz: rd64(bytes, off + 40),
        }
    } else {
        // ELF32 phdr: p_type@0, p_offset@4, p_vaddr@8, p_filesz@16, p_memsz@20, p_flags@24.
        NormPhdr {
            p_type: rd32(bytes, off), p_flags: rd32(bytes, off + 24),
            p_offset: rd32(bytes, off + 4) as u64, p_vaddr: rd32(bytes, off + 8) as u64,
            p_filesz: rd32(bytes, off + 16) as u64, p_memsz: rd32(bytes, off + 20) as u64,
        }
    }
}

// ---------------------------------------------------------------------------
// Public result types.
// ---------------------------------------------------------------------------

/// The output of a successful ELF load: a populated page table and the entry VA.
pub struct LoadedElf {
    pub page_table: PageTable,
    pub entry_va:   u64,
    /// Total page-aligned bytes mapped for the binary's PT_LOAD segments (code + data + BSS).
    pub mapped_bytes: u64,
}

#[derive(Debug)]
pub enum LoadError {
    TooSmall,
    BadMagic,
    NotElf64,
    WrongArch,
    NotExecutable,
    BadProgramHeader,
    SegmentOutOfBounds,
    MapFailed(MapError),
    FrameAllocFailed,
}

impl From<MapError> for LoadError {
    fn from(e: MapError) -> Self {
        LoadError::MapFailed(e)
    }
}

// ---------------------------------------------------------------------------
// Public entry point.
// ---------------------------------------------------------------------------

/// Load an ELF64 static executable from `bytes` into a fresh address space.
///
/// Creates a new `PageTable` (with kernel half copied from current CR3), maps
/// all PT_LOAD segments, and returns the entry VA.
///
/// # Safety
/// Must be called after `memory::init` and `page_tables::set_hhdm_offset`.
/// Where an ELF image lives while the loader reads it.
///
/// Until step C the kernel held every service binary in its own rodata, so `&[u8]` was the only
/// answer. Now a spawner can hand the kernel an image out of ITS OWN address space, and the loader
/// has to read from user memory - safely, and without ever staging a whole untrusted image in the
/// kernel (`docs/service-ownership.md`).
///
/// ## The double-fetch, and why the header is copied first
///
/// A user image is MUTABLE BY ITS OWNER while the kernel reads it. If the loader validated the
/// program headers in place and then acted on them, the supplier could let validation pass and
/// rewrite the offsets before the segment copy - landing bytes at an address the kernel already
/// approved a different value for. That is a classic double-fetch and it would be a hole straight
/// through the loader's bounds checks.
///
/// So the header window is fetched ONCE into a bounded kernel buffer, and every decision - segment
/// count, offsets, sizes, entry point - is taken from that immutable copy. Segment CONTENT is then
/// streamed page by page and never interpreted: the kernel copies it into the new address space and
/// forms no opinion about it, so a byte that changes mid-copy can only corrupt the image its owner
/// supplied.
pub enum ImageSource<'a> {
    /// A kernel-embedded image (rodata). Immutable, so the double-fetch above cannot arise.
    Kernel(&'a [u8]),
    /// A range in the CALLING task's address space.
    User { base: u64, len: usize },
}

/// Bytes of the image fetched up-front and validated from: the ELF header plus every program header.
/// One page is far more than any real binary needs (an ELF64 header is 64 bytes and a program header
/// 56, so this holds 72 of them), and an image whose program headers sit beyond it is REFUSED rather
/// than read in place - bounded, and loud (26.6, invariant 12).
const HEADER_WINDOW: usize = 4096;

impl<'a> ImageSource<'a> {
    fn len(&self) -> usize {
        match *self { ImageSource::Kernel(b) => b.len(), ImageSource::User { len, .. } => len }
    }

    /// Copy `[off, off+dst.len())` of the image into `dst`. False if out of range or unreadable.
    /// Bounded to one page per call by the arch seam, which is why the header window is one page.
    fn read_into(&self, off: usize, dst: &mut [u8]) -> bool {
        let end = match off.checked_add(dst.len()) { Some(e) => e, None => return false };
        if end > self.len() { return false; }
        match *self {
            ImageSource::Kernel(b) => { dst.copy_from_slice(&b[off..end]); true }
            ImageSource::User { base, .. } =>
                crate::arch::imp::copy_user_to_kernel(base + off as u64, dst.as_mut_ptr(), dst.len()),
        }
    }

}

/// Load a kernel-embedded image. Thin wrapper kept so the existing call sites and the loader's own
/// unit tests read unchanged; everything goes through `load_from` below.
pub fn load(bytes: &[u8]) -> Result<LoadedElf, LoadError> {
    load_from(&ImageSource::Kernel(bytes))
}

pub fn load_from(src: &ImageSource) -> Result<LoadedElf, LoadError> {
    // ONE fetch of the header window, and every decision below is taken from this immutable copy.
    // See `ImageSource` for why: a user-supplied image can be rewritten by its owner between a check
    // and its use, so validating in place would be a double-fetch straight through these bounds.
    let mut hdr = [0u8; HEADER_WINDOW];
    let window  = src.len().min(HEADER_WINDOW);
    if !src.read_into(0, &mut hdr[..window]) { return Err(LoadError::TooSmall); }
    let bytes: &[u8] = &hdr[..window];

    // Need e_ident (magic + class + data) before we know the header size.
    if src.len() < 16 || bytes.len() < 16 { return Err(LoadError::TooSmall); }
    if bytes[..4] != ELF_MAGIC        { return Err(LoadError::BadMagic);     }
    // Class and data must match this build's arch. On x86 a 32-bit ELF still fails here (NotElf64),
    // preserving the fuzz-test semantics; on ARM a 64-bit ELF fails the same way.
    if bytes[EI_CLASS] != ELF_CLASS   { return Err(LoadError::NotElf64);     }
    if bytes[EI_DATA]  != ELFDATA2LSB { return Err(LoadError::NotElf64);     }

    let class = ELF_CLASS;
    if bytes.len() < ehdr_size(class) { return Err(LoadError::TooSmall); }

    let ehdr = read_ehdr(bytes, class);

    if ehdr.e_type    != ET_EXEC     { return Err(LoadError::NotExecutable); }
    if ehdr.e_machine != ELF_MACHINE { return Err(LoadError::WrongArch);     }

    if (ehdr.e_phentsize as usize) < phdr_size(class) {
        return Err(LoadError::BadProgramHeader);
    }

    let mut pt = PageTable::new()?;
    // Every return below this line but the last gives the table back (backlog/90 D15).
    let mut unstarted = crate::memory::UnstartedSpace::new(pt.cr3_value(), "the loader");
    let mut mapped_bytes = 0u64;

    let ph_base  = ehdr.e_phoff as usize;
    let ph_step  = ehdr.e_phentsize as usize;
    let ph_count = ehdr.e_phnum as usize;

    for i in 0..ph_count {
        let off = ph_base
            .checked_add(i.checked_mul(ph_step).ok_or(LoadError::BadProgramHeader)?)
            .ok_or(LoadError::BadProgramHeader)?;

        // Against the WINDOW, not the file: a program header beyond the fetched window is refused
        // rather than read in place, which is what keeps every offset below immutable.
        if off.checked_add(phdr_size(class))
               .ok_or(LoadError::BadProgramHeader)? > bytes.len()
        {
            return Err(LoadError::BadProgramHeader);
        }

        let phdr = read_phdr(bytes, off, class);

        if phdr.p_type != PT_LOAD { continue; }

        let p_flags  = phdr.p_flags;
        let p_offset = phdr.p_offset as usize;
        let p_vaddr  = phdr.p_vaddr;
        let p_filesz = phdr.p_filesz as usize;
        let p_memsz  = phdr.p_memsz as usize;

        if p_filesz > p_memsz {
            return Err(LoadError::BadProgramHeader);
        }
        // Against the whole IMAGE - this one is a real file-extent check, not a window check.
        if p_offset.checked_add(p_filesz).ok_or(LoadError::SegmentOutOfBounds)? > src.len() {
            return Err(LoadError::SegmentOutOfBounds);
        }

        // Derive page flags from ELF segment flags, ENFORCING W^X (hardening H4a):
        // a page is executable only if its segment is executable AND not writable.
        // The loader enforces the invariant rather than mirroring the ELF, so a
        // W+X segment is forced NO_EXEC (and the anomaly logged) - a malformed or
        // hostile binary cannot obtain a writable-executable mapping.
        let mut flags = PageFlags::PRESENT | PageFlags::USER;
        if crate::elf_flags::segment_writable(p_flags) { flags |= PageFlags::WRITABLE; }
        if crate::elf_flags::segment_no_exec(p_flags)  { flags |= PageFlags::NO_EXEC;  }
        if crate::elf_flags::segment_is_wx(p_flags) {
            crate::kprintln!(
                "loader: W^X - segment p_flags={:#x} was W+X, forced NO_EXEC", p_flags);
        }

        // Map full page-aligned VA range covering [p_vaddr .. p_vaddr + p_memsz).
        let va_start = p_vaddr & !(PAGE_SIZE as u64 - 1);
        let va_end   = p_vaddr.checked_add(p_memsz as u64)
                       .and_then(|e| e.checked_add(PAGE_SIZE as u64 - 1))
                       .ok_or(LoadError::SegmentOutOfBounds)?
                       & !(PAGE_SIZE as u64 - 1);

        // Every page of the segment must be a USER address, below the arch's user ceiling. Unchecked,
        // a crafted image could lay a user page over a kernel or MMIO address, and on x86 the kernel half
        // of every page table is shared by pointer, so the overlay would not stay in this task's address
        // space (backlog/90 D29, A5-10). The window is one ceiling and the range does not wrap (checked
        // above), so its first and last pages decide it; `validate_user_ptr` is the range check the
        // syscall path already trusts, on every arch.
        if va_end > va_start
            && !(crate::arch::imp::validate_user_ptr(va_start, PAGE_SIZE)
                 && crate::arch::imp::validate_user_ptr(va_end - PAGE_SIZE as u64, PAGE_SIZE))
        {
            crate::kprintln!(
                "loader: segment at {:#x}..{:#x} is outside the user address space - refused", va_start, va_end);
            return Err(LoadError::SegmentOutOfBounds);
        }

        let mut va = va_start;
        while va < va_end {
          // The frame goes back to the allocator if anything below fails - the copy or the map - instead of
          // being held by nobody (MISCIS-Lean discovery report, section 12, item 5): `alloc_zeroed_placed`
          // returns it on an `Err`, and the frame has not been seen by anything else.
          let placed = alloc_zeroed_placed(|phys| -> Result<(), LoadError> {

            // ONE unsafe for the whole destination page: turn the freshly allocated frame into a
            // safe slice through the HHDM, and do the zeroing and the copy below as safe writes.
            // This is what lets the image copy be a safe `read_into` rather than a second raw
            // `copy_nonoverlapping` - the loader ends up with FEWER unsafe lines than before, not
            // more, while gaining the ability to read from user memory (18.5: new unsafe belongs in
            // a permitted layer, and the only new raw access here is the arch seam's).
            //
            // SAFETY: `phys` comes from the frame allocator and is exclusively ours until it is
            // mapped below; the HHDM is established before `load()` is ever called, so the whole
            // page is addressable and writable through it.
            let page: &mut [u8] = unsafe {
                core::slice::from_raw_parts_mut((get_hhdm_offset() + phys) as *mut u8, PAGE_SIZE)
            };
            // The frame arrives zeroed (`alloc_zeroed_placed`), which covers BSS (memsz > filesz) for free.

            // Copy file bytes for the overlap of this page with the file data range.
            let page_end   = va + PAGE_SIZE as u64;
            let copy_start = va.max(p_vaddr);
            let copy_end   = page_end.min(p_vaddr + p_filesz as u64);

            if copy_start < copy_end {
                let copy_len = (copy_end - copy_start) as usize;
                let src_off  = p_offset + (copy_start - p_vaddr) as usize;
                let dst_off  = (copy_start - va) as usize;

                // `copy_len` is at most one page - it is the overlap of ONE destination page with
                // the segment's file range - so this never approaches the arch seam's page bound.
                // A user image whose page went away mid-load fails LOUDLY (invariant 12) rather than
                // leaving a partly-filled mapping that would run as garbage.
                if !src.read_into(src_off, &mut page[dst_off..dst_off + copy_len]) {
                    return Err(LoadError::SegmentOutOfBounds);
                }
            }

            pt.map(VirtAddr(va), PhysAddr(phys), flags)?;
            Ok(())
          });
          match placed {
              None => return Err(LoadError::FrameAllocFailed),
              Some(Err(e)) => return Err(e),
              // Frame ownership has passed to the page table; it is freed at task death.
              Some(Ok(())) => {}
          }
            va += PAGE_SIZE as u64;
        }
        mapped_bytes += va_end - va_start;
    }

    unstarted.disarm();
    Ok(LoadedElf { page_table: pt, entry_va: ehdr.e_entry, mapped_bytes })
}

// ---------------------------------------------------------------------------
// ELF-loader fuzz - §22 Fuzz F3.  Compiled only with `--features test-bad-elf`.
// ---------------------------------------------------------------------------

/// Run 77 malformed-ELF inputs through `load()`, assert no kernel panic,
/// print the pass string, and halt.  Called once from `kernel_main` before
/// any services are spawned.
#[cfg(feature = "test-bad-elf")]
pub fn run_elf_fuzz() -> ! {
    // Base valid ELF64 header, 64 bytes, e_phnum=0.
    // Passes every check in load() and produces an empty LoadedElf.
    // Used as the mutation seed for the 64 single-byte-flip cases.
    let base: [u8; 64] = [
        // e_ident[16]
        0x7f, b'E', b'L', b'F',     // magic
        2, 1, 1, 0,                  // ELFCLASS64, ELFDATA2LSB, ABI=SysV, v1
        0, 0, 0, 0, 0, 0, 0, 0,     // padding
        // e_type[2], e_machine[2], e_version[4]
        2, 0,                        // ET_EXEC
        0x3e, 0,                     // EM_X86_64 = 62
        1, 0, 0, 0,                  // EV_CURRENT
        // e_entry[8]
        0, 0, 0, 0, 0, 0, 0, 0,
        // e_phoff[8]
        0, 0, 0, 0, 0, 0, 0, 0,
        // e_shoff[8]
        0, 0, 0, 0, 0, 0, 0, 0,
        // e_flags[4]
        0, 0, 0, 0,
        // e_ehsize[2], e_phentsize[2], e_phnum[2], e_shentsize[2], e_shnum[2], e_shstrndx[2]
        64, 0,  // e_ehsize  = 64
        56, 0,  // e_phentsize = sizeof(Elf64Phdr)
        0, 0,   // e_phnum  = 0
        64, 0,  // e_shentsize
        0, 0,   // e_shnum
        0, 0,   // e_shstrndx
    ];

    let mut n: u32 = 0;

    // ── Specific bad-input cases (13) ────────────────────────────────────────

    let _ = load(&[]);                                            n += 1; // 1: empty → TooSmall
    let _ = load(&[0x7f, b'E', b'L', b'F', 2, 1, 1, 0, 0, 0]); n += 1; // 2: 10 B → TooSmall
    let _ = load(&[0u8; 64]);                                    n += 1; // 3: all-zero → BadMagic
    let _ = load(&[0xffu8; 64]);                                  n += 1; // 4: all-0xFF → BadMagic

    let mut b = base; b[4] = 1;
    let _ = load(&b); n += 1;              // 5: ELFCLASS32 → NotElf64

    let mut b = base; b[5] = 2;
    let _ = load(&b); n += 1;              // 6: big-endian → NotElf64

    let mut b = base; b[16] = 3;
    let _ = load(&b); n += 1;              // 7: ET_DYN → NotExecutable

    let mut b = base; b[18] = 3; b[19] = 0;
    let _ = load(&b); n += 1;              // 8: EM_386 → WrongArch

    // 9: e_phentsize=32 with e_phnum=1 → BadProgramHeader (fires before PageTable::new)
    let mut b = base; b[54] = 32; b[56] = 1;
    let _ = load(&b); n += 1;

    // 10: e_phnum=1, e_phoff=u64::MAX → phdr offset overflow → BadProgramHeader
    let mut b = base; b[56] = 1;
    b[32..40].copy_from_slice(&u64::MAX.to_le_bytes());
    let _ = load(&b); n += 1;

    // 11: e_phnum=1, e_phoff=64, file is only 64 bytes → phdr OOB → BadProgramHeader
    let mut b = base; b[56] = 1; b[32] = 64;
    let _ = load(&b); n += 1;

    // 12: PT_LOAD with p_filesz(10) > p_memsz(5) → BadProgramHeader
    {
        let mut buf = [0u8; 120];
        buf[..64].copy_from_slice(&base);
        buf[32] = 64;   // e_phoff = 64 (Elf64Phdr follows the header)
        buf[56] = 1;    // e_phnum = 1
        // Elf64Phdr layout at buf[64]: p_type[4] p_flags[4] p_offset[8]
        //   p_vaddr[8] p_paddr[8] p_filesz[8] p_memsz[8] p_align[8]
        buf[64] = 1;    // p_type  = PT_LOAD
        buf[68] = 4;    // p_flags = PF_R
        buf[96] = 10;   // p_filesz (phdr+32) = 10
        buf[104] = 5;   // p_memsz  (phdr+40) = 5 → filesz > memsz
        let _ = load(&buf); n += 1;
    }

    // 13: PT_LOAD, p_offset(60)+p_filesz(100)=160 > file_len(120) → SegmentOutOfBounds
    {
        let mut buf = [0u8; 120];
        buf[..64].copy_from_slice(&base);
        buf[32] = 64;   // e_phoff = 64
        buf[56] = 1;    // e_phnum = 1
        buf[64] = 1;    // p_type  = PT_LOAD
        buf[68] = 4;    // p_flags = PF_R
        buf[72] = 60;   // p_offset (phdr+8)  = 60
        buf[96] = 100;  // p_filesz (phdr+32) = 100 → 60+100=160 > 120
        buf[104] = 100; // p_memsz  (phdr+40) = 100
        let _ = load(&buf); n += 1;
    }

    // ── Byte-flip cases (64): flip each byte of the base header once ─────────
    for i in 0..64usize {
        let mut b = base;
        b[i] = !b[i];
        let _ = load(&b);
        n += 1;
    }

    crate::kprintln!("fuzz: F3 pass ({}/{})", n, n);
    crate::arch::imp::halt_all_cores()
}

/// Brutal ELF loader fuzz - Milestone 17 BF3.
///
/// Runs the same 13 specific bad-input cases as `run_elf_fuzz`, then adds
/// 200 xorshift-random single-byte mutations (vs. 64 sequential flips) and
/// 50 random multi-byte corruption cases (2-4 bytes flipped per variant).
/// Total: 13 + 200 + 50 = 263 inputs.
#[cfg(feature = "test-bad-elf-brutal")]
pub fn run_elf_fuzz_brutal() -> ! {
    let base: [u8; 64] = [
        0x7f, b'E', b'L', b'F', 2, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        2, 0, 0x3e, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 64, 0, 56, 0, 0, 0, 64, 0, 0, 0, 0, 0,
    ];

    let mut n: u32 = 0;

    // ── Same 13 specific bad-input cases as F3 ───────────────────────────────
    let _ = load(&[]);                                            n += 1;
    let _ = load(&[0x7f, b'E', b'L', b'F', 2, 1, 1, 0, 0, 0]); n += 1;
    let _ = load(&[0u8; 64]);                                    n += 1;
    let _ = load(&[0xffu8; 64]);                                  n += 1;
    let mut b = base; b[4] = 1;  let _ = load(&b); n += 1;
    let mut b = base; b[5] = 2;  let _ = load(&b); n += 1;
    let mut b = base; b[16] = 3; let _ = load(&b); n += 1;
    let mut b = base; b[18] = 3; b[19] = 0; let _ = load(&b); n += 1;
    let mut b = base; b[54] = 32; b[56] = 1; let _ = load(&b); n += 1;
    let mut b = base; b[56] = 1;
    b[32..40].copy_from_slice(&u64::MAX.to_le_bytes());
    let _ = load(&b); n += 1;
    let mut b = base; b[56] = 1; b[32] = 64; let _ = load(&b); n += 1;
    {
        let mut buf = [0u8; 120]; buf[..64].copy_from_slice(&base);
        buf[32] = 64; buf[56] = 1; buf[64] = 1; buf[68] = 4;
        buf[96] = 10; buf[104] = 5; let _ = load(&buf); n += 1;
    }
    {
        let mut buf = [0u8; 120]; buf[..64].copy_from_slice(&base);
        buf[32] = 64; buf[56] = 1; buf[64] = 1; buf[68] = 4;
        buf[72] = 60; buf[96] = 100; buf[104] = 100;
        let _ = load(&buf); n += 1;
    }

    // ── 200 xorshift random single-byte mutations ─────────────────────────────
    let mut rng: u64 = 0xBF3_FEED_u64;
    for _ in 0..200usize {
        rng ^= rng << 13; rng ^= rng >> 7; rng ^= rng << 17;
        let idx = (rng >> 32) as usize % 64;
        let val = rng as u8;
        let mut b = base; b[idx] = val;
        let _ = load(&b); n += 1;
    }

    // ── 50 random multi-byte (2-4 byte) mutations ─────────────────────────────
    for _ in 0..50usize {
        rng ^= rng << 13; rng ^= rng >> 7; rng ^= rng << 17;
        let count = 2 + (rng % 3) as usize; // 2, 3, or 4 bytes
        let mut b = base;
        for k in 0..count {
            rng ^= rng << 13; rng ^= rng >> 7; rng ^= rng << 17;
            let idx = ((rng >> 32) as usize + k * 17) % 64;
            b[idx] = rng as u8;
        }
        let _ = load(&b); n += 1;
    }

    crate::kprintln!("fuzz: BF3 pass ({}/{})", n, n);
    crate::arch::imp::halt_all_cores()
}
