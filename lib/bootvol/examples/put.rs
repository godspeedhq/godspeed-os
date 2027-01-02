// SPDX-License-Identifier: MIT OR Apache-2.0
//! Put the volume in a disk image: `put <image> <first block> <BOOTX64.EFI> <limine-bios.sys> <limine-start.bin> <kernel A> [<kernel B>]`. For trying what `os install` writes.
use godspeed_bootvol::*;
use std::io::{Seek, SeekFrom, Write};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let files: Vec<Vec<u8>> = a[2..].iter().map(|p| std::fs::read(p).expect(p)).collect();
    let first: u64 = a[1].parse().expect("a block number");
    let sys = |k: usize, v: &str| files.get(k).map(|f| System { version: Version::new(v).unwrap(), bytes: f.len() as u32 });
    let v = Volume::new(first as u32, 7, [0, 1, 2].map(|k| files[k].len() as u32), sys(3, "0.36.0"), sys(4, "0.35.0"), Which::A).expect("they fit");
    let mut img = std::fs::OpenOptions::new().write(true).open(&a[0]).expect("the image");
    for at in 0..BLOCKS {
        let mut b = [0; BLOCK];
        match v.block(at, &mut b) {
            Holds::Nothing => continue,
            Holds::Made => {}
            Holds::Of(f, from) => {
                let f = &files[match f { File::Uefi => 0, File::Bios => 1, File::Start => 2, File::Copy(Which::A) => 3, _ => 4 }][from as usize..];
                let n = f.len().min(BLOCK);
                b[..n].copy_from_slice(&f[..n]);
            }
        }
        img.seek(SeekFrom::Start((first + at) * BLOCK as u64)).and_then(|_| img.write_all(&b)).expect("write");
    }
}
