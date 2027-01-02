// SPDX-License-Identifier: MIT OR Apache-2.0
//! The volume, read back by a FAT reader that is not ours.

use godspeed_bootvol::*;
use std::io::{Cursor, Read};

fn sys(v: &str, bytes: u32) -> Option<System> { Some(System { version: Version::new(v).unwrap(), bytes }) }

fn byte(f: File, at: u32) -> u8 {
    let salt = match f { File::Menu => 0, File::Uefi => 1, File::Bios => 2, File::Copy(Which::A) => 3, File::Copy(Which::B) => 4, File::Start => 5 };
    (at.wrapping_mul(2654435761) >> 24) as u8 ^ salt
}

fn len(v: &Volume, f: File) -> u32 {
    match f { File::Uefi => 360_448, File::Bios => 291_012, File::Start => 22_528, File::Copy(w) => v.copy(w).unwrap().bytes, File::Menu => unreachable!() }
}

/// Block `at` with the bytes of its file, if it holds any.
fn full(v: &Volume, at: u64) -> Option<[u8; BLOCK]> {
    let mut b = [0; BLOCK];
    match v.block(at, &mut b) {
        Holds::Nothing => return None,
        Holds::Made => {}
        Holds::Of(f, from) => for (k, to) in b.iter_mut().enumerate() { let i = from + k as u32; if i < len(v, f) { *to = byte(f, i); } },
    }
    Some(b)
}

fn image(v: &Volume) -> Vec<u8> {
    // What was there before is not zeros.
    let mut img = vec![0xA5u8; BLOCKS as usize * BLOCK];
    for at in 0..BLOCKS { if let Some(b) = full(v, at) { let o = at as usize * BLOCK; img[o..o + BLOCK].copy_from_slice(&b); } }
    img
}

fn check(img: &[u8], v: &Volume) {
    let fs = fatfs::FileSystem::new(Cursor::new(img.to_vec()), fatfs::FsOptions::new()).expect("a FAT volume");
    assert_eq!(fs.fat_type(), fatfs::FatType::Fat32);
    assert_eq!(fs.volume_label(), "GODSPEED_OS");
    let names: Vec<String> = fs.root_dir().iter().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(names.len(), 4 + [Which::A, Which::B].iter().filter(|w| v.copy(**w).is_some()).count(), "{names:?}");
    let read = |p: &str| { let mut b = Vec::new(); fs.root_dir().open_file(p).unwrap_or_else(|e| panic!("{p}: {e}")).read_to_end(&mut b).unwrap(); b };
    for (f, p) in [(File::Uefi, "EFI/BOOT/BOOTX64.EFI"), (File::Bios, "limine-bios.sys"), (File::Start, "limine-start.bin"), (File::Copy(Which::A), "kernel-a.elf"), (File::Copy(Which::B), "kernel-b.elf")] {
        if let File::Copy(w) = f { if v.copy(w).is_none() { continue; } }
        let got = read(p);
        assert_eq!(got.len() as u32, len(v, f), "{p}");
        assert!(got.iter().enumerate().all(|(i, b)| *b == byte(f, i as u32)), "{p}");
    }
    let mut block = [0; BLOCK];
    v.menu(&mut block);
    assert_eq!(first_in(&block), v.copy(v.starts()).map(|s| s.version));
    assert!(first_in(&[0; BLOCK]).is_none());
    assert_eq!(versions_in(&block).iter().flatten().count(), [Which::A, Which::B].iter().filter(|w| v.copy(**w).is_some()).count());
    let menu = String::from_utf8(read("limine.conf")).unwrap();
    let first = menu.find("kernel-").map(|i| &menu[i..i + 8]);
    assert_eq!(first, Some(if v.starts() == Which::A { "kernel-a" } else { "kernel-b" }), "{menu}");
}

#[test]
fn another_reader_finds_every_file() {
    for (a, b, starts) in [(sys("0.36.0", 4_319_896), None, Which::A), (sys("0.36.0", 1), sys("0.37.0", 8_000_000), Which::B)] {
        let v = Volume::new(3_143_680, 7, [360_448, 291_012, 22_528], a, b, starts).unwrap();
        check(&image(&v), &v);
        assert_eq!(v.written() as usize, (0..BLOCKS).filter(|at| full(&v, *at).is_some()).count());
    }
}

#[test]
fn a_copy_is_replaced_in_place_and_a_stop_anywhere_leaves_the_other() {
    let old = Volume::new(2048, 7, [360_448, 291_012, 22_528], sys("1", 5_000_000), sys("2", 6_000_000), Which::A).unwrap();
    let mid = Volume::new(2048, 7, [360_448, 291_012, 22_528], sys("1", 5_000_000), sys("3", 4_100_000), Which::A).unwrap();
    let new = Volume::new(2048, 7, [360_448, 291_012, 22_528], sys("1", 5_000_000), sys("3", 4_100_000), Which::B).unwrap();
    let mut img = image(&old);
    let a = |img: &[u8]| {
        let fs = fatfs::FileSystem::new(Cursor::new(img.to_vec()), fatfs::FsOptions::new()).unwrap();
        let mut b = Vec::new();
        fs.root_dir().open_file("kernel-a.elf").unwrap().read_to_end(&mut b).unwrap();
        assert!(b.len() == 5_000_000 && b.iter().enumerate().all(|(i, x)| *x == byte(File::Copy(Which::A), i as u32)));
    };
    let own = File::Copy(Which::B).first();
    let blocks: Vec<u64> = (own..own + 4_100_000u64.div_ceil(BLOCK as u64)).chain(Volume::changed(Which::B)).collect();
    for (n, at) in blocks.iter().enumerate() {
        let o = *at as usize * BLOCK;
        img[o..o + BLOCK].copy_from_slice(&full(&mid, *at).unwrap());
        if n % 4000 == 0 || n + 2 >= blocks.len() { a(&img); }
    }
    check(&img, &mid);
    // Which one starts is the menu, and its length in the folder.
    for at in Volume::changed(Which::B) { let o = at as usize * BLOCK; img[o..o + BLOCK].copy_from_slice(&full(&new, at).unwrap()); }
    check(&img, &new);
}

#[test]
fn what_is_on_a_drive_is_read_back_and_nothing_else_is() {
    for (a, b, starts) in [(sys("0.36.0+ab12", 4_319_896), None, Which::A), (sys("0.36.0", 1), sys("0.37.0", 8_000_000), Which::B), (None, sys("9", 77), Which::B)] {
        let v = Volume::new(3_143_680, 0xDEAD_BEEF, [360_448, 291_012, 22_528], a, b, starts).unwrap();
        let img = image(&v);
        let read = |img: &[u8]| Volume::read(|at| img[at as usize * BLOCK..][..BLOCK].try_into().ok());
        let got = read(&img).expect("one of ours");
        assert_eq!((got.copy(Which::A), got.copy(Which::B), got.starts()), (a, b, starts));
        check(&image(&got), &v);
        // A byte changed in any block that is asked for, and it is not one of ours any more.
        let mut asked = Vec::new();
        Volume::read(|at| { asked.push(at); img[at as usize * BLOCK..][..BLOCK].try_into().ok() });
        for at in asked {
            for k in (0..BLOCK).step_by(7) {
                let mut bad = img[at as usize * BLOCK..][..BLOCK].to_vec();
                bad[k] ^= 0x01;
                let got = Volume::read(|n| if n == at { bad.clone().try_into().ok() } else { img[n as usize * BLOCK..][..BLOCK].try_into().ok() });
                // A number of its own, a length or a letter of a version may read as another sound volume. It never reads as this one.
                assert!(got.map_or(true, |g| full(&g, at).unwrap()[..] == bad[..]), "block {at} byte {k}");
            }
            assert!(Volume::read(|n| if n == at { None } else { img[n as usize * BLOCK..][..BLOCK].try_into().ok() }).is_none());
        }
    }
    // While a copy is being replaced it is in the folder and not in the menu: the volume is then the other copy's, and is found.
    let two = Volume::new(2048, 7, [360_448, 291_012, 22_528], sys("1", 5_000_000), sys("2", 6_000_000), Which::B).unwrap();
    let mut img = image(&two);
    let one = two.with(Which::B, None, Which::A).unwrap();
    let at = File::Menu.first() as usize * BLOCK;
    img[at..at + BLOCK].copy_from_slice(&full(&one, File::Menu.first()).unwrap());
    let got = Volume::read(|n| img[n as usize * BLOCK..][..BLOCK].try_into().ok()).expect("it is ours still");
    assert_eq!((got.copy(Which::A), got.copy(Which::B), got.starts()), (sys("1", 5_000_000), None, Which::A));
    assert!(Volume::read(|_| Some([0; BLOCK])).is_none() && Volume::read(|_| Some([0xFF; BLOCK])).is_none());
}

#[test]
fn a_copy_is_put_taken_off_and_chosen() {
    let v = Volume::new(2048, 7, [360_448, 291_012, 22_528], sys("1", 5), None, Which::A).unwrap();
    let two = v.with(Which::B, sys("2", 6), Which::B).unwrap();
    assert_eq!((two.copy(Which::A), two.copy(Which::B), two.starts()), (sys("1", 5), sys("2", 6), Which::B));
    assert!(v.with(Which::A, None, Which::A).is_none() && two.with(Which::B, None, Which::B).is_none() && v.with(Which::B, None, Which::B).is_none());
    assert!(v.with(Which::B, sys("2", File::Copy(Which::B).most() + 1), Which::A).is_none());
    assert_eq!(two.with(Which::B, None, Which::A).unwrap().copy(Which::B), None);
}

#[test]
fn what_does_not_fit_is_refused() {
    let v = |uefi, a, starts| Volume::new(0, 1, [uefi, 1, 1], a, None, starts).is_some();
    assert!(v(1, sys("1", 1), Which::A) && v(File::Uefi.most(), sys("1", File::Copy(Which::A).most()), Which::A));
    assert!(!v(0, sys("1", 1), Which::A) && !v(File::Uefi.most() + 1, sys("1", 1), Which::A));
    assert!(!v(1, sys("1", File::Copy(Which::A).most() + 1), Which::A) && !v(1, None, Which::A) && !v(1, sys("1", 1), Which::B));
    for bad in ["", "1\n/evil", "a b", "0123456789012345678901234567890123", "1/2"] { assert!(Version::new(bad).is_none(), "{bad:?}"); }
    // The longest menu there is fits its block.
    let long = "9".repeat(32);
    let v = Volume::new(0, 1, [1, 1, 1], sys(&long, 1), sys(&long, 1), Which::B).unwrap();
    let mut menu = [0; BLOCK];
    v.menu(&mut menu);
    assert!(menu[BLOCK - 1] == b'\n' && menu.trim_ascii_end().ends_with(b"limine-start.bin"), "the last line is whole");
    assert_eq!(versions_in(&menu), [Version::new(&long); 2]);
}
