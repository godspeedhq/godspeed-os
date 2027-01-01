// SPDX-License-Identifier: Apache-2.0
//! CRC32 (IEEE 802.3, reflected, poly `0xEDB88320`) - integrity checksums for GSFS0004
//! (the superblock and every directory block). Pure const tables, `no_std`, no alloc, no
//! float. The host formatter (`osdev`) has its own, one byte at a time, so a host-baked image
//! and the on-disk `fs` writer agree exactly: the algorithm is the universal standard one, and the test
//! below holds this one to its definition.

/// Build the lookup tables at compile time: the first moves the checksum past one byte, and each of the others past the byte
/// one place further ahead, so that eight bytes are taken in one step ("slicing by eight"). One byte at a time, checking a
/// file's blocks took nearly as long as reading them from the disk (backlog/221).
const fn make_tables() -> [[u32; 256]; 8] {
    let mut tables = [[0u32; 256]; 8];
    let mut i = 0usize;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        tables[0][i] = c;
        i += 1;
    }
    let mut t = 1usize;
    while t < 8 {
        let mut i = 0usize;
        while i < 256 {
            let c = tables[t - 1][i];
            tables[t][i] = tables[0][(c & 0xFF) as usize] ^ (c >> 8);
            i += 1;
        }
        t += 1;
    }
    tables
}

static TABLES: [[u32; 256]; 8] = make_tables();

/// Standard CRC32 of `data` (init `0xFFFFFFFF`, final XOR `0xFFFFFFFF`).
pub fn crc32(data: &[u8]) -> u32 { crc32_after(0, data) }

/// The CRC32 of what `before` is the CRC32 of, followed by `data`: for bytes that come in pieces. `before` is 0 for the first.
pub fn crc32_after(before: u32, data: &[u8]) -> u32 {
    let mut crc = before ^ 0xFFFF_FFFF;
    let mut eights = data.chunks_exact(8);
    for b in &mut eights {
        let c = crc ^ u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        crc = TABLES[7][(c & 0xFF) as usize]
            ^ TABLES[6][(c >> 8 & 0xFF) as usize]
            ^ TABLES[5][(c >> 16 & 0xFF) as usize]
            ^ TABLES[4][(c >> 24) as usize]
            ^ TABLES[3][b[4] as usize]
            ^ TABLES[2][b[5] as usize]
            ^ TABLES[1][b[6] as usize]
            ^ TABLES[0][b[7] as usize];
    }
    for &b in eights.remainder() {
        crc = TABLES[0][((crc ^ b as u32) & 0xFF) as usize] ^ (crc >> 8);
    }
    crc ^ 0xFFFF_FFFF
}

#[cfg(test)]
mod tests {
    use super::crc32;

    /// The definition itself, a bit at a time: what the tables must agree with at every length and on any bytes.
    fn by_bits(data: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in data {
            crc ^= b as u32;
            for _ in 0..8 { crc = if crc & 1 != 0 { 0xEDB8_8320 ^ (crc >> 1) } else { crc >> 1 }; }
        }
        crc ^ 0xFFFF_FFFF
    }

    #[test]
    fn pieces_make_the_whole() {
        let d: Vec<u8> = (0..100).collect();
        for cut in 0..=d.len() { assert_eq!(super::crc32_after(crc32(&d[..cut]), &d[cut..]), crc32(&d)); }
    }

    #[test]
    fn the_standard_check_value() { assert_eq!(crc32(b"123456789"), 0xCBF4_3926); }

    #[test]
    fn eight_at_a_time_is_one_at_a_time() {
        let mut data = [0u8; 600];
        let mut x = 0x1234_5678u32;
        for b in data.iter_mut() { x ^= x << 13; x ^= x >> 17; x ^= x << 5; *b = x as u8; }
        for from in 0..9 {
            for len in 0..=(data.len() - from) {
                let part = &data[from..from + len];
                assert_eq!(crc32(part), by_bits(part), "from {from}, {len} bytes");
            }
        }
    }
}
