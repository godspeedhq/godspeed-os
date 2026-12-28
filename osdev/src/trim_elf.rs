// SPDX-License-Identifier: MIT OR Apache-2.0
// Included by `services/supervisor/build.rs`, which embeds each service trimmed, and by `osdev service-file`, which packs one the same way.

/// The ELF with only what a loader reads: the header, the program headers, and the file bytes of each segment that is
/// loaded, one straight after another. The section header table is forgotten (its offset, count and name index set to 0).
/// A linker starts each segment on a page of its own in the FILE, so that a system can map the file itself; this one
/// copies it (`kernel/src/loader.rs`), so those gaps are carried for nobody, about 8 KiB a service. A segment packed
/// this way says it needs no alignment in the file; its address in memory is not touched.
/// Little-endian ELF32 or ELF64, the only kinds built here. Anything it does not recognise is refused, never
/// passed through half understood.
pub fn trim_elf(b: &[u8]) -> Result<Vec<u8>, &'static str> {
    if b.len() < 52 || b[..4] != [0x7f, b'E', b'L', b'F'] { return Err("no ELF magic"); }
    if b[5] != 1 { return Err("not little-endian"); }
    let u16_at = |o: usize| -> Result<u64, &'static str> {
        b.get(o..o + 2).map(|s| u16::from_le_bytes([s[0], s[1]]) as u64).ok_or("truncated header")
    };
    let u32_at = |o: usize| -> Result<u64, &'static str> {
        b.get(o..o + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]) as u64).ok_or("truncated header")
    };
    let u64_at = |o: usize| -> Result<u64, &'static str> {
        b.get(o..o + 8).map(|s| u64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]])).ok_or("truncated header")
    };
    // (phoff, shoff field, phentsize, phnum, shnum field, shstrndx field, p_offset at, p_filesz at, p_align at, word)
    let (phoff, shoff_at, phentsize, phnum, shnum_at, shstrndx_at, off_at, filesz_at, align_at, wide) = match b[4] {
        1 => (u32_at(0x1C)?, 0x20, u16_at(0x2A)?, u16_at(0x2C)?, 0x30, 0x32, 4, 0x10, 0x1C, false),
        2 => (u64_at(0x20)?, 0x28, u16_at(0x36)?, u16_at(0x38)?, 0x3C, 0x3E, 8, 0x20, 0x30, true),
        _ => return Err("neither ELF32 nor ELF64"),
    };
    const LOADED: u64 = 1; // PT_LOAD
    let zero = if wide { 8 } else { 4 };
    let headers = phoff.checked_add(phentsize * phnum).ok_or("truncated header")? as usize;
    let mut out = b.get(..headers).ok_or("truncated header")?.to_vec();
    let segment = |i: u64| -> Result<(usize, u64, u64, u64), &'static str> {
        let ph = (phoff + i * phentsize) as usize;
        let (off, size) = if wide { (u64_at(ph + off_at)?, u64_at(ph + filesz_at)?) } else { (u32_at(ph + off_at)?, u32_at(ph + filesz_at)?) };
        Ok((ph, u32_at(ph)?, off, size))
    };
    // (where it was, how long, where it is now) of each loaded segment.
    let mut moved: Vec<(u64, u64, u64)> = Vec::new();
    for i in 0..phnum {
        let (ph, kind, off, size) = segment(i)?;
        if kind != LOADED { continue; }
        let end = off.checked_add(size).ok_or("a segment runs past the file")?;
        let bytes = b.get(off as usize..end as usize).ok_or("a segment runs past the file")?;
        let now = out.len() as u64;
        out.extend_from_slice(bytes);
        moved.push((off, size, now));
        out[ph + off_at..ph + off_at + zero].copy_from_slice(&now.to_le_bytes()[..zero]);
        out[ph + align_at..ph + align_at + zero].copy_from_slice(&1u64.to_le_bytes()[..zero]);
    }
    // The others are notes about bytes that are loaded, or about none: each follows its bytes, or says it has none.
    for i in 0..phnum {
        let (ph, kind, off, size) = segment(i)?;
        if kind == LOADED { continue; }
        let now = moved.iter().find(|m| size > 0 && off >= m.0 && off - m.0 <= m.1 && size <= m.1 - (off - m.0)).map(|m| m.2 + (off - m.0));
        out[ph + off_at..ph + off_at + zero].copy_from_slice(&now.unwrap_or(0).to_le_bytes()[..zero]);
        if now.is_none() { out[ph + filesz_at..ph + filesz_at + zero].fill(0); }
    }
    out[shoff_at..shoff_at + zero].fill(0);
    out[shnum_at..shnum_at + 2].fill(0);
    out[shstrndx_at..shstrndx_at + 2].fill(0);
    Ok(out)
}
