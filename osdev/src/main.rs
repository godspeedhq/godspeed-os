// SPDX-License-Identifier: Apache-2.0
// 18.2: `unsafe` is FORBIDDEN outside the four kernel layers and the SDK`s audited ABI.
// `unsafe_check.py` greps for it; this makes the COMPILER refuse it, which catches what a
// grep cannot - unsafe produced by a macro, or spelled across lines. `deny` rather than
// `forbid` for exactly one reason: the exported `service_main` symbol needs
// `#[allow(unsafe_code)]`, because a `#[no_mangle]` declaration is itself covered by this
// lint (a colliding symbol is a soundness hole). `forbid` cannot be relaxed even there.
#![deny(unsafe_code)]
//! `osdev` - host-side developer CLI (§17).
//!
//! Commands:
//!   osdev new <name>        - scaffold a new service (NOT IMPLEMENTED: `todo!()`)
//!   osdev build             - build kernel + all services
//!   osdev run               - boot in QEMU (--smp N)
//!   osdev publish           - package + serve a service (NOT IMPLEMENTED: `todo!()`)
//!   osdev restart <service> - restart a service in the running OS
//!   osdev logs <service>    - tail service logs
//!   osdev status <service>  - show state + assigned core (NOT IMPLEMENTED: `todo!()`)
//!   osdev caps <service>    - show held capabilities (NOT IMPLEMENTED: `todo!()`)
//!   osdev test identity         - run §22 identity test suite (24 cases)
//!   osdev test identity-brutal  - run brutal identity tests + SMP escalation (Milestone 15)
//!   osdev test property         - run §22 property test suite
//!   osdev test property-brutal  - run brutal property tests BP1-BP10 (Milestone 16)
//!   osdev test fuzz         - run §22 fuzz test suite (Milestone 10)
//!   osdev test fuzz-brutal  - run brutal fuzz tests BF1-BF8 (Milestone 17)
//!   osdev test stress       - run §22 stress test suite (Milestone 11)
//!   osdev test stress-brutal - run brutal stress tests BS1-BS10 (Milestone 18)
//!   osdev test perf         - run §22 performance benchmark suite (Milestone 12)
//!   osdev test perf-brutal  - run brutal performance benchmarks BP1-BP10 (Milestone 19)
//!   osdev test adv          - run §22 adversarial / red-team test suite (Milestone 13)
//!   osdev test adv-brutal   - run brutal adversarial tests BA1-BA10 (Milestone 20)
//!   osdev test chaos        - run §22 chaos / graceful-degradation test suite (Milestone 14)
//!   osdev test chaos-brutal - run brutal chaos tests BC1-BC7 (Milestone 21)
//!   osdev test shell        - scripted shell suite (help, cores, status, unknown, and much more)
//!   osdev test <other>      - many more suites; `cmd_test` below is the full list
//!   osdev test kinds shell  - several suites, one after another, with the rule checks run once
//!   osdev image [--mode M]  - build + create bootable USB image (build/os-usb.img); M=bare-metal|perf|perf-brutal|identity|stress|adv|chaos|fuzz|s8 and more (`cmd_image`)
//!   osdev conform           - the enforcement layer's front door (`docs/conformance.md`)
//!   osdev validate | mkfs | script-disk | shell

mod crc32;
mod service_file;
mod disk_image;
mod qemu;
mod fs_model;
mod shell_test;
mod validator;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "osdev", about = "GodspeedOS developer CLI")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Scaffold a new service.
    New { name: String },
    /// Build the kernel and all services.
    Build,
    /// Boot the OS in QEMU.
    Run {
        #[arg(long, default_value = "4")]
        smp: u32,
    },
    /// Package and publish a service update.
    Publish { service: Option<String> },
    /// Restart a running service (sends command to OS via control serial port).
    Restart {
        service: String,
        /// Core to restart the service on (§9.2).  Omit for the supervisor's round-robin.
        #[arg(long)]
        core: Option<u32>,
    },
    /// Tail log output for a service.
    Logs { service: String },
    /// Show service state and assigned core.
    Status { service: String },
    /// Show capabilities held by a service.
    Caps { service: String },
    /// Run a test suite by name (`identity`, `fs-all`, `shell`, ...; see `cmd_test`).
    /// Several run one after another, each to its end whatever the others do, and the checks once.
    Test { #[arg(required = true)] suites: Vec<String> },
    /// Build + create the bootable USB image at build/os-usb.img without launching QEMU.
    /// (Distinct from `osdev run`, which writes the QEMU/BIOS image at build/os.img.)
    /// Flash to USB with Rufus (DD mode) or `dd`.
    Image {
        /// Supervisor feature baked into the image.
        ///
        /// bare-metal  - the daily-driver set, settling at `gsh>`; no ping/pong, no probe services (default)
        /// perf        - regular perf probes B1-B10
        /// perf-brutal - brutal perf probes BP1-BP10
        /// identity    - identity-only probes (WatchSerial tests; WithRestart needs COM2)
        /// stress      - S1-S10 stress probes; self-contained, no harness required
        /// adv         - A1-A20 adversarial probes; self-contained, no harness required
        /// chaos       - C2-C7 chaos probes; self-contained, no harness required (C1/C4 use bare-metal + HW reconfiguration)
        #[arg(long, default_value = "bare-metal")]
        mode: String,
    },
    /// Boot the OS in QEMU with an interactive shell on stdin/stdout. With `--cmd`, boot, type each
    /// line at the prompt in turn with nobody present, print what came back, and stop (`backlog/61`).
    Shell {
        #[arg(long, default_value = "4")]
        smp: u32,
        /// A line to type at the gsh> prompt; repeat for more. Each waits for a fresh prompt.
        #[arg(long)]
        cmd: Vec<String>,
        /// The bound on the whole scripted run, boot included, in seconds.
        #[arg(long, default_value = "120")]
        secs: u64,
    },
    /// Validate all service contracts against the JSON schema.
    Validate,
    /// Check the tree against every rule this project enforces, and fix what is decidable.
    ///
    /// The front door to the enforcement layer: it fixes what has one right answer (dashes, line
    /// endings) and REPORTS what needs a decision, naming which Commandment a violation breaks.
    /// `--check` changes nothing, which is what CI wants. See `docs/conformance.md`.
    Conform {
        /// Report everything and change nothing (non-zero if anything would change).
        #[arg(long)]
        check: bool,
        /// Prove the rendered OUTPUT is right, against `tests/conformance/ui/*.case`.
        #[arg(long)]
        selftest: bool,
        /// Every rule, its code and its Commandment, with the code legend.
        #[arg(long)]
        list: bool,
        /// The long form for one rule code, e.g. `GS0004`.
        #[arg(long, value_name = "CODE")]
        explain: Option<String>,
    },
    /// Format a disk image with a GodspeedOS filesystem superblock (docs/persistence.md §6).
    Mkfs { image: String },
    /// Build a flashable GSFS data disk with a `.gsh` script baked in (run it on hardware).
    ScriptDisk { out: String, script: String },
    /// Build one built-in service and pack it as a signed `.gsp`, for `restart <service> with <file>.gsp` on a
    /// development image (backlog/fixed/149). Signed with the development key, never the package key.
    ServiceFile {
        service: String,
        /// The board it is for: x86, pi2, pi4 or visionfive.
        #[arg(long, default_value = "x86")]
        board: String,
        /// Pack a stand-in that misbehaves in the service's place (`tests/stuck`): deaf, mute, wrong or late;
        /// or, for net-stack, `bad-network`: itself, with frames lost, repeated, reordered and damaged.
        #[arg(long)]
        stuck: Option<String>,
    },
    /// Pack a built system as a signed release, for `os upgrade from <file>` (`utilities/74_os.md`). Signed with the system key, never another.
    SystemFile {
        /// The kernel file of a finished build, `build/kernel-x86.elf` for a PC.
        kernel: String,
        /// Where to write it.
        #[arg(long, default_value = "build/godspeed-system.gsp")]
        out: String,
        /// Sign an image that was built with `--development`, for trying one out. A release never is.
        #[arg(long)]
        development: bool,
        /// Put it in this registry folder as well, as its newest system for that machine (`docs/self-hosted-registry.md` 7).
        #[arg(long)]
        registry: Option<String>,
    },
}

fn main() {
    let cli = Cli::parse();

    match cli.command {
        Commands::New { name }       => cmd_new(&name),
        Commands::Build              => cmd_build(),
        Commands::Run { smp }        => cmd_run(smp),
        Commands::Publish { service}        => cmd_publish(service.as_deref()),
        Commands::Restart { service, core } => cmd_restart(&service, core),
        Commands::Logs { service }   => cmd_logs(&service),
        Commands::Status { service } => cmd_status(&service),
        Commands::Caps { service }   => cmd_caps(&service),
        Commands::Test { suites }    => match &suites[..] {
            [one] => { known_suites(&[one]); cmd_test(one) }
            many => {
                let many: Vec<&str> = many.iter().map(|s| s.as_str()).collect();
                known_suites(&many);
                run_each("test", "", &many)
            }
        },
        Commands::Image { mode }     => cmd_image(&mode),
        Commands::Shell { smp, cmd, secs } => cmd_shell(smp, &cmd, secs),
        Commands::Validate           => cmd_validate(),
        Commands::Conform { check, selftest, list, explain } =>
            cmd_conform(check, selftest, list, explain.as_deref()),
        Commands::Mkfs { image }     => cmd_mkfs(&image),
        Commands::ScriptDisk { out, script } => cmd_script_disk(&out, &script),
        Commands::ServiceFile { service, board, stuck } => { service_file::cmd(&service, &board, stuck.as_deref()); }
        Commands::SystemFile { kernel, out, development, registry } => service_file::system_cmd(&kernel, &out, development, registry.as_deref()),
    }
}

// On-disk format - MUST match `services/fs` (docs/persistence.md §6.6/§6.10/§6.12/§6.15, GSFS0008).
// 512-byte blocks (= one AHCI sector = one block-IPC request), so block number = LBA.
// Three structures: superblock + free bitmap + self-describing directory tree (no inode
// table, no global file cap). All capacity-bearing fields are u64. GSFS0008: every block
// self-verifies with a CRC32 - superblock, each directory block, and each file-data block -
// and a BACKUP superblock copy sits at the last block (mount falls back to it). Files are a
// contiguous extent (`type`=1) or, when no contiguous run is free, fragmented (`type`=3) with
// `first_block` → a CRC'd extent block listing the runs. The host writer only ever bakes into
// a fresh disk, so it always writes contiguous files (`type`=1); the fragmented path is fs-only.
//   Superblock @ LBA 0 (and a copy @ total_blocks-1): magic[8] "GSFS0008" (FROZEN - versioning is
//     now the feature masks, never a new magic), version u32=8, block_size u32=512, total_blocks
//     u64, bitmap_start u64=1, bitmap_blocks u64, data_start u64, root_first_block u64,
//     root_block_count u64, free_blocks u64, flags u32, label_len u8, label[31],
//     journal_start u64 @108, journal_blocks u64 @116, feature_compat u32 @124,
//     feature_ro_compat u32 @128, feature_incompat u32 @132, sb_crc32 u32 @136 (CRC over @0..136).
//   Free bitmap @ LBA bitmap_start..journal_start: 1 bit/block (set=used), 4096 bits/block.
//     The last block (backup superblock) is reserved used.
//   Journal @ LBA journal_start..data_start: reserved crash-consistency region (Phase C).
//   Directory entry (file_record, 64 B): type u8 (0 free|1 file|2 dir|3 frag) @0, name_len u8 @1,
//     name[38] @2, size u64 @40, first_block u64 @48, block_count u64 @56. 7 per block;
//     bytes 448..452 hold the block's CRC32 over its 448-byte record region.
//   File-data block: 508 bytes payload + CRC32 @508. A file of N bytes spans ceil(N/508) blocks.
//   Root is a dir at root_first_block (its extent lives in the superblock; it has no parent).
const FS_SB_MAGIC: &[u8; 8] = b"GSFS0008";
const FS_BLOCK_SIZE: u32 = 512;
const FS_BITS_PER_BMBLOCK: u64 = (FS_BLOCK_SIZE as u64) * 8; // 4096
// GSFS0008 feature masks + the superblock CRC offset they pushed from @124 to @136.
const FS_FEAT_COMPAT_OFF: usize = 124;
const FS_FEAT_RO_COMPAT_OFF: usize = 128;
const FS_FEAT_INCOMPAT_OFF: usize = 132;
const FS_SB_CRC_OFF: usize = 136; // CRC32 over [0..136) - covers the masks
const FS_FEAT_COMPAT_BACKUP_SB: u32 = 0x1; // a fresh host-baked disk always has the backup superblock
const FS_ITYPE_DIR: u8 = 2;
const FS_JOURNAL_BLOCKS: u64 = 64; // reserved journal region (must match services/fs JOURNAL_BLOCKS)
const FS_RECS_PER_BLOCK: usize = 7; // directory records per block (8th slot region is the CRC trailer)
const FS_DIR_REC_REGION: usize = FS_RECS_PER_BLOCK * 64; // 448 - CRC covers [0..448)
const FS_DATA_PAYLOAD: usize = 508; // file-data block payload; CRC32 trailer @508

/// Stamp a directory block's CRC32 trailer (over its 448-byte record region) at offset 448.
fn fs_dir_stamp_crc(block: &mut [u8]) {
    let c = crc32::crc32(&block[..FS_DIR_REC_REGION]);
    block[FS_DIR_REC_REGION..FS_DIR_REC_REGION + 4].copy_from_slice(&c.to_le_bytes());
}

/// Write a GodspeedOS (GSFS0008) superblock + free bitmap + an empty root directory into
/// `path`, preserving the rest of the image. Geometry is derived from the image size.
fn format_superblock(path: &str) {
    let mut data = std::fs::read(path)
        .unwrap_or_else(|e| { eprintln!("mkfs: cannot read {}: {}", path, e); std::process::exit(1); });
    let total_blocks = data.len() as u64 / FS_BLOCK_SIZE as u64;
    let bitmap_start: u64 = 1;
    let bitmap_blocks = (total_blocks + FS_BITS_PER_BMBLOCK - 1) / FS_BITS_PER_BMBLOCK; // ceil
    let journal_start = bitmap_start + bitmap_blocks;
    let journal_blocks = FS_JOURNAL_BLOCKS;
    let data_start = journal_start + journal_blocks;
    let root_first_block = data_start;
    let root_block_count: u64 = 1;
    let used_through = data_start + root_block_count; // blocks [0..used_through) are used
    if total_blocks < used_through + 2 {
        eprintln!("mkfs: image too small ({} bytes)", data.len());
        std::process::exit(1);
    }
    let backup_lba = total_blocks - 1; // GSFS0008: backup superblock at the last block
    let free_blocks = total_blocks - used_through - 1; // -1 for the reserved backup block

    // Superblock (LBA 0).
    let mut sb = [0u8; 512];
    sb[0..8].copy_from_slice(FS_SB_MAGIC);
    sb[8..12].copy_from_slice(&8u32.to_le_bytes());            // version (frozen magic; masks evolve)
    sb[12..16].copy_from_slice(&FS_BLOCK_SIZE.to_le_bytes());  // block_size
    sb[16..24].copy_from_slice(&total_blocks.to_le_bytes());
    sb[24..32].copy_from_slice(&bitmap_start.to_le_bytes());
    sb[32..40].copy_from_slice(&bitmap_blocks.to_le_bytes());
    sb[40..48].copy_from_slice(&data_start.to_le_bytes());
    sb[48..56].copy_from_slice(&root_first_block.to_le_bytes());
    sb[56..64].copy_from_slice(&root_block_count.to_le_bytes());
    sb[64..72].copy_from_slice(&free_blocks.to_le_bytes());
    sb[72..76].copy_from_slice(&1u32.to_le_bytes());           // flags: the drive in use, as after `drives use`
    sb[76] = 0;                                                // label_len
    sb[108..116].copy_from_slice(&journal_start.to_le_bytes());
    sb[116..124].copy_from_slice(&journal_blocks.to_le_bytes());
    // GSFS0008 feature masks: a fresh disk has the backup superblock (compat), no ro_compat, no
    // fragmented file yet (incompat). The host only bakes contiguous files, so incompat stays 0.
    sb[FS_FEAT_COMPAT_OFF..FS_FEAT_COMPAT_OFF + 4].copy_from_slice(&FS_FEAT_COMPAT_BACKUP_SB.to_le_bytes());
    sb[FS_FEAT_RO_COMPAT_OFF..FS_FEAT_RO_COMPAT_OFF + 4].copy_from_slice(&0u32.to_le_bytes());
    sb[FS_FEAT_INCOMPAT_OFF..FS_FEAT_INCOMPAT_OFF + 4].copy_from_slice(&0u32.to_le_bytes());
    let sb_crc = crc32::crc32(&sb[..FS_SB_CRC_OFF]);
    sb[FS_SB_CRC_OFF..FS_SB_CRC_OFF + 4].copy_from_slice(&sb_crc.to_le_bytes());
    data[0..512].copy_from_slice(&sb);                         // primary
    let bk = (backup_lba as usize) * 512;                      // backup at the last block
    data[bk..bk + 512].copy_from_slice(&sb);

    // Zero the bitmap region, then mark blocks [0..used_through) used (superblock + bitmap +
    // journal + the root directory block), plus the reserved backup-superblock block.
    let bm = (bitmap_start as usize) * 512;
    let bm_end = (journal_start as usize) * 512;
    for b in &mut data[bm..bm_end] { *b = 0; }
    for blk in 0..used_through as usize {
        data[bm + blk / 8] |= 1 << (blk % 8);
    }
    data[bm + (backup_lba / 8) as usize] |= 1 << (backup_lba % 8);

    // Zero the root directory block, then stamp its CRC trailer (no entries yet).
    let rd = (root_first_block as usize) * 512;
    for b in &mut data[rd..rd + 512] { *b = 0; }
    fs_dir_stamp_crc(&mut data[rd..rd + 512]);

    std::fs::write(path, &data)
        .unwrap_or_else(|e| { eprintln!("mkfs: cannot write {}: {}", path, e); std::process::exit(1); });
    println!("mkfs: formatted {} GSFS0008 ({} blocks, bitmap {}..{}, journal {}..{}, data from {}, backup@{}, {} free)",
             path, total_blocks, bitmap_start, journal_start, journal_start, data_start, root_first_block, backup_lba, free_blocks);
}

fn cmd_mkfs(image: &str) {
    format_superblock(image);
    gsfs_layout(image);
}

/// The standard tree `fs` lays down when it formats a disk (`services/fs`, `LAYOUT`;
/// `docs/filesystem-layout.md`). Kept in step with that list by hand: it is five names.
const FS_LAYOUT: [&str; 5] = ["system/services", "system/utilities", "system/shared", "system/scratch", "users/default"];

/// Give a freshly formatted image the standard tree, as `drives flash` does on the machine. Called by the
/// operator-facing builders (`mkfs`, `script-disk`) and by the script suite, whose `selfcheck` checks the
/// tree; the other fixtures keep the bare format, because several suites count the directories and records
/// on the disk they built.
fn gsfs_layout(path: &str) {
    let mut data = std::fs::read(path)
        .unwrap_or_else(|e| { eprintln!("layout: cannot read {}: {}", path, e); std::process::exit(1); });
    let rdu = |d: &[u8], o: usize| u64::from_le_bytes(d[o..o + 8].try_into().unwrap());
    let total_blocks = rdu(&data, 16);
    let bitmap_start = rdu(&data, 24) as usize;
    let data_start = rdu(&data, 40);
    let root = rdu(&data, 48);
    let mut free_blocks = rdu(&data, 64);
    for dir in FS_LAYOUT {
        let mut cur = root;
        for comp in dir.split('/') {
            // An existing child of that name, or a new directory block for it.
            let found = (0..FS_RECS_PER_BLOCK).find_map(|slot| {
                let r = (cur as usize) * 512 + slot * 64;
                let n = data[r + 1] as usize;
                (data[r] == FS_ITYPE_DIR && &data[r + 2..r + 2 + n] == comp.as_bytes()).then(|| rdu(&data, r + 48))
            });
            cur = match found {
                Some(b) => b,
                None => {
                    let blk = (data_start..total_blocks - 1)
                        .find(|&b| data[bitmap_start * 512 + (b / 8) as usize] & (1u8 << (b % 8)) == 0)
                        .unwrap_or_else(|| { eprintln!("layout: image full"); std::process::exit(1); });
                    data[bitmap_start * 512 + (blk / 8) as usize] |= 1u8 << (blk % 8);
                    free_blocks -= 1;
                    let off = (blk as usize) * 512;
                    for b in &mut data[off..off + 512] { *b = 0; }
                    fs_dir_stamp_crc(&mut data[off..off + 512]);
                    let pd = (cur as usize) * 512;
                    let slot = (0..FS_RECS_PER_BLOCK).find(|&k| data[pd + k * 64] == 0)
                        .unwrap_or_else(|| { eprintln!("layout: a directory is full"); std::process::exit(1); });
                    let r = pd + slot * 64;
                    data[r] = FS_ITYPE_DIR;
                    data[r + 1] = comp.len() as u8;
                    data[r + 2..r + 2 + comp.len()].copy_from_slice(comp.as_bytes());
                    data[r + 40..r + 48].copy_from_slice(&0u64.to_le_bytes());
                    data[r + 48..r + 56].copy_from_slice(&blk.to_le_bytes());
                    data[r + 56..r + 64].copy_from_slice(&1u64.to_le_bytes());
                    fs_dir_stamp_crc(&mut data[pd..pd + 512]);
                    blk
                }
            };
        }
    }
    data[64..72].copy_from_slice(&free_blocks.to_le_bytes());
    let sb_crc = crc32::crc32(&data[..FS_SB_CRC_OFF]);
    data[FS_SB_CRC_OFF..FS_SB_CRC_OFF + 4].copy_from_slice(&sb_crc.to_le_bytes());
    let bk = ((total_blocks - 1) as usize) * 512;
    let sb_copy: Vec<u8> = data[0..512].to_vec();
    data[bk..bk + 512].copy_from_slice(&sb_copy);
    std::fs::write(path, &data)
        .unwrap_or_else(|e| { eprintln!("layout: cannot write {}: {}", path, e); std::process::exit(1); });
    println!("layout: /{} into {}", FS_LAYOUT.join(", /"), path);
}

/// Bake a file into a GSFS0008 image (host-side mirror of the `fs` write path) - used to ship a
/// `.gsh` script on a flashable data disk, so the OS can `run /suite.gsh` on hardware with no
/// on-device authoring. Allocates a contiguous extent, writes the content, adds a root
/// `file_record`, and updates the free count. Intended right after `format_superblock` (minimal,
/// unfragmented layout). `name` ≤ 38 bytes; fits in the single root directory block (7 entries).
fn gsfs_add_file(path: &str, name: &str, content: &[u8]) {
    gsfs_add_file_in(path, "", name, content)
}

/// [`gsfs_add_file`] into the directory `dir` (`users/default`; empty for the root), which `gsfs_layout` has made: a
/// directory block holds seven entries, and the root spends two on the standard tree.
fn gsfs_add_file_in(path: &str, dir: &str, name: &str, content: &[u8]) {
    let mut data = std::fs::read(path)
        .unwrap_or_else(|e| { eprintln!("bake: cannot read {}: {}", path, e); std::process::exit(1); });
    if data.len() < 512 || &data[0..8] != FS_SB_MAGIC {
        eprintln!("bake: {} is not a GSFS0008 image", path); std::process::exit(1);
    }
    if name.len() > 38 { eprintln!("bake: name '{}' too long (max 38)", name); std::process::exit(1); }
    let rdu = |d: &[u8], o: usize| u64::from_le_bytes(d[o..o + 8].try_into().unwrap());
    let total_blocks = rdu(&data, 16);
    let bitmap_start = rdu(&data, 24) as usize;
    let data_start   = rdu(&data, 40);
    let root_first   = rdu(&data, 48) as usize;
    let mut free_blocks = rdu(&data, 64);

    // GSFS0008: a data block holds 508 payload bytes + a CRC32 trailer, so a file spans
    // ceil(content/508) blocks.
    let nblocks = (((content.len() as u64) + FS_DATA_PAYLOAD as u64 - 1) / FS_DATA_PAYLOAD as u64).max(1);
    // First run of `nblocks` free, contiguous blocks at/after data_start (set bit = used).
    let mut first = data_start.max(1);
    loop {
        if first + nblocks > total_blocks {
            eprintln!("bake: image too small for /{} ({} blocks needed)", name, nblocks);
            std::process::exit(1);
        }
        let mut all_free = true;
        for k in 0..nblocks {
            let blk = first + k;
            if data[bitmap_start * 512 + (blk / 8) as usize] & (1u8 << (blk % 8)) != 0 {
                all_free = false; break;
            }
        }
        if all_free { break; }
        first += 1;
    }
    // Mark the extent used; update the free count.
    for k in 0..nblocks {
        let blk = first + k;
        data[bitmap_start * 512 + (blk / 8) as usize] |= 1u8 << (blk % 8);
    }
    free_blocks -= nblocks;
    data[64..72].copy_from_slice(&free_blocks.to_le_bytes());
    // Re-stamp the superblock CRC32 (@136, GSFS0008) - we just mutated a superblock field (free count).
    let sb_crc = crc32::crc32(&data[..FS_SB_CRC_OFF]);
    data[FS_SB_CRC_OFF..FS_SB_CRC_OFF + 4].copy_from_slice(&sb_crc.to_le_bytes());
    // Keep the backup superblock (last block, GSFS0008) in sync with the primary.
    let bk = ((total_blocks - 1) as usize) * 512;
    let sb_copy: Vec<u8> = data[0..512].to_vec();
    data[bk..bk + 512].copy_from_slice(&sb_copy);
    // Write the content into the extent as 508-byte payloads, each with its CRC32 trailer @508
    // (mirror of the on-disk `fs` data_write). The tail of the last block stays zero-padded.
    for k in 0..nblocks as usize {
        let blk_off = ((first as usize) + k) * 512;
        let s = k * FS_DATA_PAYLOAD;
        let e = (s + FS_DATA_PAYLOAD).min(content.len());
        if s < content.len() { data[blk_off..blk_off + (e - s)].copy_from_slice(&content[s..e]); }
        let crc = crc32::crc32(&data[blk_off..blk_off + FS_DATA_PAYLOAD]);
        data[blk_off + FS_DATA_PAYLOAD..blk_off + FS_DATA_PAYLOAD + 4].copy_from_slice(&crc.to_le_bytes());
    }
    // Add a file_record to the directory's block, in the first free 64-byte slot (type 0 = free).
    let mut rd = root_first * 512;
    for comp in dir.split('/').filter(|c| !c.is_empty()) {
        rd = (0..FS_RECS_PER_BLOCK).map(|slot| rd + slot * 64)
            .find(|&r| data[r] == FS_ITYPE_DIR && &data[r + 2..r + 2 + data[r + 1] as usize] == comp.as_bytes())
            .map(|r| rdu(&data, r + 48) as usize * 512)
            .unwrap_or_else(|| { eprintln!("bake: no directory /{} in {}", dir, path); std::process::exit(1); });
    }
    let mut placed = false;
    for slot in 0..FS_RECS_PER_BLOCK {
        let r = rd + slot * 64;
        if data[r] == 0 {
            data[r] = 1;                                    // type = file
            data[r + 1] = name.len() as u8;                 // name_len
            data[r + 2..r + 2 + name.len()].copy_from_slice(name.as_bytes());
            data[r + 40..r + 48].copy_from_slice(&(content.len() as u64).to_le_bytes()); // size
            data[r + 48..r + 56].copy_from_slice(&first.to_le_bytes());                  // first_block
            data[r + 56..r + 64].copy_from_slice(&nblocks.to_le_bytes());                // block_count
            placed = true;
            break;
        }
    }
    if !placed { eprintln!("bake: directory /{} is full", dir); std::process::exit(1); }
    // Re-stamp the directory block's CRC trailer after mutating its records.
    fs_dir_stamp_crc(&mut data[rd..rd + 512]);
    std::fs::write(path, &data)
        .unwrap_or_else(|e| { eprintln!("bake: cannot write {}: {}", path, e); std::process::exit(1); });
    println!("bake: wrote /{}{}{} ({} bytes, {} block(s) at {}) into {}", dir, if dir.is_empty() { "" } else { "/" }, name, content.len(), nblocks, first, path);
}

/// `osdev script-disk <out> <script>` - produce a flashable GSFS data disk with `<script>` baked
/// in as `/<basename>`. Boot the OS with this disk attached and `run /<basename>` - the way to
/// ship a self-checking suite to hardware (`dd` it to the data drive). Default 16 MiB.
fn cmd_script_disk(out: &str, script: &str) {
    let content = std::fs::read(script)
        .unwrap_or_else(|e| { eprintln!("script-disk: cannot read {}: {}", script, e); std::process::exit(1); });
    let name = std::path::Path::new(script).file_name()
        .and_then(|s| s.to_str()).unwrap_or("suite.gsh");
    if let Some(parent) = std::path::Path::new(out).parent() { let _ = std::fs::create_dir_all(parent); }
    std::fs::write(out, vec![0u8; 16 * 1024 * 1024])
        .unwrap_or_else(|e| { eprintln!("script-disk: cannot create {}: {}", out, e); std::process::exit(1); });
    format_superblock(out);
    gsfs_layout(out);
    gsfs_add_file(out, name, &content);
    println!("script-disk: {} ready - flash it to the data drive, then `run /{}`", out, name);
}

fn cmd_new(name: &str) {
    todo!("scaffold service directory, Cargo.toml, src/main.rs, contracts/{name}.toml from template")
}

/// Force a clean rebuild of the supervisor (kernel target) before a build mode runs.
///
/// Every build mode compiles the supervisor with a different spawn-set feature.
/// When switching modes, cargo can return a `supervisor.elf` whose mtime is OLDER
/// than a previously-built kernel, so the kernel's `rerun-if-changed` on
/// `supervisor.elf` never fires and the kernel keeps a STALE embedded supervisor -
/// the resulting image/test then runs the *previous* mode's spawn set. Cleaning
/// guarantees a fresh mtime so the kernel re-embeds the supervisor this mode built.
/// Every `cmd_build_*` calls this first; `cmd_image` therefore does not need to.
fn clean_supervisor() {
    let _ = std::process::Command::new("cargo")
        .args(["clean", "--release", "-p", "supervisor",
               "--target", "x86_64-unknown-none"])
        .status();
}

/// Fail the build on any mechanically-checkable Commandment violation, BEFORE compiling anything.
///
/// Before, not after: a violation caught at write time costs 227 ms, and the same violation caught at
/// merge time costs a review cycle and a rebase. Running first also means the loud output is the last
/// thing on screen when it fails, instead of being buried under cargo.
///
/// `--selftest` runs alongside the checks and is not optional. A check can be silently weakened -
/// narrow a regex, shrink a scan - and the ordinary run will still print PASS over code it stopped
/// looking at. Only the probe corpus notices, so the corpus runs every time the checks do.
/// The OTHER checkers the ARM build paths have always run, and this one never did.
///
/// `scripts/arm_build.py` gates on commandments + dash + unsafe + arch-boundary + arch-seam +
/// contracts. This path gated on commandments alone, so four of those were enforced on one build
/// path and therefore on none: an `arch::x86_64::` reference from the neutral `smp/` layer was
/// committed and shipped from here, and only the ARM build refused it - days later, by accident.
///
/// Listed explicitly rather than discovered from the directory, so that ADDING a checker is a
/// decision, not something that silently changes what a build enforces. It is ONE decision: the board
/// builds read this list (`scripts/build_gates.py`), as `conform.py` does. They each carried their own
/// copy of seven until 2026-10-10, and every checker added since had been added here alone
/// (backlog/fixed/80 T8).
const EXTRA_CHECKS: &[&str] = &[
    "scripts/dash_check.py",
    "scripts/unsafe_check.py",
    "scripts/arch_boundary_check.py",
    "scripts/arch_seam_check.py",
    "scripts/contract_check.py",
    // EVERY SYSCALL IS GATED, or ungated by record with its reason (backlog/90 C4). The pins in
    // `commandments.py` read the syscall NAMES and NUMBERS; nothing looked inside a handler, so 15 gate
    // mutations of dispatch.rs were caught by 0 checks. This one reads each arm's gates, pins their
    // signatures, and runs its own 18 mutants every time (about 6 s).
    "scripts/syscall_gate_check.py",
    // The ORDERS MISCIS-Lean's handshake and lifecycle proofs rest on (`Handshake.lean`'s `Code.kernel`, D37,
    // the kill path). No tool interleaves threads, so a swapped pair of SeqCst stores compiled and passed every
    // test. Reads `scheduler.rs` and runs its own mutants every time.
    "scripts/source_order_check.py",
    // WHO CAN EVER HOLD A PRIVILEGE (MISCIS-Lean CAP-L11). The Lean model's grant table is generated from the
    // privileges Commandment VII pins per spawn row; this fails if the two differ, or if the supervisor sets a
    // spawn's privileges anywhere VII does not read. Runs its own mutants every time.
    "scripts/grant_table_check.py",
    // WHICH SECTION 22 TESTS A PROOF STANDS BEHIND (backlog/fixed/123). Each test has one row in
    // `verification/miscis-lean/docs/test-map.md`: proved, partly, or outside the model, with the theorems; this
    // fails on a test with no row, a row for no test, or a theorem the axiom audit does not print. Runs its own
    // mutants every time.
    "scripts/test_map_check.py",
    // A doc that names a FUNCTION must name one that exists. `doc_refs.py` checks the other half
    // (paths), and a RENAME breaks this half silently because the prose still reads correctly -
    // four had rotted when this was written, including one in CLAUDE.md pointing at a file an
    // amendment in the same document had deleted.
    "scripts/doc_symbols_check.py",
    // A CRLF `extlinux.conf` boots nothing while showing a perfect menu (backlog/fixed/26). x86 does not
    // use extlinux, but this path is where an image is built on the machine that PRODUCES the CRLF,
    // and the rule above is the whole reason this list exists: a checker on one build path is a
    // checker on none.
    "scripts/line_ending_check.py",

    // ---- THE DOCUMENTATION LAYER, wired here 2026-09-26 -----------------------------------------
    //
    // These seven existed and worked and were on NO developer build path. They ran only in
    // `build.yml`, which is `workflow_dispatch`-only and paused, and in `release.yml`, which fires
    // on a `v*` tag - so documentation was effectively checked AT RELEASE. That is too late by
    // construction, and v0.20.0 is the worked example: its tag-triggered run failed late and the
    // release shipped with no artefacts at all.
    //
    // It is also why the 2026-09-26 audit found 233 defects across `docs/`, `utilities/`,
    // `website/src/` and the code comments. Every one of them would have had to pass a gate that
    // never ran. The rule in the comment directly above applies to itself: a checker on one build
    // path is a checker on none.
    //
    // Cost, measured: ~11.5 s for all eight together, on a build that compiles a kernel and twenty
    // services. The alternatives were "find out at release" and "find out in an audit".
    "scripts/doc_refs.py",
    "scripts/docs_index_check.py",
    "scripts/facts_check.py",
    "scripts/foreign_word_check.py",
    "scripts/line_ref_check.py",
    "scripts/site_check.py",
    "scripts/backlog_check.py",
    // A documented INVOCATION must work: `gsh> dir long /` lists a directory NAMED `long` and
    // discards the path, and `osdev test blockdev-ahci` names a suite that does not exist. Both
    // shipped. Reads `SUBCMD_FIRST` and osdev's own `match suite`, so it cannot drift from them.
    "scripts/doc_command_check.py",
    // Every word Tab can reach answers `help` (conventions rule 2) and Tab offers `help` at every depth
    // (rule 9). 22 first-level words had no help and `chaos kill-storm help` read `help` as a service
    // name; nothing checked. Reads `SUBCMD_FIRST`/`UTILS`/`sub_help` from the shell, so it cannot drift.
    "scripts/subcmd_help_check.py",
    // A driver's WIRE FORMAT tested on the host. A service builds only for its target, so a
    // `#[cfg(test)]` module in one never runs; this compiles each listed dependency-free file with
    // `rustc --test` and runs it, so a wrong byte offset fails a build instead of costing a flash. It
    // also runs the kernel's own host tests (`cargo test -p kernel --lib`) and `tests/host-ipc`
    // (backlog/90 E3, E4), which ran on no automatic path before.
    "scripts/host_test_check.py",
    // The ratchet on arch-conditional code above the kernel (CLAUDE.md 4.1, the standing figure in SHARED-SURFACE.baseline.txt). It ran
    // only in `release.yml`, on a tag, so a rise was caught at release or never: `804f317c` asked
    // `riscv64` a second time in `services/wifi-driver/build.rs`, took the count to 57, and every
    // `osdev build` after it passed. A checker on one build path is a checker on none.
    "scripts/shared_surface_check.py",
    // ONE WAY TO WRITE A SERVICE (backlog/71): raw-SDK calls the standard library already covers may fall
    // and may not rise, per crate, and a new crate starts at zero. On the build path from its first day, so
    // it is never a release-time surprise the way the shared-surface ratchet was.
    "scripts/one_way_check.py",
    // ...and the question underneath it (backlog/71 step 2): may this crate depend on the SDK at all? Only the
    // named exceptions in scripts/SDK-DEPENDENCY.baseline.txt may, each with its reason; a new crate is on `gs`
    // alone, and the list only shrinks.
    "scripts/sdk_dependency_check.py",
    // ...and the promise itself (backlog/71 step 3, docs/compatibility.md): the covered surface - the public `gs`
    // and `gs::driver` items, the utility names, subcommands and record columns, and the contract schema - is
    // held against `scripts/SURFACE.baseline.txt`. Growth is recorded with `--bless`; a removal or change fails
    // until it is recorded, with its reason, by `--accept-break`. Runs its own mutants every time (~2 s).
    "scripts/surface_check.py",
    // ...and the other direction: an ordinary service that needs an SDK item `gs` has no route for. It
    // was on NO build path and had been failing on `main` (10 against a baseline of 8) since the audio
    // and radio drivers arrived, because its driver list is hand-kept. Found by the 2026-10-09 audit;
    // the list was corrected the same day. A checker on one build path is a checker on none.
    "scripts/stdlib_gap_check.py",
    // NO SILENT WAIT IN THE SHELL (backlog/fixed/89, conventions rule 10): every wait the shell makes reads the
    // command's watch, or carries `// quit-ok:` saying why it cannot trap anyone, and those exceptions may
    // fall and may not rise. On the build path from its first day, for the reason above.
    "scripts/quit_wait_check.py",
    // THE PLATFORM FILE (docs/developer-services-design.md 11): every fact `godspeed-platform.toml` publishes
    // to developer tooling is still found where the OS builds from it, and every `build.rs` agrees on the
    // entry symbol and the linker script. The release workflow writes the file with the same script; this is
    // its `--check`, so moving `services/user.ld` or renaming a key fails the next local build rather than
    // every installed `godspeed` CLI.
    "scripts/platform_file.py",

    // ---- AND THE COMMENTS, which the audit above could not finish ------------------------------
    //
    // The eight checkers above cover 163 documents. They do not look at the 27,126 doc-comment
    // lines in 238 Rust files - twice the volume, inside the kernel, and read FIRST, because a
    // comment sits next to the code being changed. The 2026-09-26 sweep corrected
    // `docs/service-ownership.md` for citing `pci::XHCI_FOUND` after step D deleted it, and left
    // the comments citing the same dead static untouched, because nothing looks at comments.
    //
    // Resolution is stricter here than for documents, and it has to be: `doc_symbols_check` counts
    // a name as resolved if it appears anywhere in the source INCLUDING comments, which applied to
    // comments is circular - the comment would satisfy itself. Here a cited name must be in CODE.
    "scripts/comment_symbol_check.py",
    // Every vendor blob under `nonfree/` carries its LICENCE and a PROVENANCE digest that matches
    // its content. The notice must travel with every copy and a repository IS a copy, so a missing
    // licence is a violation in git history rather than an oversight - and a binary with no
    // recorded origin is one nobody can check. See `docs/wifi.md` 8.
    "scripts/nonfree_check.py",
    // WHAT AN IMAGE IS MADE OF (backlog/fixed/163): the table `about sbom` shows is what the lock file, the supervisor's
    // roster and `nonfree/` make now. A crate added without it would leave the machine naming the wrong parts.
    "scripts/sbom.py",

    // The declared Python floor must be the TRUE one. `README.md` tells a contributor they need 3.8,
    // and a hand-measured number is right on the day it is taken and silently wrong afterwards - the
    // lesson `shared_surface_check.py` was written for. Without this, the next script using a `match`
    // statement raises the real floor to 3.10 and a contributor on 3.8 meets the drift as a
    // SyntaxError FROM A CHECKER, which is the worst first experience this repository can offer.
    //
    // This was in `scripts/CONFORM-EXTRA.txt` while the branch that wrote it touched no Rust. That
    // file exists to make such a gap VISIBLE rather than silent, and it is empty again now.
    "scripts/python_floor_check.py",
    // The port's SCOPE: on a branch that works on one ISA, every path it edits must be `arch/<isa>/`
    // or a file `docs/porting.md` marks `+`. It ran only in the paused `build.yml`, so its own
    // cross-check against the guide failed on EVERY branch for six days (the guide gained the radio's
    // `wifi-driver/build.rs` row and the script did not) and nothing said so - `backlog/fixed/80` T2. On
    // any other branch it is silent by design, so it costs nothing here but the guide cross-check.
    "scripts/port_scope_check.py",
    // Every service the supervisor MANAGES is embedded in its image, on every arch. Each board build ran
    // it for its own arch and `osdev build` for none, so x86 - which has no `_built` list in
    // kernel/build.rs - was never checked at all (backlog/fixed/80 T7). With no arguments it checks all four.
    "scripts/service_embed_check.py",
    // Every tracked `.rs` file carries an SPDX licence tag, and it is its tree's licence
    // (docs/licensing.md). Thirteen carried none and nothing noticed (backlog/fixed/80 R1).
    "scripts/spdx_check.py",
    // THE CHECKS ARE ALIVE: a real violation planted for each Commandment check that passes, and the check must
    // fire on it. `commandments.py --selftest` proves the check functions fire on synthetic input; this proves
    // they fire on the real tree through the real file reads. It ran on no build path - it planted into the
    // working tree - and so went five weeks reporting two probes dead since query 29 that nobody saw
    // (backlog/90 E7). It plants only in temporary copies of the tree now, in parallel: about 40 s, measured.
    "scripts/commandments_redteam.py",
];

/// `osdev conform` - forward to `scripts/conform.py` and pass its exit code through.
///
/// DELIBERATELY A SHIM. `conform` stays a script for the same reason the checkers in `EXTRA_CHECKS` do: it IS
/// the enforcement layer, Python is already a hard dependency (this binary refuses to build without
/// it), and re-implementing it in Rust is the optional half `docs/conformance.md` records as declined.
/// A wrapper that forwards cannot drift from the thing it forwards to.
///
/// THE EXIT CODE IS PASSED THROUGH, which is the one thing a wrapper here must get right. `conform`
/// returns non-zero when something needs a decision; a shim that returned 0 anyway would turn a loud
/// failure into a silent one, which is the defect the tool exists to stop.
fn cmd_conform(check: bool, selftest: bool, list: bool, explain: Option<&str>) {
    let mut cmd = std::process::Command::new("python");
    cmd.arg("scripts/conform.py");
    if check { cmd.arg("--check"); }
    if selftest { cmd.arg("--selftest"); }
    if list { cmd.arg("--list"); }
    if let Some(code) = explain { cmd.args(["--explain", code]); }

    match cmd.status() {
        Ok(st) => std::process::exit(st.code().unwrap_or(1)),
        Err(e) => {
            eprintln!("osdev: cannot run scripts/conform.py ({e}).");
            eprintln!("osdev: Python 3.8 or newer must be on PATH as `python` - see README.md, \
                       Requirements. A checker that cannot run is not a checker that passed.");
            std::process::exit(2);
        }
    }
}

fn commandment_check() {
    // Once per run: `osdev test` gates on entry and then some suites build through `cmd_build`, which
    // gates again. The checks take seconds and their answer cannot change within one invocation.
    static CHECKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if CHECKED.swap(true, std::sync::atomic::Ordering::Relaxed) { return; }
    // `run_each` ran them, on these very files.
    if let (Ok(passed), Some(now)) = (std::env::var(PASSED_ON), tree_digest()) {
        if passed == now { println!("checks: passed on these same files at the start of this run"); return; }
        println!("checks: a file changed since the start of this run, so they run again");
    }
    let mut gates: Vec<Vec<&str>> = EXTRA_CHECKS.iter().map(|c| vec![*c]).collect();
    gates.push(vec!["scripts/commandments.py", "--selftest"]);
    gates.push(vec!["scripts/commandments.py"]);
    // SIDE BY SIDE. None of them writes in the tree: the ones that plant a fault do it in a copy. Each one's words are kept and
    // printed in the list's order, and every one that fails is shown, not the first alone.
    let next = std::sync::atomic::AtomicUsize::new(0);
    let said: Vec<std::sync::Mutex<Option<std::io::Result<std::process::Output>>>> = gates.iter().map(|_| Default::default()).collect();
    let workers = std::thread::available_parallelism().map_or(2, |n| n.get()).saturating_sub(2).clamp(2, 8);
    std::thread::scope(|s| for _ in 0..workers {
        s.spawn(|| loop {
            // The last first: `commandments_redteam.py` is the longest by far and near the end of the list.
            let taken = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let Some(i) = gates.len().checked_sub(taken + 1) else { break };
            *said[i].lock().unwrap() = Some(std::process::Command::new("python").args(&gates[i]).output());
        });
    });
    let mut refused = Vec::new();
    for (gate, said) in gates.iter().zip(said) {
        let gate = gate.join(" ");
        match said.into_inner().unwrap() {
            Some(Ok(out)) => {
                use std::io::Write as _;
                let _ = std::io::stdout().write_all(&out.stdout);
                let _ = std::io::stderr().write_all(&out.stderr);
                if !out.status.success() { refused.push(gate); }
            }
            // A checker that cannot RUN is not a checker that passed: the alternative to refusing is a green build whose
            // guarantees were never tested.
            Some(Err(e)) => { eprintln!("osdev: cannot run {gate} ({e})"); refused.push(gate); }
            None => { eprintln!("osdev: {gate} was never run"); refused.push(gate); }
        }
    }
    if !refused.is_empty() {
        eprintln!("osdev: BUILD REFUSED - {} of {} checks did not pass: {}", refused.len(), gates.len(), refused.join(", "));
        std::process::exit(1);
    }
}

/// Which files the checks passed on, told by `run_each` to the suites it starts.
const PASSED_ON: &str = "OSDEV_CHECKS_PASSED_ON";

/// A number for every file git tracks or would, as it is now: the commit, what differs from it, and the new files whole.
/// `None` when git cannot say, and then the checks run.
fn tree_digest() -> Option<String> {
    use std::hash::Hasher as _;
    let git = |args: &[&str]| std::process::Command::new("git").args(args).output().ok().filter(|o| o.status.success()).map(|o| o.stdout);
    let mut h = std::collections::hash_map::DefaultHasher::new();
    h.write(&git(&["rev-parse", "HEAD"])?);
    h.write(&git(&["diff", "HEAD", "--binary"])?);
    let new = git(&["ls-files", "--others", "--exclude-standard", "-z"])?;
    h.write(&new);
    for path in new.split(|b| *b == 0).filter(|p| !p.is_empty()) {
        h.write(&std::fs::read(std::str::from_utf8(path).ok()?).ok()?);
    }
    Some(format!("{:016x}", h.finish()))
}

pub fn cmd_build() {
    commandment_check();
    clean_supervisor();
    // Services must be compiled before the kernel - kernel/build.rs embeds the service ELF bytes via
    // include_bytes!(env!("SVC_*_ELF")).
    //
    // And the SUPERVISOR must be compiled after the services IT embeds, for the same reason one layer
    // down. It used to sit FIRST in this list, so every image this path wrote carried a supervisor
    // holding the PREVIOUS build of every service it embeds beside a current kernel - silently,
    // because a stale file is not a missing one. That is the exact bug `scripts/embed_order_check.py` was
    // written for on the Pi ports; it was here too, on the default path that `osdev run` and the
    // property/fuzz/chaos/stress suites all use.
    //
    // It hid because it only bites when cargo actually REWRITES a service binary - an unchanged
    // service keeps its old mtime and the supervisor stays newer by luck. Intermittent, which is why
    // it survived: it was found by the embed-order gate refusing to write a property image, not by
    // anything failing.
    //
    // `cmd_build_bare_metal` had this right already (the services, then the supervisor).
    // `SERVICE_CRATES` plus the supervisor LAST, because it embeds every name before it.
    //
    // This used to be its own literal, and it had silently lost `console`, `control`, `time` and
    // `hw-enumerator` - so `osdev build` relinked the supervisor around whatever stale copies of
    // those were lying in the target directory. An edit to the console never reached the image, and
    // nothing said so: a stale binary is not a missing one, so the embed guard stayed quiet.
    build_services(SERVICE_CRATES);
    // On its own and after them: it embeds what they built.
    build_services(&["supervisor"]);
    stack_fit_check(SERVICE_CRATES);

    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "kernel", "--target", "x86_64-unknown-none"]
              .iter().map(|s| s.to_string())
              .chain(kernel_feature_args()))
        .status()
        .expect("failed to run cargo build for kernel");
    if !status.success() {
        eprintln!("build: kernel FAILED");
        std::process::exit(1);
    }
    println!("build: kernel OK");
}

/// Extra cargo features to compile the KERNEL with, from the `KERNEL_FEATURES` environment variable.
///
/// The service-side build variants below are hardcoded functions because each is a fixed, named
/// configuration. A kernel *fault-injection* feature is different: it is a one-off diagnostic, used
/// once to prove an error path runs and then not again, so minting a subcommand per experiment would
/// be machinery outliving its purpose. This passes any feature straight through:
///
/// ```text
/// KERNEL_FEATURES=mmio-map-fault-test cargo run -p osdev --release -- image
/// ```
///
/// Empty by default, so an ordinary build is byte-identical to one without this.
fn kernel_feature_args() -> Vec<String> {
    match std::env::var("KERNEL_FEATURES") {
        Ok(f) if !f.trim().is_empty() => {
            println!("build: kernel EXTRA FEATURES = {}", f.trim());
            vec!["--features".to_string(), f.trim().to_string()]
        }
        _ => Vec::new(),
    }
}

/// Kernel features for the IDENTITY build: the same as a normal build, plus `kernel-selftest`.
///
/// §22 Tests 2 and 3 are pre-scheduler kernel scaffolding, and the harness greps their output
/// (`cap-test: 2A pass ...`). They used to run in EVERY kernel, which meant a shipping boot could
/// panic on a test assertion and left `EndpointId(999)` holding 16 messages in the live routing
/// table forever. They are now off by default and turned on HERE - by the one build that actually
/// asserts on them - so the tests keep working and a production kernel stops carrying them.
fn identity_kernel_feature_args() -> Vec<String> {
    let mut a = kernel_feature_args();
    match a.iter().position(|x| x == "--features") {
        // Merge, do not overwrite: KERNEL_FEATURES is how a developer adds a feature for one run,
        // and silently dropping it would make that flag look broken.
        Some(i) => { a[i + 1] = format!("{},kernel-selftest", a[i + 1]); }
        None => { a.push("--features".to_string()); a.push("kernel-selftest".to_string()); }
    }
    a
}

/// Refuse to finish a build whose service frames cannot fit the 256 KiB user stack.
///
/// Called AFTER the services are compiled, because it reads their ELFs. `arm_build.py` and
/// `pi4_build.py` have done this for their boards since a debug `fs` crash-looped on a 503 KiB
/// frame; x86 had no such gate at all, which is the same "enforced on one path, therefore on none"
/// shape those scripts already record - and it let `console::Term::new` reach a 180 KiB frame
/// unnoticed, because the checker was additionally BLIND to x86 prologues until it was taught them.
///
/// 256 KiB = `USER_STACK_PAGES` in `kernel/src/task/mod.rs`. A checker that cannot RUN is not a
/// checker that passed, so a missing python fails the build, exactly as `commandment_check` does.
fn stack_fit_check(services: &[&str]) {
    let mut cmd = std::process::Command::new("python");
    cmd.args(["scripts/stack_fit_check.py", "x86_64-unknown-none", "release", "262144"]);
    cmd.args(services);
    match cmd.status() {
        Ok(st) if st.success() => {}
        Ok(_) => std::process::exit(1),
        Err(e) => {
            eprintln!("osdev: cannot run scripts/stack_fit_check.py ({e}). Refusing to build - a checker that cannot run is not a checker that passed.");
            std::process::exit(1);
        }
    }
}

/// Every service crate `supervisor` embeds, in build order. **The supervisor is NOT here** - it is
/// built last, separately, because `services/supervisor/build.rs` reads these binaries off disk and
/// embeds them, so one that is newer than the supervisor is one the supervisor does not carry.
///
/// **ONE LIST, because five copies of it had already drifted.** `cmd_build` - plain `osdev build` -
/// was missing `console`, `control`, `time` and `hw-enumerator`, so it relinked the supervisor around
/// whatever stale binaries happened to be in the target directory. Editing the console and running
/// `osdev build` produced an image with the OLD console in it, silently, and the only tell was a
/// timestamp nobody looks at. The four image/test builders had the right list; the one command a
/// person types by hand did not.
///
/// That is the same failure the arch-conditional USB list in `services/supervisor/build.rs` already
/// records: a MISSING binary is caught by a guard, and a STALE one is not, because a stale file is
/// not missing. `scripts/embed_order_check.py` catches the ordering; nothing caught the omission.
const SERVICE_CRATES: &[&str] = &[
    "events", "recorder", "copier", "server", "ask", "godspeed-pm", "console", "control", "time", "hw-enumerator", "mem-pressure", "chaos-work", "chaos",
    "ping", "pong", "greet", "upper", "roster", "probe", "observe", "shell", "xhci", "ehci",
    "block-driver", "nic-driver", "net-stack", "fs", "counter", "reply-server", "asker",
    "resource-server", "holder", "power", "random", "audio-driver", "wifi-usb",
];

/// Build these services, each with its default features, in ONE run of cargo. One run each took 46 s for the 34 of them when
/// nothing had changed, against 1 s, and gives the same bytes. A service that needs a feature is built by itself.
fn build_services(crates: &[&str]) {
    let mut cargo = std::process::Command::new("cargo");
    cargo.args(["build", "--release", "--target", "x86_64-unknown-none"]);
    for c in crates { cargo.args(["-p", c]); }
    let status = cargo.status().unwrap_or_else(|e| panic!("failed to run cargo build: {}", e));
    if !status.success() { eprintln!("build: a service FAILED, cargo says which above"); std::process::exit(1); }
    println!("build: {} OK", crates.join(", "));
}

/// Build for bare-metal USB: supervisor with `--features bare-metal` (the daily-driver set, no
/// ping/pong and no probe services that require the QEMU harness control port to complete).
pub fn cmd_build_bare_metal() {
    clean_supervisor();
    build_services(SERVICE_CRATES);
    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "supervisor",
               "--target", "x86_64-unknown-none",
               "--features", "supervisor/bare-metal"])
        .status()
        .unwrap_or_else(|e| panic!("failed to run cargo build for supervisor: {}", e));
    if !status.success() {
        eprintln!("build: supervisor (bare-metal) FAILED");
        std::process::exit(1);
    }
    println!("build: supervisor (bare-metal) OK");

    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "kernel", "--target", "x86_64-unknown-none"]
              .iter().map(|s| s.to_string())
              .chain(kernel_feature_args()))
        .status()
        .expect("failed to run cargo build for kernel");
    if !status.success() {
        eprintln!("build: kernel FAILED");
        std::process::exit(1);
    }
    println!("build: kernel OK");
}

/// Build for `osdev test examples`: the bare-metal set PLUS the five examples nothing else runs.
///
/// Same shape as `cmd_build_counter`, with `examples-test` in place of `counter-test`. The example
/// crates are built explicitly because they are not in `SERVICE_CRATES` - they are examples, and
/// `supervisor/build.rs` panics rather than embedding a stale binary, so they must exist first.
pub fn cmd_build_examples() {
    clean_supervisor();
    build_services(SERVICE_CRATES);
    // The five examples themselves.
    build_services(&["hello", "stdlib-hello", "cap-grant", "e1000", "driver-skeleton"]);
    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "supervisor",
               "--target", "x86_64-unknown-none",
               "--features", "supervisor/bare-metal,supervisor/examples-test"])
        .status()
        .unwrap_or_else(|e| panic!("failed to run cargo build for supervisor: {}", e));
    if !status.success() {
        eprintln!("build: supervisor (bare-metal + examples-test) FAILED");
        std::process::exit(1);
    }
    println!("build: supervisor (bare-metal + examples-test) OK");

    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "kernel", "--target", "x86_64-unknown-none"]
              .iter().map(|s| s.to_string())
              .chain(kernel_feature_args()))
        .status()
        .expect("failed to run cargo build for kernel");
    if !status.success() { eprintln!("build: kernel FAILED"); std::process::exit(1); }
    println!("build: kernel OK");
}

/// Build for `osdev test counter`: the bare-metal set PLUS `counter`. Same as `cmd_build_bare_metal`
/// (shell + block-driver + fs over an AHCI disk) but the supervisor also gets the `counter-test`
/// feature, so it spawns `examples/counter` - the stateful service that persists its count to `fs`
/// and recovers it across its own restart (§14/§15). `counter` is kept out of the daily-driver image
/// (plain `bare-metal`) so its per-tick disk writes are test-only.
pub fn cmd_build_counter() {
    cmd_build_bare_metal_with("counter-test");
}

/// The bare-metal set with the supervisor given one more `feature`, for a suite that needs it.
fn cmd_build_bare_metal_with(feature: &str) {
    clean_supervisor();
    build_services(SERVICE_CRATES);
    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "supervisor",
               "--target", "x86_64-unknown-none",
               "--features", &format!("supervisor/bare-metal,supervisor/{feature}")])
        .status()
        .unwrap_or_else(|e| panic!("failed to run cargo build for supervisor: {}", e));
    if !status.success() {
        eprintln!("build: supervisor (bare-metal + {feature}) FAILED");
        std::process::exit(1);
    }
    println!("build: supervisor (bare-metal + {feature}) OK");

    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "kernel", "--target", "x86_64-unknown-none"]
              .iter().map(|s| s.to_string())
              .chain(kernel_feature_args()))
        .status()
        .expect("failed to run cargo build for kernel");
    if !status.success() {
        eprintln!("build: kernel FAILED");
        std::process::exit(1);
    }
    println!("build: kernel OK");
}

/// Build for `osdev test reply-server`: the bare-metal set PLUS `reply-server` + its client `asker`.
/// Same as `cmd_build_bare_metal` but the supervisor also gets the `reply-test` feature, so it spawns
/// `examples/reply-server` and `examples/asker` - the request/reply (RPC) pair. asker sends a request
/// with an embedded reply cap; reply-server replies over it; `osdev test reply-server` asserts the
/// round-trip. Kept out of the daily-driver image (plain `bare-metal`) so the per-tick RPC is test-only.
pub fn cmd_build_reply() {
    clean_supervisor();
    build_services(SERVICE_CRATES);
    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "supervisor",
               "--target", "x86_64-unknown-none",
               "--features", "supervisor/bare-metal,supervisor/reply-test"])
        .status()
        .unwrap_or_else(|e| panic!("failed to run cargo build for supervisor: {}", e));
    if !status.success() {
        eprintln!("build: supervisor (bare-metal + reply-test) FAILED");
        std::process::exit(1);
    }
    println!("build: supervisor (bare-metal + reply-test) OK");

    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "kernel", "--target", "x86_64-unknown-none"]
              .iter().map(|s| s.to_string())
              .chain(kernel_feature_args()))
        .status()
        .expect("failed to run cargo build for kernel");
    if !status.success() {
        eprintln!("build: kernel FAILED");
        std::process::exit(1);
    }
    println!("build: kernel OK");
}

/// Build for `osdev test resource-server`: the bare-metal set PLUS `resource-server` + its client
/// `holder`. Same as `cmd_build_bare_metal` but the supervisor also gets the `resource-test` feature,
/// so it spawns `examples/holder` then `examples/resource-server` - the delegated-resource-capability
/// pair (§7.10). resource-server mints a resource, narrows a READ-ONLY copy of the cap, and grants it
/// to holder; holder proves use / non-escalation / revoke, asserted by `osdev test resource-server`.
/// Kept out of the daily-driver image (plain `bare-metal`) so the per-boot mint/grant is test-only.
pub fn cmd_build_resource() {
    clean_supervisor();
    build_services(SERVICE_CRATES);
    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "supervisor",
               "--target", "x86_64-unknown-none",
               "--features", "supervisor/bare-metal,supervisor/resource-test"])
        .status()
        .unwrap_or_else(|e| panic!("failed to run cargo build for supervisor: {}", e));
    if !status.success() {
        eprintln!("build: supervisor (bare-metal + resource-test) FAILED");
        std::process::exit(1);
    }
    println!("build: supervisor (bare-metal + resource-test) OK");

    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "kernel", "--target", "x86_64-unknown-none"]
              .iter().map(|s| s.to_string())
              .chain(kernel_feature_args()))
        .status()
        .expect("failed to run cargo build for kernel");
    if !status.success() {
        eprintln!("build: kernel FAILED");
        std::process::exit(1);
    }
    println!("build: kernel OK");
}

/// Build for S8 idle-stability run: supervisor with `--features idle-only`.
/// Spawns only observe - no pong, no ping, no probes.  The kernel idles on all
/// cores; observe snapshots system state every ~500 yields.
/// Bar: no panic, no resource leak after 24 hours.
pub fn cmd_build_idle() {
    clean_supervisor();
    build_services(SERVICE_CRATES);
    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "supervisor",
               "--target", "x86_64-unknown-none",
               "--features", "supervisor/idle-only"])
        .status()
        .unwrap_or_else(|e| panic!("failed to run cargo build for supervisor: {}", e));
    if !status.success() {
        eprintln!("build: supervisor (idle-only) FAILED");
        std::process::exit(1);
    }
    println!("build: supervisor (idle-only) OK");

    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "kernel", "--target", "x86_64-unknown-none"]
              .iter().map(|s| s.to_string())
              .chain(kernel_feature_args()))
        .status()
        .expect("failed to run cargo build for kernel");
    if !status.success() {
        eprintln!("build: kernel FAILED");
        std::process::exit(1);
    }
    println!("build: kernel OK");
}

/// Like `cmd_build` but compiles supervisor with `--features identity-only`.
/// Used by `run_identity_tests` so the supervisor spawn loop takes < 10 s on
/// TCG instead of 30-200 s with the full 160+ probe service set.
pub fn cmd_build_identity() {
    clean_supervisor();
    // Build every service crate except supervisor first.
    build_services(SERVICE_CRATES);
    // Build supervisor with identity-only feature so only the 15 identity
    // probe services are spawned; supervisor: ready appears in < 10 s on TCG.
    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "supervisor",
               "--target", "x86_64-unknown-none",
               "--features", "supervisor/identity-only"])
        .status()
        .unwrap_or_else(|e| panic!("failed to run cargo build for supervisor: {}", e));
    if !status.success() {
        eprintln!("build: supervisor (identity-only) FAILED");
        std::process::exit(1);
    }
    println!("build: supervisor (identity-only) OK");

    // `identity_kernel_feature_args`, not `kernel_feature_args`: this build is the one that asserts
    // on §22 Tests 2 and 3, so it is the one that turns them on.
    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "kernel", "--target", "x86_64-unknown-none"]
              .iter().map(|s| s.to_string())
              .chain(identity_kernel_feature_args()))
        .status()
        .expect("failed to run cargo build for kernel");
    if !status.success() {
        eprintln!("build: kernel FAILED");
        std::process::exit(1);
    }
    println!("build: kernel OK");
}

/// Like `cmd_build` but compiles supervisor with `--features perf-only`.
/// Spawns only the ~13 regular perf probe services instead of all 178, cutting
/// the TCG spawn-wait from 18-120 s down to ~2-5 s and giving each benchmark
/// maximum headroom before its timeout fires.
pub fn cmd_build_perf() {
    clean_supervisor();
    build_services(SERVICE_CRATES);
    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "supervisor",
               "--target", "x86_64-unknown-none",
               "--features", "supervisor/perf-only"])
        .status()
        .unwrap_or_else(|e| panic!("failed to run cargo build for supervisor: {}", e));
    if !status.success() {
        eprintln!("build: supervisor (perf-only) FAILED");
        std::process::exit(1);
    }
    println!("build: supervisor (perf-only) OK");

    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "kernel", "--target", "x86_64-unknown-none"]
              .iter().map(|s| s.to_string())
              .chain(kernel_feature_args()))
        .status()
        .expect("failed to run cargo build for kernel");
    if !status.success() {
        eprintln!("build: kernel FAILED");
        std::process::exit(1);
    }
    println!("build: kernel OK");
}

/// Like `cmd_build_perf` but uses `--features stress-only` for a self-contained
/// hardware stress run (S1-S10). All stress probes use ctx.kill/ctx.spawn
/// internally - no QEMU control port required.
pub fn cmd_build_stress() {
    clean_supervisor();
    build_services(SERVICE_CRATES);
    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "supervisor",
               "--target", "x86_64-unknown-none",
               "--features", "supervisor/stress-only"])
        .status()
        .unwrap_or_else(|e| panic!("failed to run cargo build for supervisor: {}", e));
    if !status.success() {
        eprintln!("build: supervisor (stress-only) FAILED");
        std::process::exit(1);
    }
    println!("build: supervisor (stress-only) OK");

    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "kernel", "--target", "x86_64-unknown-none"]
              .iter().map(|s| s.to_string())
              .chain(kernel_feature_args()))
        .status()
        .expect("failed to run cargo build for kernel");
    if !status.success() {
        eprintln!("build: kernel FAILED");
        std::process::exit(1);
    }
    println!("build: kernel OK");
}

/// Like `cmd_build_stress` but uses `--features fuzz-only` for a self-contained
/// hardware fuzz run (§22 F1/F2/F5/F6/F7/F8 + brutal BF1/BF2/BF5/BF6/BF7/BF8). All
/// fuzz probes self-run and print "fuzz: F* pass (n/n)" over serial with no QEMU
/// control port. F3/BF3 (ELF-loader fuzz) need a separate test-bad-elf kernel build;
/// F4 is host-side contract validation. Watch COM1: a clean run shows every
/// "fuzz: F* pass" line and never "KERNEL PANIC".
pub fn cmd_build_fuzz() {
    clean_supervisor();
    build_services(SERVICE_CRATES);
    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "supervisor",
               "--target", "x86_64-unknown-none",
               "--features", "supervisor/fuzz-only"])
        .status()
        .unwrap_or_else(|e| panic!("failed to run cargo build for supervisor: {}", e));
    if !status.success() {
        eprintln!("build: supervisor (fuzz-only) FAILED");
        std::process::exit(1);
    }
    println!("build: supervisor (fuzz-only) OK");

    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "kernel", "--target", "x86_64-unknown-none"]
              .iter().map(|s| s.to_string())
              .chain(kernel_feature_args()))
        .status()
        .expect("failed to run cargo build for kernel");
    if !status.success() {
        eprintln!("build: kernel FAILED");
        std::process::exit(1);
    }
    println!("build: kernel OK");
}

/// Like `cmd_build_adv` but uses `--features chaos-only` for a self-contained
/// hardware chaos run (C2-C7). C1 and C4 use bare-metal + hardware reconfiguration.
pub fn cmd_build_chaos() {
    clean_supervisor();
    build_services(SERVICE_CRATES);
    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "supervisor",
               "--target", "x86_64-unknown-none",
               "--features", "supervisor/chaos-only"])
        .status()
        .unwrap_or_else(|e| panic!("failed to run cargo build for supervisor: {}", e));
    if !status.success() {
        eprintln!("build: supervisor (chaos-only) FAILED");
        std::process::exit(1);
    }
    println!("build: supervisor (chaos-only) OK");

    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "kernel", "--target", "x86_64-unknown-none"]
              .iter().map(|s| s.to_string())
              .chain(kernel_feature_args()))
        .status()
        .expect("failed to run cargo build for kernel");
    if !status.success() {
        eprintln!("build: kernel FAILED");
        std::process::exit(1);
    }
    println!("build: kernel OK");
}

/// B2 isolation build: spawns only perf-b2 + perf-b2-echo alongside pong/ping.
/// Eliminates concurrent IPI noise from other benchmarks (B5 spawn/kill, B6 restart)
/// that triggers the Goldmont+ BSP IPI delivery quirk on the blocking round-trip.
pub fn cmd_build_b2_only() {
    clean_supervisor();
    build_services(SERVICE_CRATES);
    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "supervisor",
               "--target", "x86_64-unknown-none",
               "--features", "supervisor/b2-only"])
        .status()
        .unwrap_or_else(|e| panic!("failed to run cargo build for supervisor: {}", e));
    if !status.success() {
        eprintln!("build: supervisor (b2-only) FAILED");
        std::process::exit(1);
    }
    println!("build: supervisor (b2-only) OK");

    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "kernel", "--target", "x86_64-unknown-none"]
              .iter().map(|s| s.to_string())
              .chain(kernel_feature_args()))
        .status()
        .expect("failed to run cargo build for kernel");
    if !status.success() {
        eprintln!("build: kernel FAILED");
        std::process::exit(1);
    }
    println!("build: kernel OK");
}

/// Per-probe isolation build (`perf-iso` umbrella + one `iso-bpN` sub-feature).
/// Spawns exactly one brutal perf probe (+ its partners), no ping/pong, no other
/// probes - for clean, uncontended per-op latency on hardware. `feature` is the
/// supervisor sub-feature, e.g. "iso-bp5".
pub fn cmd_build_perf_iso(feature: &str) {
    build_services(SERVICE_CRATES);
    clean_supervisor();
    let sup_feature = format!("supervisor/{}", feature);
    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "supervisor",
               "--target", "x86_64-unknown-none",
               "--features", &sup_feature])
        .status()
        .unwrap_or_else(|e| panic!("failed to run cargo build for supervisor: {}", e));
    if !status.success() {
        eprintln!("build: supervisor ({}) FAILED", feature);
        std::process::exit(1);
    }
    println!("build: supervisor ({}) OK", feature);

    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "kernel", "--target", "x86_64-unknown-none"]
              .iter().map(|s| s.to_string())
              .chain(kernel_feature_args()))
        .status()
        .expect("failed to run cargo build for kernel");
    if !status.success() {
        eprintln!("build: kernel FAILED");
        std::process::exit(1);
    }
    println!("build: kernel OK");
}

/// BP2 brutal-isolation build: spawns only perf-bp2 + perf-bp2-echo, and NOT pong/ping (the
/// supervisor's pong/ping spawn is compiled out under `bp2-only`).
/// Brutal equivalent of b2-only - 1000-sample iteration count, same isolation rationale.
pub fn cmd_build_bp2_only() {
    clean_supervisor();
    build_services(SERVICE_CRATES);
    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "supervisor",
               "--target", "x86_64-unknown-none",
               "--features", "supervisor/bp2-only"])
        .status()
        .unwrap_or_else(|e| panic!("failed to run cargo build for supervisor: {}", e));
    if !status.success() {
        eprintln!("build: supervisor (bp2-only) FAILED");
        std::process::exit(1);
    }
    println!("build: supervisor (bp2-only) OK");

    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "kernel", "--target", "x86_64-unknown-none"]
              .iter().map(|s| s.to_string())
              .chain(kernel_feature_args()))
        .status()
        .expect("failed to run cargo build for kernel");
    if !status.success() {
        eprintln!("build: kernel FAILED");
        std::process::exit(1);
    }
    println!("build: kernel OK");
}

/// Like `cmd_build_stress` but uses `--features adv-only` for a self-contained
/// hardware adversarial run (A1-A20). All adversarial probes are self-contained -
/// no QEMU control port required.
pub fn cmd_build_adv() {
    clean_supervisor();
    build_services(SERVICE_CRATES);
    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "supervisor",
               "--target", "x86_64-unknown-none",
               "--features", "supervisor/adv-only"])
        .status()
        .unwrap_or_else(|e| panic!("failed to run cargo build for supervisor: {}", e));
    if !status.success() {
        eprintln!("build: supervisor (adv-only) FAILED");
        std::process::exit(1);
    }
    println!("build: supervisor (adv-only) OK");

    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "kernel", "--target", "x86_64-unknown-none"]
              .iter().map(|s| s.to_string())
              .chain(kernel_feature_args()))
        .status()
        .expect("failed to run cargo build for kernel");
    if !status.success() {
        eprintln!("build: kernel FAILED");
        std::process::exit(1);
    }
    println!("build: kernel OK");
}

/// Like `cmd_build_perf` but uses `--features perf-brutal-only` for the brutal
/// benchmark suite (BP1-BP10).
pub fn cmd_build_brutal_perf() {
    clean_supervisor();
    build_services(SERVICE_CRATES);
    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "supervisor",
               "--target", "x86_64-unknown-none",
               "--features", "supervisor/perf-brutal-only"])
        .status()
        .unwrap_or_else(|e| panic!("failed to run cargo build for supervisor: {}", e));
    if !status.success() {
        eprintln!("build: supervisor (perf-brutal-only) FAILED");
        std::process::exit(1);
    }
    println!("build: supervisor (perf-brutal-only) OK");

    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "kernel", "--target", "x86_64-unknown-none"]
              .iter().map(|s| s.to_string())
              .chain(kernel_feature_args()))
        .status()
        .expect("failed to run cargo build for kernel");
    if !status.success() {
        eprintln!("build: kernel FAILED");
        std::process::exit(1);
    }
    println!("build: kernel OK");
}

fn cmd_run(smp: u32) {
    cmd_build();

    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() {
        eprintln!("kernel ELF not found at {}", kernel_elf.display());
        std::process::exit(1);
    }

    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    qemu::run(&image_path, smp);
}

fn cmd_image(mode: &str) {
    // GATE THE PATH THAT PRODUCES HARDWARE IMAGES, which this one did not.
    //
    // `commandment_check()` was called from `cmd_build()` and from nowhere else, so all twelve
    // `cmd_build_*` variants ran NO checkers - including `cmd_build_bare_metal()`, which is what
    // this function dispatches to and what every USB image booted on real hardware came from. The
    // comment above `EXTRA_CHECKS` describes exactly this failure ("four of those were enforced on
    // one build path and therefore on none") and the list it guards was itself reachable from only
    // one command.
    //
    // Here rather than in each `cmd_build_*`: this is the funnel every mode passes through, so a
    // thirteenth mode is covered the day it is added.
    commandment_check();

    // Each dispatched `cmd_build_*` calls `clean_supervisor()` first, which forces
    // the kernel to re-embed the supervisor this mode built (see that helper for
    // the stale-embed rationale). So no clean is needed here.
    match mode {
        "bare-metal"  => {
            if std::env::var("GODSPEED_DEVELOPMENT_KEY").is_ok_and(|k| !k.is_empty()) {
                println!("image: GODSPEED_DEVELOPMENT_KEY is set - a DEVELOPMENT IMAGE, never to be released");
            }
            // `board.py x86 --remote`, as `arm_build.py` and `riscv_build.py` read the same flag.
            if std::env::var("GODSPEED_REMOTE").is_ok_and(|r| !r.is_empty()) {
                println!("image: GODSPEED_REMOTE is set - a TEST IMAGE that can be logged in to (backlog/148)");
                cmd_build_remote()
            } else {
                cmd_build_bare_metal()
            }
        }
        "iommu-fault" => cmd_build_iommu_fault(),
        "blockdev"    => cmd_build_blockdev(),
        "perf"        => cmd_build_perf(),
        "perf-brutal" => cmd_build_brutal_perf(),
        "identity"    => cmd_build_identity(),
        "stress"      => cmd_build_stress(),
        "adv"         => cmd_build_adv(),
        "chaos"       => cmd_build_chaos(),
        "fuzz"        => cmd_build_fuzz(),
        "b2-only"     => cmd_build_b2_only(),
        "bp2-only"    => cmd_build_bp2_only(),
        "iso-bp3"     => cmd_build_perf_iso("iso-bp3"),
        "iso-bp5"     => cmd_build_perf_iso("iso-bp5"),
        "iso-bp7"     => cmd_build_perf_iso("iso-bp7"),
        "iso-bp9"     => cmd_build_perf_iso("iso-bp9"),
        "iso-bp10"    => cmd_build_perf_iso("iso-bp10"),
        "iso-s3"      => cmd_build_perf_iso("iso-s3"),
        "iso-s5"      => cmd_build_perf_iso("iso-s5"),
        "iso-s9"      => cmd_build_perf_iso("iso-s9"),
        "iso-c7"      => cmd_build_perf_iso("iso-c7"),
        "iso-xsend"   => cmd_build_perf_iso("iso-xsend"),
        "iso-xlife"   => cmd_build_perf_iso("iso-xlife"),
        "s8"          => cmd_build_idle(),
        // The build `osdev test bus-unanswered` boots, for a PC: no driver's device can be named for the first 20 s
        // (backlog/fixed/143). A TEST image, never a daily one.
        "bus-unanswered" => cmd_build_bare_metal_with("bus-unanswered-test"),
        other => {
            eprintln!("image: unknown --mode '{}'; valid: bare-metal, iommu-fault, blockdev, perf, perf-brutal, identity, stress, adv, chaos, fuzz, b2-only, bp2-only, iso-bp3, iso-bp5, iso-bp7, iso-bp9, iso-bp10, iso-s3, iso-s5, iso-s9, iso-c7, iso-xsend, iso-xlife, s8, bus-unanswered", other);
            std::process::exit(1);
        }
    }

    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() {
        eprintln!("kernel ELF not found at {}", kernel_elf.display());
        std::process::exit(1);
    }

    let limine_dir = std::path::Path::new("tools/limine");

    let bootx64 = limine_dir.join("BOOTX64.EFI");
    if !bootx64.exists() {
        eprintln!("BOOTX64.EFI not found at {} - UEFI image requires it", bootx64.display());
        std::process::exit(1);
    }

    // UEFI GPT image: no limine bios-install needed.
    let image_path = disk_image::create_uefi(kernel_elf, limine_dir);

    let abs = std::fs::canonicalize(&image_path)
        .unwrap_or_else(|_| image_path.to_path_buf());
    println!("image: [{mode}] ready at {}", abs.display());
    println!("image: flash with Rufus (DD Image mode) or:");
    println!("image:   dd if={} of=/dev/sdX bs=4M status=progress", image_path.display());
}

fn cmd_publish(service: Option<&str>) {
    todo!("build service binary, validate contract, package for osdev restart delivery")
}

/// Connect to the OS control serial port (TCP port 5555) and send a RESTART command.
///
/// The kernel listens on COM2 (mapped to `tcp::5555` by QEMU) and processes
/// `RESTART <service> [<core>]\n` in its scheduler idle loop.
fn cmd_restart(service: &str, core: Option<u32>) {
    use std::io::Write;

    let addr = "127.0.0.1:5555";

    let mut stream = match std::net::TcpStream::connect(addr) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("restart: could not connect to OS control port at {}: {}", addr, e);
            eprintln!("restart: is the OS running? (`osdev run` must be active)");
            std::process::exit(1);
        }
    };

    let cmd = match core {
        Some(c) => format!("RESTART {} {}\n", service, c),
        None    => format!("RESTART {}\n", service),
    };

    if let Err(e) = stream.write_all(cmd.as_bytes()) {
        eprintln!("restart: failed to send command: {}", e);
        std::process::exit(1);
    }

    println!("restart: sent '{}' to OS", cmd.trim());
    println!("restart: watch build/serial.log for confirmation");
}

fn cmd_logs(service: &str) {
    use std::io::{BufRead, Seek, SeekFrom};

    let path = std::path::Path::new(crate::qemu::SERIAL_LOG);

    let mut file = match std::fs::File::open(path) {
        Ok(f)  => f,
        Err(_) => {
            eprintln!("logs: serial log not found at {} - is `osdev run` active?", path.display());
            std::process::exit(1);
        }
    };

    // Seek to end so we only tail new output (like `tail -f`).
    let _ = file.seek(SeekFrom::End(0));

    println!("logs: tailing {} for '{}' (Ctrl-C to stop)", path.display(), service);

    let prefix = format!("{service}:");
    let mut reader = std::io::BufReader::new(file);
    let mut line   = String::new();

    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => {
                // No new data yet; wait briefly and retry.
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            Ok(_) => {
                let trimmed = line.trim_end_matches('\n').trim_end_matches('\r');
                if trimmed.contains(&prefix) {
                    println!("{trimmed}");
                }
            }
            Err(e) => {
                eprintln!("logs: read error: {e}");
                std::process::exit(1);
            }
        }
    }
}

fn cmd_status(service: &str) {
    todo!("query supervisor IPC endpoint for service state and core assignment")
}

fn cmd_caps(service: &str) {
    todo!("query supervisor for the named service's live cap table")
}

/// Refuse a suite that does not exist BEFORE the checks, which take two minutes. The names are read from `cmd_test`'s own arms, in
/// this file's text, so there is no second list. `<suite>:<detail>` is known by its first part.
fn known_suites(suites: &[&str]) {
    const SOURCE: &str = include_str!("main.rs");
    let from = SOURCE.find("\nfn cmd_test(").unwrap_or(0);
    let arms = &SOURCE[from..];
    let arms = &arms[..arms.find("\n}").unwrap_or(arms.len())];
    let mut bad = false;
    for s in suites {
        let base = s.split(':').next().unwrap_or(s);
        if [format!("\"{base}\""), format!("\"{base}:")].iter().any(|n| arms.contains(n.as_str())) { continue; }
        eprintln!("unknown test suite: {s} - nothing was run");
        bad = true;
    }
    if bad { std::process::exit(2); }
}

fn cmd_test(suite: &str) {
    // GATED, like `build` and `image`. Many suites build through `cmd_build_bare_metal` and friends,
    // which run no checkers, so a contract that disagreed with its spawn row was tested in QEMU and
    // passed on 2026-10-03 while the ARM build scripts refused it.
    commandment_check();
    match suite {
        "identity"        => crate::validator::run_identity_tests(),
        "identity-brutal" => crate::validator::run_brutal_identity_tests(),
        "property"        => crate::validator::run_property_tests(),
        "property-brutal" => crate::validator::run_brutal_property_tests(),
        "fuzz"        => crate::validator::run_fuzz_tests(),
        "fuzz-brutal" => crate::validator::run_brutal_fuzz_tests(),
        "stress"      => crate::validator::run_stress_tests(),
        "stress-brutal" => crate::validator::run_brutal_stress_tests(),
        "perf"          => crate::validator::run_perf_tests(),
        s if s.starts_with("perf:") => {
            let id = s.trim_start_matches("perf:");
            crate::validator::run_perf_tests_filtered(Some(id));
        }
        "perf-brutal"   => crate::validator::run_brutal_perf_tests(),
        "adv"        => crate::validator::run_adv_tests(),
        "adv-brutal" => crate::validator::run_brutal_adv_tests(),
        "chaos"        => crate::validator::run_chaos_tests(),
        "chaos-brutal" => crate::validator::run_chaos_brutal_tests(),
        "shell"        => run_shell_test(),
        // `chaos-repro`, `chaos-repro:<rounds>`, `chaos-repro:<rounds>:<iters>` - the same shape
        // `fs-model:<seed>:<ops>` uses. See `backlog/fixed/48`.
        s if s == "chaos-repro" || s.starts_with("chaos-repro:") => run_chaos_repro_test(s),
        "iommu"        => run_iommu_test(),
        "blockdev"     => run_blockdev_test(),
        "blockdev-reboot" => run_blockdev_reboot_test(),
        "fs-corrupt"   => run_fs_corruption_test(),
        "fs-large"     => run_fs_large_test(),
        "fs-frag"      => run_fs_frag_test(),
        "fs-journal"   => run_fs_journal_test(),
        "fs-djournal"  => run_fs_djournal_test(),
        "fs-restart"   => run_fs_restart_test(),
        "audio"        => run_audio_test(),
        "peer-storm"   => run_peer_storm_test(),
        "adopt-storm"  => run_adopt_storm_test(),
        "bus-unanswered" => run_bus_unanswered_test(),
        "storage-adopt" => run_storage_adopt_test(),
        "replace" => run_replace_test(),
        "counter"      => run_counter_test(),
        "examples"     => run_examples_test(),
        "reply-server" => run_reply_server_test(),
        "reply-dead"   => run_reply_dead_test(),
        "trace"        => run_trace_chain_test(),
        "resource-server" => run_resource_server_test(),
        "fs-check"     => run_fs_check_test(),
        "fs-scrub"     => run_fs_scrub_test(),
        "fs-fuzz"      => run_fs_fuzz_test(),
        "fs-time"      => run_fs_time_test(),
        "fs-hostile"   => run_fs_hostile_test(),
        "fs-all"       => run_fs_all_tests(),
        "fs-compat"    => run_fs_compat_test(),
        "file-cap"     => run_fs_filecap_test(),
        "fs-ioretry"   => run_fs_ioretry_test(),
        "fs-tear"      => run_fs_tear_test(""),
        "fs-tear-large" => run_fs_tear_test(",large-file-test"),
        "fs-full"      => run_fs_full_test(),
        "fs-window"    => run_fs_window_test(),
        "fs-churn"     => run_fs_churn_test(),
        "fs-tear-detect" => run_fs_tear_detect_test(),
        "fs-blockchaos"  => run_fs_blockchaos_test(),
        "fs-blockdeath"  => run_fs_blockdeath_test(),
        "fs-dupop"       => run_fs_dupop_test(),
        "fs-lostreq"     => run_fs_lostreq_test(),
        "fs-lostlookup"  => run_fs_lostlookup_test(),
        "fs-heldlost" => run_fs_heldlost_test(),
        "usb-off" => run_usb_off_test(),
        "fs-twoclient"   => run_fs_twoclient_test(),
        "fs-rtear"       => run_fs_rtear_test(),
        "fs-reuse"       => run_fs_reuse_test(),
        "jobs"           => run_jobs_test(),
        "godspeed"       => run_godspeed_test(),
        "gsp"            => run_gsp_test(),
        "deps"           => run_deps_test(),
        "kinds"          => run_kinds_test(),
        "cores"          => run_cores_test(),
        "driver-packages" => run_driver_packages_test(),
        "download"       => run_download_test(),
        "net-speed"      => run_net_speed_test(),
        "upload"         => run_upload_test(),
        "serve"          => run_serve_test(),
        "generate"       => run_generate_test(),
        "os"             => run_os_test(),
        "self-hosted-registry" => run_self_hosted_registry_test(),
        "fs-metafull"    => run_fs_metafull_test(),
        "fs-unplug"      => run_python_suite("fs: pull the DISK out mid-write (§3.7)", "fs_unplug.py"),
        "cross-isa"      => run_cross_isa_test(),
        "fs-cache"       => run_fs_cache_test(),
        "fs-lyingflush"  => run_fs_lyingflush_test(),
        // `fs-model`, `fs-model:<seed>`, `fs-model:<seed>:<ops>` - the same shape `perf:<ID>` uses,
        // because `osdev test` takes exactly one argument and widening that for one suite would be
        // the wrong trade.
        s if s == "fs-model" || s.starts_with("fs-model:") => run_fs_model_test(s),
        "fs-nested"    => run_fs_nested_test(),
        "drives-raw"   => run_drives_raw_test(),
        "drives"       => run_drives_scripted_test(),
        "files"        => run_files_test(),
        "quit"         => run_quit_test(),
        "remote-shell" => run_remote_shell_test(),
        "shutdown"     => run_shutdown_test(),
        "sticky"       => run_sticky_test(),
        "edit"         => run_edit_test(),
        "script"       => run_script_test(),
        "big-script"   => run_big_script_test(),
        "fmt-demo"     => run_fmt_demo_test(),
        "fmt-idem"     => run_fmt_idem_test(),
        // A typo is a failure, not a pass. This printed the line and exited 0, so a script or a CI
        // step naming a suite that does not exist reported success having run nothing (backlog/fixed/80 T3).
        other => {
            eprintln!("unknown test suite: {} - nothing was run", other);
            std::process::exit(2);
        }
    }
}

/// Boot the OS in QEMU with stdin/stdout wired to COM1 for the shell service.
///
/// Uses `-serial stdio` (bidirectional) so the shell's console_read syscall
/// receives bytes typed in the terminal, and shell output (via ctx.log) appears
/// on stdout. The control port (COM2) is still on TCP:5555 for `osdev restart`.
fn cmd_shell(smp: u32, cmds: &[String], secs: u64) {
    // Gated for the reason `cmd_test` is: this builds through `cmd_build_bare_metal`, which runs none.
    commandment_check();
    cmd_build_bare_metal();

    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() {
        eprintln!("kernel ELF not found at {}", kernel_elf.display());
        std::process::exit(1);
    }

    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    if cmds.is_empty() {
        qemu::run_shell(&image_path, smp);
    } else if !qemu::run_shell_scripted(&image_path, smp, cmds, secs) {
        std::process::exit(1);
    }
}

/// Build like bare-metal, but compile the kernel with `--features
/// iommu-fault-test` so the first confined driver (xhci) is confined to an EMPTY
/// IOMMU domain - its init DMA then faults, the deterministic live proof for
/// §22 Test 12 / H1 §6.4.
fn cmd_build_iommu_fault() {
    clean_supervisor();
    build_services(SERVICE_CRATES);
    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "supervisor", "--target", "x86_64-unknown-none",
               "--features", "supervisor/bare-metal"])
        .status().unwrap_or_else(|e| panic!("failed to run cargo build for supervisor: {}", e));
    if !status.success() { eprintln!("build: supervisor (bare-metal) FAILED"); std::process::exit(1); }
    println!("build: supervisor (bare-metal) OK");

    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "kernel", "--target", "x86_64-unknown-none",
               "--features", "kernel/iommu-fault-test"])
        .status().expect("failed to run cargo build for kernel");
    if !status.success() { eprintln!("build: kernel (iommu-fault-test) FAILED"); std::process::exit(1); }
    println!("build: kernel (iommu-fault-test) OK");
}

/// §22 Test 12 (H1 §6.4): a confined driver's device reaches its arena and nothing else - shown LIVE, by the
/// IOMMU refusing a DMA, not only by reading the page table. Two boots on q35 with an emulated AMD-Vi IOMMU and a
/// USB keyboard behind `qemu-xhci`:
///
/// 1. **The normal build.** `xhci` is confined to its arena: the kernel's selftest walks the I/O page table (the
///    arena maps, the page past it does not), the keyboard enumerates THROUGH the confined domain, the IOMMU
///    reports NO fault, and the kernel does not panic.
/// 2. **The `iommu-fault-test` build**, which confines the device to an EMPTY domain. Its first DMA is out of its
///    arena: the IOMMU must refuse it and the kernel must report it (`iommu faults: xhci=N`, N > 0), the keyboard
///    must NOT come up - the DMA was stopped, not merely logged - and the kernel must not panic.
///
/// BOTH BOOTS RUN WITH `dma-remap=on`, and that is the whole of the change of 2026-12-04 (backlog/90 E8). QEMU's
/// `amd-iommu` leaves DMA remapping OFF by default, and with it off no device's DMA reaches the IOMMU at all - which
/// this test, and CLAUDE.md 22, read as QEMU being "lenient": a fault that could not be reproduced in emulation,
/// verified on the T630 alone. With it on, QEMU translates every DMA and refuses one outside the domain, and the
/// kernel's event-log drain reports it exactly as on the T630. Requires q35 + `-device amd-iommu`, which the
/// BIOS/i440fx test path can't provide, so this launches QEMU itself.
fn run_iommu_test() {
    println!("\n=== §22 Test 12: confined driver - its DMA reaches its arena and nothing else (H1 §6.4) ===");
    let _ = std::fs::create_dir_all("build/tests");
    let limine_dir = std::path::Path::new("tools/limine");
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    let mut pass = 0usize; let mut fail = 0usize;
    let mut check = |ok: bool, label: &str| {
        println!("iommu:   {} ... {}", label, if ok { "yes" } else { "NO" });
        if ok { pass += 1 } else { fail += 1 }
    };

    // 1. The normal build: confined, working, and no fault.
    cmd_build_bare_metal();
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let log = iommu_boot(&image_path, "build/tests/iommu_test_serial.log", "the normal build");
    let sel = log.lines().find(|l| l.contains("selftest PASS")).unwrap_or("(none)").trim().to_string();
    check(log.contains("confined BDF"), "the driver is confined to its arena");
    check(log.contains("selftest PASS") && log.contains("(outside) unmapped"), "its I/O page table maps the arena and not the page past it");
    check(log.contains("keyboard found"), "the driver works through the confined domain (its keyboard enumerates)");
    check(!log.contains("iommu faults:"), "and the IOMMU refused none of its DMA");
    check(!log.contains("KERNEL PANIC"), "the kernel did not panic");
    println!("iommu:   selftest: {}", sel);

    // 2. The empty domain: the IOMMU must refuse the device's DMA, and say so.
    cmd_build_iommu_fault();
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let log = iommu_boot(&image_path, "build/tests/iommu_fault_serial.log", "the iommu-fault-test build (an EMPTY domain)");
    let xhci_faults = log.lines().filter_map(|l| l.split("iommu faults: xhci=").nth(1))
        .filter_map(|r| r.split_whitespace().next()?.parse::<u64>().ok()).max().unwrap_or(0);
    let report = log.lines().find(|l| l.contains("iommu faults:")).unwrap_or("(none)").trim().to_string();
    check(log.contains("FAULT-TEST - confining BDF"), "the driver is confined to an EMPTY domain");
    check(xhci_faults > 0, "the IOMMU refused its DMA and the kernel reported it");
    check(!log.contains("keyboard found"), "the refused DMA was STOPPED: the keyboard never came up");
    check(!log.contains("KERNEL PANIC"), "the kernel did not panic");
    println!("iommu:   fault report: {}", report);

    // The images this test made are QEMU's (`build/os.img`); `build/os-usb.img`, the hardware image, is untouched.
    if fail == 0 {
        println!("\n  [12]  confined_driver_dma_faults  (§22 Test 12)  … PASS ({pass} checks)\n\n  1 passed  0 failed");
    } else {
        println!("\n  [12]  confined_driver_dma_faults  (§22 Test 12)  … FAIL ({fail} of {} checks)\n\n  0 passed  1 failed", pass + fail);
        std::process::exit(1);
    }
}

/// One boot for Test 12: q35, the AMD-Vi IOMMU translating every DMA (`dma-remap=on`), a USB keyboard behind
/// `qemu-xhci`, serial to `serial`. Returns the serial log with carriage returns removed.
fn iommu_boot(image_path: &std::path::Path, serial: &str, what: &str) -> String {
    let _ = std::fs::remove_file(serial);
    let img = std::fs::canonicalize(image_path).unwrap_or_else(|_| image_path.to_path_buf());
    let img_str = img.to_string_lossy().replace('\\', "/");
    let mut cmd = std::process::Command::new(qemu::qemu_binary());
    cmd.args([
        "-machine", "q35", "-m", "512M", "-smp", "2",
        "-device", "amd-iommu,dma-remap=on",
        "-device", "qemu-xhci,id=xhci",
        "-device", "usb-kbd,bus=xhci.0",
        "-drive", &format!("format=raw,file={img_str},if=ide"),
        "-serial", &format!("file:{serial}"),
        "-serial", "null",
        "-display", "none", "-no-reboot", "-no-shutdown",
    ]);
    let mut child = cmd.spawn().unwrap_or_else(|e| { eprintln!("iommu: failed to launch QEMU: {e}"); std::process::exit(1); });
    println!("iommu: booting {what} (q35 + amd-iommu,dma-remap=on + qemu-xhci + usb-kbd), ~28s …");
    std::thread::sleep(std::time::Duration::from_secs(28));
    let _ = child.kill();
    let _ = child.wait();
    std::fs::read_to_string(serial).unwrap_or_default().replace('\r', "")
}

/// Build the AHCI block-driver variant: block-driver with its `ahci` feature,
/// supervisor spawns block-driver + fs (bare-metal,blockdev). AHCI by default.
fn cmd_build_blockdev() { build_blockdev_fs("selftest", ""); }

/// Build the blockdev image with `fs` compiled with `fs_features` (`selftest` for the
/// round-trip/reboot tests, `journal-crash-test` for crash-consistency) and `block-driver`
/// compiled with `bd_features` (e.g. `io-error-test` to exercise the I/O retry path; `""` for
/// none).
fn build_blockdev_fs(fs_features: &str, bd_features: &str) {
    clean_supervisor();
    // Force a fresh `fs` (and `block-driver` if it gets a feature) so the test features are
    // compiled in even if a prior plain build cached them.
    let _ = std::process::Command::new("cargo")
        .args(["clean", "--release", "-p", "fs", "--target", "x86_64-unknown-none"]).status();
    if !bd_features.is_empty() {
        let _ = std::process::Command::new("cargo")
            .args(["clean", "--release", "-p", "block-driver", "--target", "x86_64-unknown-none"]).status();
    }
    // Every service, or the image carries what an older build left of the one that is missing: a slow `copier`, and a `chaos`
    // from before the change under test, each embedded without a word. `fs` is built below, with its feature.
    let mut plain: Vec<&str> = SERVICE_CRATES.iter().copied().filter(|c| *c != "fs").collect();
    for (name, features) in [("block-driver", bd_features)] {
        if features.is_empty() { continue; }
        plain.retain(|c| *c != name);
        let status = std::process::Command::new("cargo")
            .args(["build", "--release", "-p", name, "--target", "x86_64-unknown-none", "--features", features])
            .status()
            .unwrap_or_else(|e| panic!("failed to run cargo build for {}: {}", name, e));
        if !status.success() { eprintln!("build: {} FAILED", name); std::process::exit(1); }
        println!("build: {} ({}) OK", name, features);
    }
    build_services(&plain);
    // fs WITH the requested test feature - the blockdev tests assert its self-test log lines.
    // (Production `osdev image` builds fs without it, so it never writes to a real disk.)
    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "fs", "--target", "x86_64-unknown-none", "--features", fs_features])
        .status().unwrap_or_else(|e| panic!("failed to run cargo build for fs: {}", e));
    if !status.success() { eprintln!("build: fs FAILED"); std::process::exit(1); }
    println!("build: fs ({}) OK", fs_features);
    // Spawn block-driver + fs (blockdev) so fs mounts the AHCI disk over IPC.
    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "supervisor", "--target", "x86_64-unknown-none",
               "--features", "supervisor/bare-metal,supervisor/blockdev"])
        .status().unwrap_or_else(|e| panic!("failed to run cargo build for supervisor: {}", e));
    if !status.success() { eprintln!("build: supervisor FAILED"); std::process::exit(1); }
    println!("build: supervisor (bare-metal,blockdev) OK");

    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "kernel", "--target", "x86_64-unknown-none"]
              .iter().map(|s| s.to_string())
              .chain(kernel_feature_args()))
        .status().expect("failed to run cargo build for kernel");
    if !status.success() { eprintln!("build: kernel FAILED"); std::process::exit(1); }
    println!("build: kernel OK");
}

/// AHCI steps A-D (docs/ahci.md): boot from a legacy-IDE disk, put the persistence
/// disk ALONE on an ich9-ahci controller (so block-driver targets it on port 0 -
/// mirroring the T630, where the SSD is the only SATA disk and boot is elsewhere),
/// and verify detection, IDENTIFY, and the full fs stack (mount + file round-trip)
/// running over AHCI READ/WRITE DMA EXT.
fn run_blockdev_test() {
    println!("\n=== AHCI steps A-D: detect + IDENTIFY + fs over AHCI ===");
    cmd_build_blockdev();

    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);

    let _ = std::fs::create_dir_all("build/tests");
    // Persistence disk, formatted, ALONE on the AHCI controller (→ block-driver
    // port 0). The boot image is on legacy IDE so it is not a SATA disk.
    let persist = "build/tests/persist_ahci.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("failed to create persist disk");
    format_superblock(persist);

    let serial = "build/tests/ahci_test_serial.log";
    let _ = std::fs::remove_file(serial);
    let img = std::fs::canonicalize(&image_path).unwrap_or_else(|_| image_path.to_path_buf());
    let img_str = img.to_string_lossy().replace('\\', "/");
    let persist_abs = std::fs::canonicalize(persist).unwrap_or_else(|_| std::path::PathBuf::from(persist));
    let persist_str = persist_abs.to_string_lossy().replace('\\', "/");

    let mut cmd = std::process::Command::new(qemu::qemu_binary());
    cmd.args([
        "-m", "512M", "-smp", "2",
        // Boot disk on legacy IDE (PIIX3) - SeaBIOS boots it; it is NOT SATA so
        // block-driver's AHCI scan ignores it.
        "-drive", &format!("format=raw,file={img_str},if=ide"),
        // The persistence disk ALONE on an explicit AHCI controller → port 0.
        "-device", "ich9-ahci,id=ahci",
        "-drive", &format!("id=data,format=raw,file={persist_str},if=none"),
        "-device", "ide-hd,drive=data,bus=ahci.0",
        "-serial", &format!("file:{serial}"),
        "-serial", "null",
        "-display", "none", "-no-reboot", "-no-shutdown",
    ]);
    let mut child = cmd.spawn().unwrap_or_else(|e| { eprintln!("ahci: failed to launch QEMU: {e}"); std::process::exit(1); });
    println!("ahci: booting (IDE boot + ich9-ahci data disk), ~25s …");
    std::thread::sleep(std::time::Duration::from_secs(25));
    let _ = child.kill();
    let _ = child.wait();

    let log = std::fs::read_to_string(serial).unwrap_or_default().replace('\r', "");
    // The kernel's table of every PCI device: it knows no device class by name.
    let pci_found  = log.contains("class 0x010601");
    let identify   = log.contains("IDENTIFY OK");
    let serving    = log.contains("AHCI serving block I/O");
    let fs_mounted = log.contains("fs: mounted GSFS");            // step C: AHCI ReadBlock
    let fs_file    = log.contains("fs: file round-trip OK")       // step D: AHCI WriteBlock+ReadBlock
        || log.contains("fs: persisted file 'greeting' verified");
    // step E: hierarchical GSFS - mkdir + a file nested inside it, walked by path.
    let fs_hier = (log.contains("fs: mkdir /etc OK") && log.contains("fs: nested file round-trip OK (/etc/motd)"))
        || log.contains("fs: nested '/etc/motd' verified across boot");
    let no_panic   = !log.contains("KERNEL PANIC");

    for l in log.lines().filter(|l| l.contains("AHCI") || l.contains("block-driver") || l.contains("fs:")) {
        println!("ahci:   | {}", l.trim());
    }
    println!("ahci:   detect + IDENTIFY ... {}", if pci_found && identify { "yes" } else { "NO" });
    println!("ahci:   serving block I/O ... {}", if serving { "yes" } else { "NO" });
    println!("ahci:   fs mounted (AHCI ReadBlock) ... {}", if fs_mounted { "yes" } else { "NO" });
    println!("ahci:   fs file round-trip (AHCI WriteBlock+ReadBlock) ... {}", if fs_file { "yes" } else { "NO" });
    println!("ahci:   fs hierarchy (mkdir + nested path) ... {}", if fs_hier { "yes" } else { "NO" });
    println!("ahci:   kernel did not panic ... {}", if no_panic { "yes" } else { "NO" });

    let ab = if pci_found && identify && no_panic { "PASS" } else { "FAIL" };
    let c  = if fs_mounted && no_panic { "PASS" } else { "FAIL" };
    let d  = if fs_file && no_panic { "PASS" } else { "FAIL" };
    let e  = if fs_hier && no_panic { "PASS" } else { "FAIL" };
    println!("\n  [AHCI.A/B]  detect + port init + IDENTIFY        … {ab}");
    println!("  [AHCI.C]    read (fs mounts over AHCI)            … {c}");
    println!("  [AHCI.D]    write (fs file round-trip over AHCI)  … {d}");
    println!("  [GSFS.E]    hierarchy (mkdir + nested path walk)  … {e}");
    let passed = (ab == "PASS") as u32 + (c == "PASS") as u32 + (d == "PASS") as u32 + (e == "PASS") as u32;
    println!("\n  {passed} passed  {} failed", 4 - passed);
    if passed != 4 {
        std::process::exit(1);
    }
}

/// Boot the AHCI image once with `persist` alone on an ich9-ahci controller and
/// the boot image on legacy IDE; capture and return the serial log.
fn boot_ahci_qemu(img_str: &str, persist_str: &str, serial: &str, secs: u64) -> String {
    let _ = std::fs::remove_file(serial);
    let mut cmd = std::process::Command::new(qemu::qemu_binary());
    cmd.args([
        "-m", "512M", "-smp", "2",
        "-drive", &format!("format=raw,file={img_str},if=ide"),
        "-device", "ich9-ahci,id=ahci",
        "-drive", &format!("id=data,format=raw,file={persist_str},if=none"),
        "-device", "ide-hd,drive=data,bus=ahci.0",
        "-serial", &format!("file:{serial}"),
        "-serial", "null",
        "-display", "none", "-no-reboot", "-no-shutdown",
    ]);
    let mut child = cmd.spawn().unwrap_or_else(|e| { eprintln!("ahci: failed to launch QEMU: {e}"); std::process::exit(1); });
    std::thread::sleep(std::time::Duration::from_secs(secs));
    let _ = child.kill();
    let _ = child.wait();
    std::fs::read_to_string(serial).unwrap_or_default().replace('\r', "")
}

/// AHCI reboot survival: format once, boot (fs writes `greeting` over AHCI), then
/// reboot on the SAME SATA disk image - fs must read it back over AHCI.
fn run_blockdev_reboot_test() {
    println!("\n=== AHCI reboot survival (write → reboot → read, over SATA) ===");
    cmd_build_blockdev();

    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);

    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_ahci_reboot.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("failed to create persist disk");
    format_superblock(persist);

    let img = std::fs::canonicalize(&image_path).unwrap_or_else(|_| image_path.to_path_buf());
    let img_str = img.to_string_lossy().replace('\\', "/");
    let persist_abs = std::fs::canonicalize(persist).unwrap_or_else(|_| std::path::PathBuf::from(persist));
    let persist_str = persist_abs.to_string_lossy().replace('\\', "/");

    println!("ahci: boot 1 - fs creates 'greeting' over AHCI, ~25s …");
    let log1 = boot_ahci_qemu(&img_str, &persist_str, "build/tests/ahci_reboot_1.log", 25);
    let created = log1.contains("fs: file round-trip OK (greeting)");

    println!("ahci: boot 2 - SAME SATA disk, no reformat, fs reads it back, ~25s …");
    let log2 = boot_ahci_qemu(&img_str, &persist_str, "build/tests/ahci_reboot_2.log", 25);
    // Match the END of the line - the "fs:" prefix can be clobbered by a concurrent
    // shell write on the shared serial (cosmetic interleaving), but the tail is safe.
    let survived = log2.contains("verified across boot");
    for l in log2.lines().filter(|l| l.contains("fs:") || l.contains("IDENTIFY")) {
        println!("ahci:   boot2 | {}", l.trim());
    }
    let panic = log1.contains("KERNEL PANIC") || log2.contains("KERNEL PANIC");
    println!("ahci:   boot 1 created 'greeting' ... {}", if created { "yes" } else { "NO" });
    println!("ahci:   boot 2 read it back from SATA ... {}", if survived { "yes" } else { "NO" });

    if created && survived && !panic {
        println!("\n  [AHCI.R]  reboot survival over SATA  … PASS\n\n  1 passed  0 failed");
    } else {
        println!("\n  [AHCI.R]  reboot survival over SATA  … FAIL\n\n  0 passed  1 failed");
        std::process::exit(1);
    }
}

/// GSFS0008 integrity: a corrupt block is a **loud refusal** (§3.12), never silently read
/// back as garbage. Three cases, all observable in the boot log:
///   (1) corrupt a superblock byte → `fs` mount fails its CRC check → "no filesystem".
///   (2) corrupt the root directory block → mount OK but the first dir op logs a
///       "directory block CRC mismatch" - never returns records from a bad block.
///   (3) corrupt a file's data block → reading it logs a "data block CRC mismatch" - never
///       returns bytes from a bad block (the GSFS0008 per-data-block CRC).
fn run_fs_corruption_test() {
    println!("\n=== fs: GSFS0008 integrity - corrupt block → loud refusal (§3.12) ===");
    cmd_build_blockdev();

    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let img = std::fs::canonicalize(&image_path).unwrap_or_else(|_| image_path.to_path_buf());
    let img_str = img.to_string_lossy().replace('\\', "/");
    let _ = std::fs::create_dir_all("build/tests");

    // Helper: make a formatted 16 MiB GSFS0008 disk, corrupt one byte, return its abs path.
    let make = |name: &str, corrupt: &dyn Fn(&mut [u8])| -> String {
        let p = format!("build/tests/{}", name);
        std::fs::write(&p, vec![0u8; 16 * 1024 * 1024]).expect("create disk");
        format_superblock(&p);
        let mut data = std::fs::read(&p).unwrap();
        corrupt(&mut data);
        std::fs::write(&p, &data).unwrap();
        let abs = std::fs::canonicalize(&p).unwrap_or_else(|_| std::path::PathBuf::from(&p));
        abs.to_string_lossy().replace('\\', "/")
    };

    // Case 1a (GSFS0008): corrupt ONLY the primary superblock (flip free_blocks @64 - a
    // CRC-covered byte, not the magic). Mount must RECOVER from the backup at the last block.
    let sb1_disk = make("fs_corrupt_sb1.img", &|d: &mut [u8]| d[64] ^= 0xFF);
    println!("fs: case 1a - corrupt PRIMARY superblock only, boot (~25s) …");
    let log1a = boot_ahci_qemu(&img_str, &sb1_disk, "build/tests/fs_corrupt_sb1.log", 25);
    let sb1_recovered = log1a.contains("recovered from backup superblock");
    // Match the geometry tail ("GSFS0008 (…") not "fs: mounted GSFS" - a concurrent shell write
    // can split the prefix on the shared serial. No "no filesystem" confirms it didn't refuse.
    let sb1_mounted = log1a.contains("GSFS0008 (") && !log1a.contains("fs: no filesystem");
    let sb1_no_panic = !log1a.contains("KERNEL PANIC");

    // Case 1b: corrupt BOTH copies (primary @64 and the backup at the last block). With no good
    // copy left, mount must refuse loudly and NOT mount.
    let sb2_disk = make("fs_corrupt_sb2.img", &|d: &mut [u8]| {
        let total = u64::from_le_bytes(d[16..24].try_into().unwrap()) as usize;
        d[64] ^= 0xFF;                       // primary
        d[(total - 1) * 512 + 64] ^= 0xFF;   // backup (last block)
    });
    println!("fs: case 1b - corrupt BOTH superblock copies, boot (~25s) …");
    let log1b = boot_ahci_qemu(&img_str, &sb2_disk, "build/tests/fs_corrupt_sb2.log", 25);
    let sb_refused = log1b.contains("checksum mismatch");
    let sb_nofs = log1b.contains("fs: no filesystem");
    let sb_not_mounted = !log1b.contains("fs: mounted GSFS");
    let sb_no_panic = !log1b.contains("KERNEL PANIC");

    // Case 2: leave the superblock valid; corrupt the ROOT directory block's record region.
    // root_first_block is the u64 at superblock offset 48.
    let dir_disk = make("fs_corrupt_dir.img", &|d: &mut [u8]| {
        let root = u64::from_le_bytes(d[48..56].try_into().unwrap()) as usize;
        d[root * 512] ^= 0xFF; // flip a byte in the 448-byte record region → trailer CRC fails
    });
    println!("fs: case 2 - corrupt root directory block, boot (~25s) …");
    let log2 = boot_ahci_qemu(&img_str, &dir_disk, "build/tests/fs_corrupt_dir.log", 25);
    let dir_mounted = log2.contains("fs: mounted GSFS");                 // superblock OK
    // MATCH THE BEHAVIOUR, NOT ONE SENTENCE. This asked for the literal phrase "directory block CRC
    // mismatch", which is the wording of the NON-ROOT path (`fs: directory block CRC mismatch at lba
    // N - refusing`). This case corrupts the ROOT block, which takes its own path and says something
    // else entirely: "CRC mismatch on directory block lba N ..." followed by a ROOT-specific refusal
    // explaining that no redundancy exists for it. `fs` was loud and correct the whole time and the
    // assertion was looking for the wrong string, so the suite sat red on `main` (see `backlog/32`).
    //
    // Both wordings are accepted now, because what is being asserted is that the mismatch was
    // REPORTED - not which of two correct sentences reported it.
    let dir_caught = log2.contains("CRC mismatch on directory block")
        || log2.contains("directory block CRC mismatch")
        || log2.contains("failed its CRC");                              // loud
    let dir_no_garbage = !log2.contains("round-trip OK (greeting)");     // never silently succeeded
    let dir_no_panic = !log2.contains("KERNEL PANIC");

    // Case 3 (GSFS0008): bake /probe.bin, then flip a PAYLOAD byte in its first data block.
    // The selftest reads /probe.bin → the per-data-block CRC catches it (loud), read fails.
    let data_disk = {
        let p = "build/tests/fs_corrupt_data.img";
        std::fs::write(p, vec![0u8; 16 * 1024 * 1024]).expect("create disk");
        format_superblock(p);
        gsfs_add_file(p, "probe.bin", b"data-block integrity check payload - must read back exactly");
        let mut d = std::fs::read(p).unwrap();
        let root = u64::from_le_bytes(d[48..56].try_into().unwrap()) as usize;
        let rd = root * 512;
        let mut first_block = 0usize;
        for slot in 0..7 {
            let r = rd + slot * 64;
            if d[r] == 1 { first_block = u64::from_le_bytes(d[r + 48..r + 56].try_into().unwrap()) as usize; break; }
        }
        d[first_block * 512] ^= 0xFF; // flip a payload byte (not the CRC @508) → data CRC fails
        std::fs::write(p, &d).unwrap();
        let abs = std::fs::canonicalize(p).unwrap_or_else(|_| std::path::PathBuf::from(p));
        abs.to_string_lossy().replace('\\', "/")
    };
    println!("fs: case 3 - corrupt a file data block, boot (~25s) …");
    let log3 = boot_ahci_qemu(&img_str, &data_disk, "build/tests/fs_corrupt_data.log", 25);
    let data_caught = log3.contains("data block CRC mismatch");           // loud
    let data_failed = log3.contains("probe.bin read FAILED");             // read refused
    let data_no_garbage = !log3.contains("probe.bin read OK");            // never silently returned bytes
    let data_no_panic = !log3.contains("KERNEL PANIC");

    let mut all = true;
    for (tag, ok) in [
        ("case1a: primary corrupt → recovered from backup", sb1_recovered),
        ("case1a: filesystem mounted after recovery", sb1_mounted),
        ("case1a: no kernel panic", sb1_no_panic),
        ("case1b: both copies corrupt → refused", sb_refused),
        ("case1b: reported no filesystem", sb_nofs),
        ("case1b: did NOT mount corrupt fs", sb_not_mounted),
        ("case1b: no kernel panic", sb_no_panic),
        ("case2: superblock intact (mounted)", dir_mounted),
        ("case2: directory CRC mismatch caught (loud)", dir_caught),
        ("case2: never silently returned records", dir_no_garbage),
        ("case2: no kernel panic", dir_no_panic),
        ("case3: data block CRC mismatch caught (loud)", data_caught),
        ("case3: read refused (no garbage)", data_failed && data_no_garbage),
        ("case3: no kernel panic", data_no_panic),
    ] {
        println!("  {} … {}", if ok { "PASS" } else { "FAIL" }, tag);
        all &= ok;
    }
    if all {
        println!("\n  [GSFS.crc]  integrity + backup superblock: corruption is loud or recovered  … PASS\n\n  14 passed  0 failed");
    } else {
        println!("\n  [GSFS.crc]  integrity  … FAIL\n");
        std::process::exit(1);
    }
}

/// Large files: a 200 KiB file (far past the 3584-byte single-message chunk) written and
/// read in streaming chunks via WRITE_NEW/WRITE_AT/READ_AT, then verified to **persist
/// across a reboot**. The fs self-test creates the file on boot 1 (and verifies the
/// round-trip) and re-verifies it on boot 2 on the SAME disk - proving both the streaming
/// path and durability of a large file.
fn run_fs_large_test() {
    println!("\n=== fs: large files (200 KiB streaming round-trip + reboot survival) ===");
    cmd_build_blockdev();

    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);

    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_fs_large.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("failed to create persist disk");
    format_superblock(persist);

    let img = std::fs::canonicalize(&image_path).unwrap_or_else(|_| image_path.to_path_buf());
    let img_str = img.to_string_lossy().replace('\\', "/");
    let persist_abs = std::fs::canonicalize(persist).unwrap_or_else(|_| std::path::PathBuf::from(persist));
    let persist_str = persist_abs.to_string_lossy().replace('\\', "/");

    println!("fs: boot 1 - write + read back a 200 KiB file (streaming), ~25s …");
    let log1 = boot_ahci_qemu(&img_str, &persist_str, "build/tests/fs_large_1.log", 25);
    let wrote = log1.contains("large-file 204800 B round-trip OK");

    println!("fs: boot 2 - SAME disk, re-read the 200 KiB file, ~25s …");
    let log2 = boot_ahci_qemu(&img_str, &persist_str, "build/tests/fs_large_2.log", 25);
    let survived = log2.contains("large-file 204800 B round-trip OK");
    let no_bad = !log1.contains("large-file MISMATCH") && !log2.contains("large-file MISMATCH")
        && !log1.contains("large write") && !log2.contains("large-file READ FAILED");
    let no_panic = !log1.contains("KERNEL PANIC") && !log2.contains("KERNEL PANIC");

    println!("fs:   boot 1 streaming write+read 200 KiB ... {}", if wrote { "yes" } else { "NO" });
    println!("fs:   boot 2 re-read across reboot ... {}", if survived { "yes" } else { "NO" });
    println!("fs:   no mismatch / no panic ... {}", if no_bad && no_panic { "yes" } else { "NO" });

    if wrote && survived && no_bad && no_panic {
        println!("\n  [FS.large]  200 KiB streaming round-trip + reboot survival  … PASS\n\n  1 passed  0 failed");
    } else {
        println!("\n  [FS.large]  large files  … FAIL\n\n  0 passed  1 failed");
        std::process::exit(1);
    }
}

/// Extent lists / fragmentation (Phase I, GSFS0008). A `frag-test` build fills a small SATA
/// disk with 2-block files, deletes every other one to scatter free space into ~2-block gaps,
/// then writes a 20-block `/frag.bin` - far bigger than any gap, so contiguous allocation must
/// fail and the file is stored FRAGMENTED across an extent list. We assert it became
/// `ITYPE_FILE_FRAG`, that the streaming read-back matches, and (boot 2) that the extent list
/// survives a reboot. Proves the fragmented data path + extent-block CRC + reboot durability.
fn run_fs_frag_test() {
    println!("\n=== fs: extent lists / fragmentation (GSFS0008 - forced fragmented file) ===");
    build_blockdev_fs("frag-test", "");

    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);

    let _ = std::fs::create_dir_all("build/tests");
    // Small disk (160 KiB) so the fill loop completes quickly but leaves plenty of free space
    // (~100 blocks) after the every-other delete for the fragmented 20-block file.
    let persist = "build/tests/persist_fs_frag.img";
    std::fs::write(persist, vec![0u8; 160 * 1024]).expect("failed to create persist disk");
    format_superblock(persist);

    let img = std::fs::canonicalize(&image_path).unwrap_or_else(|_| image_path.to_path_buf());
    let img_str = img.to_string_lossy().replace('\\', "/");
    let persist_abs = std::fs::canonicalize(persist).unwrap_or_else(|_| std::path::PathBuf::from(persist));
    let persist_str = persist_abs.to_string_lossy().replace('\\', "/");

    let mut pass = 0; let mut fail = 0;
    let mut check = |ok: bool, label: &str| {
        if ok { println!("  PASS … {}", label); pass += 1; } else { println!("  FAIL … {}", label); fail += 1; }
    };

    println!("fs: boot 1 - fill, fragment free space, write a forced-fragmented file, ~40s …");
    let log1 = boot_ahci_qemu(&img_str, &persist_str, "build/tests/fs_frag_1.log", 40);
    check(log1.contains("[frag] filled"), "boot1: filled the disk with small files");
    check(log1.contains("[frag] deleted"), "boot1: scattered free space (deleted every other)");
    check(log1.contains("/frag.bin is FRAGMENTED"), "boot1: file forced onto the fragmented (extent-list) path");
    check(!log1.contains("NOT fragmented"), "boot1: contiguous allocation genuinely failed");
    check(log1.contains("[frag] write+read round-trip OK"), "boot1: fragmented file reads back exactly");
    check(!log1.contains("CRC mismatch"), "boot1: no extent/data CRC failure");
    check(!log1.contains("KERNEL PANIC"), "boot1: no kernel panic");

    println!("fs: boot 2 - SAME disk, re-read the fragmented file across a reboot, ~25s …");
    let log2 = boot_ahci_qemu(&img_str, &persist_str, "build/tests/fs_frag_2.log", 25);
    check(log2.contains("/frag.bin present after reboot (FRAGMENTED"), "boot2: extent list persisted (still fragmented)");
    check(log2.contains("[frag] reboot re-read OK"), "boot2: re-read matches after reboot");
    check(!log2.contains("reboot re-read FAILED"), "boot2: no read failure");
    check(!log2.contains("KERNEL PANIC") && !log2.contains("CRC mismatch"), "boot2: no panic, no corruption");

    println!();
    if fail == 0 {
        println!("  [FS.frag]  extent lists / fragmentation  … PASS\n\n  {} passed  0 failed", pass);
    } else {
        println!("  [FS.frag]  extent lists / fragmentation  … FAIL\n\n  {} passed  {} failed", pass, fail);
        std::process::exit(1);
    }
}

/// Data journaling (Phase J, opt-in per write). A `data-journal-test` build creates `/jdata.bin`
/// (its data blocks left ZERO on disk), then issues ONE **journaled** `write_at` (`OP_WRITE_AT_J`)
/// through a transaction that halts right after the commit record - so the chunk's data lives only
/// in the journal, never written to its home LBAs. The next boot's mount must REPLAY it from the
/// journal. Airtight: the home blocks were zero (a zero block fails the data CRC), so reading the
/// file back correctly can only mean the journal supplied the data - proving the chunk was
/// crash-atomic, not torn. Contrast with `fs-journal` (metadata replay; here it's the DATA).
fn run_fs_djournal_test() {
    println!("\n=== fs: data journaling (Phase J - journaled write_at survives a crash) ===");
    build_blockdev_fs("data-journal-test", "");

    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);

    let _ = std::fs::create_dir_all("build/tests");
    let disk = "build/tests/persist_fs_djournal.img";
    std::fs::write(disk, vec![0u8; 16 * 1024 * 1024]).expect("create disk");
    format_superblock(disk);

    let img = std::fs::canonicalize(&image_path).unwrap_or_else(|_| image_path.to_path_buf());
    let img_str = img.to_string_lossy().replace('\\', "/");
    let disk_abs = std::fs::canonicalize(disk).unwrap_or_else(|_| std::path::PathBuf::from(disk));
    let disk_str = disk_abs.to_string_lossy().replace('\\', "/");

    let mut pass = 0; let mut fail = 0;
    let mut check = |ok: bool, label: &str| {
        if ok { println!("  PASS … {}", label); pass += 1; } else { println!("  FAIL … {}", label); fail += 1; }
    };

    println!("fs: boot 1 - journaled write_at, halt after commit record (data only in journal), ~25s …");
    let log1 = boot_ahci_qemu(&img_str, &disk_str, "build/tests/fs_djournal_1.log", 25);
    check(log1.contains("halting before checkpoint"), "boot1: crashed right after the commit record");
    check(!log1.contains("jdata write_new FAILED") && !log1.contains("did NOT crash"), "boot1: journaled write actually started + crashed");
    check(!log1.contains("KERNEL PANIC"), "boot1: no kernel panic");

    println!("fs: boot 2 - SAME disk, mount must replay the DATA from the journal, ~25s …");
    let log2 = boot_ahci_qemu(&img_str, &disk_str, "build/tests/fs_djournal_2.log", 25);
    check(log2.contains("journal recovered"), "boot2: mount replayed the committed transaction");
    check(log2.contains("jdata RECOVERED+VERIFIED"), "boot2: recovered data is exactly correct (journal supplied it, not the zero home blocks)");
    check(!log2.contains("DATA MISMATCH") && !log2.contains("data not recovered"), "boot2: no mismatch, data was recovered");
    check(!log2.contains("KERNEL PANIC") && !log2.contains("CRC mismatch"), "boot2: no panic, no corruption");

    println!();
    if fail == 0 {
        println!("  [FS.djournal]  opt-in data journaling: journaled write survives a crash  … PASS\n\n  {} passed  0 failed", pass);
    } else {
        println!("  [FS.djournal]  data journaling  … FAIL\n\n  {} passed  {} failed", pass, fail);
        std::process::exit(1);
    }
}

/// Crash-consistency (Phase C). Two parts, both over a real SATA disk image:
///   Part 1 (REPLAY): a `journal-crash-test` build writes a file through a transaction that
///     halts right after the commit record is durable but before the checkpoint (simulated
///     power loss). On the next boot, `mount`'s recovery replays the committed transaction
///     from the journal - the file is present with the right bytes.
///   Part 2 (REJECT): a normal build boots a disk whose journal holds a commit record with a
///     BAD checksum (a torn/garbage commit). Recovery must IGNORE it - no replay, mount clean.
fn run_fs_journal_test() {
    println!("\n=== fs: crash-consistency (journal replay + reject invalid commit) ===");
    const FS_JOURNAL_MAGIC: u32 = 0x474A_3034; // "GJ04" - must match services/fs JOURNAL_MAGIC

    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    let limine_dir = std::path::Path::new("tools/limine");
    let _ = std::fs::create_dir_all("build/tests");
    let mut pass = 0; let mut fail = 0;
    let mut check = |ok: bool, label: &str| {
        if ok { println!("  PASS … {}", label); pass += 1; } else { println!("  FAIL … {}", label); fail += 1; }
    };

    // ── Part 1: replay a committed-but-unfinished transaction ──
    build_blockdev_fs("journal-crash-test", "");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let img = std::fs::canonicalize(&image_path).unwrap_or_else(|_| image_path.to_path_buf());
    let img_str = img.to_string_lossy().replace('\\', "/");

    let disk = "build/tests/fs_journal.img";
    std::fs::write(disk, vec![0u8; 16 * 1024 * 1024]).expect("create disk");
    format_superblock(disk);
    let disk_abs = std::fs::canonicalize(disk).unwrap_or_else(|_| std::path::PathBuf::from(disk));
    let disk_str = disk_abs.to_string_lossy().replace('\\', "/");

    println!("fs: boot 1 - write /jcrash.txt, halt after commit record (simulated crash), ~25s …");
    let log1 = boot_ahci_qemu(&img_str, &disk_str, "build/tests/fs_journal_1.log", 25);
    check(log1.contains("halting before checkpoint"), "part1 boot1: crashed right after the commit record");
    check(!log1.contains("did NOT crash"), "part1 boot1: the crash actually fired");
    check(!log1.contains("KERNEL PANIC"), "part1 boot1: no kernel panic");

    println!("fs: boot 2 - SAME disk, mount must replay the journal, ~25s …");
    let log2 = boot_ahci_qemu(&img_str, &disk_str, "build/tests/fs_journal_2.log", 25);
    check(log2.contains("journal recovered"), "part2 boot2: mount replayed the committed transaction");
    check(log2.contains("jcrash RECOVERED+VERIFIED"), "part2 boot2: recovered file has the right bytes");
    check(!log2.contains("DATA MISMATCH"), "part2 boot2: no data mismatch");
    check(!log2.contains("KERNEL PANIC") && !log2.contains("CRC mismatch"), "part2 boot2: no panic, no corruption");

    // ── Part 2: a normal build must REJECT a commit record with a bad CRC ──
    build_blockdev_fs("selftest", "");
    let image2 = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image2);
    let img2 = std::fs::canonicalize(&image2).unwrap_or_else(|_| image2.to_path_buf());
    let img2_str = img2.to_string_lossy().replace('\\', "/");

    let disk2 = "build/tests/fs_journal_bad.img";
    std::fs::write(disk2, vec![0u8; 16 * 1024 * 1024]).expect("create disk2");
    format_superblock(disk2);
    // Fabricate a commit record with a VALID magic but a DELIBERATELY WRONG crc at journal_start.
    {
        let mut data = std::fs::read(disk2).unwrap();
        let journal_start = u64::from_le_bytes(data[108..116].try_into().unwrap()) as usize;
        let off = journal_start * 512;
        data[off..off + 4].copy_from_slice(&FS_JOURNAL_MAGIC.to_le_bytes());
        data[off + 4..off + 8].copy_from_slice(&2u32.to_le_bytes()); // n = 2
        data[off + 8..off + 24].copy_from_slice(&[7u8; 16]);          // bogus home LBAs
        data[off + 508..off + 512].copy_from_slice(&0xDEAD_BEEFu32.to_le_bytes()); // wrong CRC
        std::fs::write(disk2, &data).unwrap();
    }
    let disk2_abs = std::fs::canonicalize(disk2).unwrap_or_else(|_| std::path::PathBuf::from(disk2));
    let disk2_str = disk2_abs.to_string_lossy().replace('\\', "/");

    println!("fs: boot 3 - journal has a commit record with a BAD crc; recovery must ignore it, ~22s …");
    let log3 = boot_ahci_qemu(&img2_str, &disk2_str, "build/tests/fs_journal_bad.log", 22);
    check(log3.contains("mounted GSFS0008"), "reject: filesystem mounted cleanly");
    check(!log3.contains("journal recovered"), "reject: did NOT replay the bad-CRC commit");
    check(log3.contains("round-trip OK (greeting)") || log3.contains("verified across boot"),
          "reject: fs serves normally (greeting round-trip)");
    check(!log3.contains("KERNEL PANIC"), "reject: no kernel panic");

    if fail == 0 {
        println!("\n  [FS.journal]  crash-consistency: replay committed, reject torn  … PASS\n\n  {} passed  0 failed", pass);
    } else {
        println!("\n  [FS.journal]  crash-consistency  … FAIL\n\n  {} passed  {} failed", pass, fail);
        std::process::exit(1);
    }
}

/// Step 3a: raw-disk tolerance. Boot with an UNFORMATTED disk on the AHCI controller
/// (no `mkfs`): `fs` must learn the disk's capacity (OP_CAPACITY), recognise there is no
/// filesystem, NOT auto-format (§3.12), and stay up serving - never panic, never hang.
fn run_drives_raw_test() {
    println!("\n=== drives 3a: raw-disk tolerance (capacity + no auto-format) ===");
    cmd_build_blockdev();

    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);

    let _ = std::fs::create_dir_all("build/tests");
    // A RAW disk - zeros, deliberately NOT formatted with `format_superblock`.
    let persist = "build/tests/persist_ahci_raw.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("failed to create raw disk");

    let img = std::fs::canonicalize(&image_path).unwrap_or_else(|_| image_path.to_path_buf());
    let img_str = img.to_string_lossy().replace('\\', "/");
    let persist_abs = std::fs::canonicalize(persist).unwrap_or_else(|_| std::path::PathBuf::from(persist));
    let persist_str = persist_abs.to_string_lossy().replace('\\', "/");

    println!("drives: booting with a RAW (unformatted) AHCI disk, ~25s …");
    let log = boot_ahci_qemu(&img_str, &persist_str, "build/tests/drives_raw.log", 25);

    let capacity = log.contains("fs: disk capacity =");           // OP_CAPACITY round-trip
    let no_fs    = log.contains("fs: no filesystem (no drive is marked as in use");
    let serving  = log.contains("fs: serving file API");          // fs stayed up
    let not_formatted = !log.contains("fs: mounted GSFS");         // did NOT auto-format
    let no_panic = !log.contains("KERNEL PANIC");

    for l in log.lines().filter(|l| l.contains("fs:") || l.contains("IDENTIFY OK")) {
        println!("drives:   | {}", l.trim());
    }
    println!("drives:   learned capacity (OP_CAPACITY) ... {}", if capacity { "yes" } else { "NO" });
    println!("drives:   recognised raw disk, no auto-format ... {}", if no_fs && not_formatted { "yes" } else { "NO" });
    println!("drives:   fs stayed up serving ... {}", if serving { "yes" } else { "NO" });
    println!("drives:   kernel did not panic ... {}", if no_panic { "yes" } else { "NO" });

    if capacity && no_fs && serving && not_formatted && no_panic {
        println!("\n  [DRIVES.raw]  raw-disk tolerance  … PASS\n\n  1 passed  0 failed");
    } else {
        println!("\n  [DRIVES.raw]  raw-disk tolerance  … FAIL\n\n  0 passed  1 failed");
        std::process::exit(1);
    }
}

/// Step 3b: scripted `drives` end-to-end. Build the bare-metal image (now spawns
/// block-driver + fs before the shell), attach a RAW AHCI disk, and script
/// `drives` → `drives flash drive as data` (with [y/N] confirm) → list → `drives set label`.
fn run_drives_scripted_test() {
    println!("\n=== drives 3b: flash + label from the shell (RAW AHCI disk) ===");
    cmd_build_bare_metal();

    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);

    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_drives_raw.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("failed to create raw disk");

    crate::shell_test::run_drives(&image_path, persist, 4);
}

/// Step 4: scripted file commands (ls/read/write/mkdir/cd). Build bare-metal, attach a
/// RAW AHCI disk, flash it, then exercise the file commands incl. relative paths + `..`.
/// `osdev test sticky` - two boots on ONE disk, proving a sticky capture resumes unattended.
fn run_sticky_test() {
    let kernel_elf = std::path::Path::new("target/x86_64-godspeed/release/kernel");
    let kernel_elf = if kernel_elf.exists() { kernel_elf } else { std::path::Path::new("target/x86_64-unknown-none/release/kernel") };
    if !kernel_elf.exists() { eprintln!("kernel ELF not found - run `osdev build` first"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_sticky.img";
    std::fs::write(persist, vec![0u8; 32 * 1024 * 1024]).expect("failed to create persist disk");
    crate::shell_test::run_sticky(&image_path, persist, 4);
}

/// Rebuild `svcs` with their test-only `slow-replies` feature, then the supervisor that embeds them and the
/// kernel that embeds it - after `build_blockdev_fs`, which built them plain.
fn build_slow_services(svcs: &[&str]) {
    for svc in svcs {
        let _ = std::process::Command::new("cargo")
            .args(["clean", "--release", "-p", svc, "--target", "x86_64-unknown-none"]).status();
        let status = std::process::Command::new("cargo")
            .args(["build", "--release", "-p", svc, "--target", "x86_64-unknown-none", "--features", "slow-replies"])
            .status().unwrap_or_else(|e| panic!("failed to run cargo build for {}: {}", svc, e));
        if !status.success() { eprintln!("build: {} (slow-replies) FAILED", svc); std::process::exit(1); }
        println!("build: {} (slow-replies) OK", svc);
    }
    clean_supervisor();
    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "supervisor", "--target", "x86_64-unknown-none",
               "--features", "supervisor/bare-metal,supervisor/blockdev"])
        .status().unwrap_or_else(|e| panic!("failed to run cargo build for supervisor: {}", e));
    if !status.success() { eprintln!("build: supervisor FAILED"); std::process::exit(1); }
    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "kernel", "--target", "x86_64-unknown-none"]
              .iter().map(|s| s.to_string())
              .chain(kernel_feature_args()))
        .status().expect("failed to run cargo build for kernel");
    if !status.success() { eprintln!("build: kernel FAILED"); std::process::exit(1); }
    println!("build: slow services embedded");
}

/// `osdev test shutdown` (`docs/shutdown.md`): the whole of `shutdown` at the prompt, over a real disk. The shell sets,
/// shows and cancels the deadline the KERNEL holds; `power` warns and tidies up; the deadline fires with nothing
/// asking and QEMU (launched without `-no-shutdown`) switches itself off - ACPI S5 on x86.
fn run_shutdown_test() {
    println!("\n=== shutdown: the shell's command, the kernel's deadline, power's tidy-up ===");
    build_blockdev_fs("selftest", "");
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_shutdown.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("create disk");
    format_superblock(persist);
    crate::shell_test::run_shutdown(&image_path, persist, 2);
}

/// `osdev test quit` (`backlog/fixed/89`): every kind of wait, on a deliberately slow `fs`, recording whether
/// `[q] quit` (and `[b]`) appeared, when, and what `q` did. The record is `build/tests/quit_report.md`.
fn run_quit_test() {
    println!("\n=== quit: every wait on a slow fs - does [q] appear, and does q work? ===");
    build_blockdev_fs("slow-replies", "");
    build_slow_services(&["time", "recorder", "copier", "net-stack"]);
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_quit.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("failed to create raw disk");
    crate::shell_test::run_quit(&image_path, persist, 4);
}

fn run_files_test() {
    println!("\n=== files 4: dir / read / write / mkdir / cd (RAW AHCI disk) ===");
    cmd_build_bare_metal();

    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);

    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_files_raw.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("failed to create raw disk");

    crate::shell_test::run_files(&image_path, persist, 4);
}

/// `osdev test edit` - exercise the full-screen `edit` text editor over the serial console: open
/// a new file, type/backspace/newline, save (^S) + quit (^Q), read it back; edit the existing
/// file (insert at start); and quit with unsaved changes via the discard prompt. Bare-metal shell
/// + a RAW AHCI disk the test formats first (the editor needs a filesystem to save to).
fn run_edit_test() {
    println!("\n=== edit: full-screen text editor - type / save / quit / read-back (AHCI disk) ===");
    cmd_build_bare_metal();
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_edit.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("failed to create raw disk");
    // Pre-format GSFS and bake a MULTI-WINDOW text file (> several IO_CHUNK windows) so the editor
    // exercises the piece-table windowed-load + streaming-save path on a real large file. 400 lines
    // of a fixed shape (no "gsh>" substring - that's the harness sentinel); first "EDITLINE 0000",
    // last "EDITLINE 0399" → asserts the start-edit and the untouched tail both survive a save.
    format_superblock(persist);
    let mut big = String::new();
    for i in 0..400 { big.push_str(&format!("EDITLINE {i:04} the quick brown fox jumps\n")); }
    gsfs_add_file(persist, "big.txt", big.as_bytes());
    crate::shell_test::run_edit(&image_path, persist, 4);
}

/// Host-baked-script test: bake a self-checking `.gsh` suite into a GSFS data disk (the way a
/// suite ships to hardware), boot with it attached, and `run /suite.gsh`. Proves the whole
/// flash-and-run loop AND piped asserts inside a script (which can't be authored on-device).
fn run_script_test() {
    println!("\n=== script: a host-baked .gsh suite, run on boot (GSFS AHCI disk) ===");
    cmd_build_bare_metal();

    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);

    // Host-baked FILE path: bake the SMALL smoke suite (an on-disk .gsh is one ≤4 KiB IPC
    // message - MAX_FILE_BYTES - so the big extensive suite can't be a file). The extensive
    // coverage is the embedded suite, exercised below via `selfcheck` (run in memory). This
    // file proves the script-disk → run-from-file path incl. a piped assert.
    let script_path = "scripts/smoke.gsh";
    let suite = std::fs::read(script_path)
        .unwrap_or_else(|e| { eprintln!("script-test: cannot read {}: {}", script_path, e); std::process::exit(1); });
    let name = std::path::Path::new(script_path).file_name().and_then(|s| s.to_str()).unwrap_or("suite.gsh");

    let _ = std::fs::create_dir_all("build/tests");
    let disk = "build/tests/script_disk.img";
    std::fs::write(disk, vec![0u8; 16 * 1024 * 1024]).expect("failed to create disk");
    format_superblock(disk);
    // The tree a flash gives, because `selfcheck` checks it (part 50, "layout").
    gsfs_layout(disk);
    gsfs_add_file(disk, name, &suite);

    crate::shell_test::run_script(&image_path, disk, name, 4);
}

/// Regenerate the 10 MB complex stress script into `path` (build/ is gitignored - the huge file is
/// NOT committed; the test is self-contained). A green feature-tour prefix (every non-interactive gsh
/// feature) + a safe-to-repeat dynamic block padded to 10 MiB. Deterministic.
fn generate_big_script(path: &str) {
    use std::io::Write;
    let tour = r#"# ============================================================================
#  10 MB gsh STRESS TEST - a COMPLEX, DYNAMIC program using every gsh feature,
#  padded to 10 MB. The run-from-file CODE buffer is SCRIPT_MAX (~7 KiB), so a
#  10 MB script MUST truncate LOUDLY (docs/scripting.md §9, §26.6.1): only the
#  first ~7 KiB runs. The tour is up front; a SAFE-TO-REPEAT dynamic block fills
#  the rest. EXPECTED `failed` count: the two DELIBERATE `read /nope_zzz.txt`
#  misses (they demo `if myfn` taking its else-branch on an Err - you cannot show
#  error-handling without an error) plus the one statement the truncation cuts.
#  (No `input` - it would block an automated run; no `import` - the baked disk
#  carries no library file.)
# ============================================================================
echo ===TEN-MEG-STRESS-BEGIN===

fn label kind {
    if $kind == big { echo LABEL-big } else { echo LABEL-small }
}
fn checkpos n {
    if $n < 0 { echo NEG ; return }
    echo POS-$n
}
fn countdown n {
    if $n <= 0 { echo liftoff } else { echo t-$n ; let m = $n - 1 ; countdown $m }
}

let name = Ada
let mut acc = 0
echo hi-$name
let x = 2 + 3 * 4
let y = ( 2 + 3 ) * 4
echo arith-$x-$y | assert contains arith-14-20

if $x == 14 { echo x-ok } else { fail "x wrong" }
if $x in 12 13 14 15 { echo x-in-set }
write /tenmeg-probe.txt hi
if result == Ok { echo wrote-ok } else { fail "probe write failed" }
delete /tenmeg-probe.txt

for w in alpha beta gamma { echo word-$w }
for i in range 1 11 { acc = $acc + $i }
echo sum-1to10-$acc | assert contains sum-1to10-55
let mut k = 0
loop { k = $k + 1 ; if $k == 2 { continue } ; if $k > 4 { break } ; echo pass-$k }

switch $acc {
    54 55 56 { echo acc-near-55 }
    _        { fail "acc unexpected" }
}

label big
label small
checkpos 7
countdown 3
let cap = $(echo captured-text)
echo got-$cap | assert contains got-captured-text

mkdir /tenmeg
defer delete /tenmeg recursive
write /tenmeg/nums.json '[{"item":"a","v":10},{"item":"b","v":20},{"item":"c","v":30}]'
read /tenmeg/nums.json | from json | count   | assert contains 3
read /tenmeg/nums.json | from json | sum v   | assert contains 60
read /tenmeg/nums.json | from json | max v   | assert contains 30
read /tenmeg/nums.json | from json | avg v   | assert contains 20

# --- output-capture cluster (the three newest features) ---
fn greet who { echo hello-$who }
let g = $(greet Ada)                        # $(fn): capture a FUNCTION's output into a value
echo cap-fn-$g | assert contains cap-fn-hello-Ada
fn always_ok { echo probe }
fn always_bad { read /nope_zzz.txt }
if always_ok { echo IF-FN-THEN } else { fail "if myfn: Ok took else" }
if always_bad { fail "if myfn: Err took then" } else { echo IF-FN-ELSE }
if !always_bad { echo IF-FN-NEG } else { fail "if !myfn wrong" }
write /tenmeg/lines.txt L1
let mut flc = 0
for line in (tree /tenmeg) { flc = $flc + 1 }   # for line in (producer): iterate a producer's lines
if $flc > 0 { echo forline-ran } else { fail "for line: empty" }
echo ===TEN-MEG-TOUR-DONE===

let mut n = 0
"#;
    let mut f = std::fs::File::create(path)
        .unwrap_or_else(|e| { eprintln!("big-script: cannot create {}: {}", path, e); std::process::exit(1); });
    f.write_all(tour.as_bytes()).unwrap();
    let mut written = tour.len();
    let target = 10 * 1024 * 1024;
    let mut i: u64 = 0;
    while written < target {
        let b = format!(
            "# --- dynamic block {0} ---\nn = {0} ; acc = $acc + $n ; if $n > 5 {{ label big }} else {{ label small }}\nfor j in range 0 2 {{ echo blk-{0}-j-$j }}\n",
            i);
        f.write_all(b.as_bytes()).unwrap();
        written += b.len();
        i += 1;
    }
}

/// 10 MB `.gsh` stress: generate + bake a 10 MB complex script into a GSFS disk, boot, and `run` it.
/// Proves the run-from-file BOUND (SCRIPT_MAX): the streaming minifier reads ~7 KiB of CODE and
/// truncates LOUDLY, the complex tour still runs, and the kernel never panics or OOMs on a 10 MB file
/// (§26.6.1, docs/scripting.md §9). `a huge script is a program` - graceful, not catastrophic.
fn run_big_script_test() {
    println!("\n=== big-script: a 10 MB .gsh, run on boot (bounded-load stress) ===");
    cmd_build_bare_metal();

    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);

    let _ = std::fs::create_dir_all("build");
    let script_path = "build/10_meg_shell_script_test.gsh";
    generate_big_script(script_path); // regenerate the 10 MB script (build/ is gitignored, not committed)
    let content = std::fs::read(script_path)
        .unwrap_or_else(|e| { eprintln!("big-script: cannot read {}: {}", script_path, e); std::process::exit(1); });
    let name = std::path::Path::new(script_path).file_name().and_then(|s| s.to_str()).unwrap_or("big.gsh");
    println!("big-script: baking {} ({:.2} MiB) into a GSFS disk...", name, content.len() as f64 / 1024.0 / 1024.0);

    let _ = std::fs::create_dir_all("build/tests");
    let disk = "build/tests/big_script_disk.img";
    std::fs::write(disk, vec![0u8; 16 * 1024 * 1024]).expect("failed to create disk"); // 16 MiB fits a 10 MB file
    format_superblock(disk);
    gsfs_add_file(disk, name, &content);

    crate::shell_test::run_big_script(&image_path, disk, name, 4);
}

/// fmt-idem: localize the streaming-formatter chunk-boundary bug. Bake a jarring file whose formatted
/// output spans several read-chunks, format it TWICE, and diff the two outputs - the first differing
/// byte is at (or just after) a chunk boundary. Fast (no 10 MB).
fn run_fmt_idem_test() {
    println!("\n=== fmt-idem: format-twice diff to localize the chunk-boundary bug ===");
    cmd_build_bare_metal();
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);

    // ~8 KB jarring: formats to ~10 KB, spanning ~3 read-chunks (~3556 each) -> a couple of boundaries.
    let mut fi: Vec<u8> = Vec::new();
    for i in 0..150 {
        fi.extend_from_slice(format!("n = {0} ;   if $n > 3 {{echo a-{0}}} else {{echo b-{0}}}\n", i).as_bytes());
    }
    println!("fmt-idem: baking fi.gsh ({} bytes jarring)...", fi.len());
    let _ = std::fs::create_dir_all("build/tests");
    let disk = "build/tests/fmt_idem_disk.img";
    std::fs::write(disk, vec![0u8; 16 * 1024 * 1024]).expect("failed to create disk");
    format_superblock(disk);
    gsfs_add_file(disk, "fi.gsh", &fi);
    crate::shell_test::run_fmt_idem(&image_path, disk, 4);
}

/// fmt-demo: bake a jarring `jar.gsh` + a 10 MB `huge_fmt.gsh`, boot, and run `fmt` on each - the
/// REAL before/after of the formatter, plus the 10 MB guardrail (refused, untouched).
fn run_fmt_demo_test() {
    println!("\n=== fmt-demo: real before/after of fmt + the 10 MB guardrail ===");
    cmd_build_bare_metal();

    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);

    // A valid but VERY jarring script (stray indent, inline blocks, `;`-joins, erratic spacing).
    let jar: &[u8] = b"let n = 7\n   if $n > 5 {echo big} else {echo small}\nfor i in range 1 4 {   echo item-$i }\n    fn greet who {echo hi-$who}\ngreet world\nswitch $n { 7 {echo seven} _ {echo other} }\nif $n > 0 { if $n < 10 {   echo mid   } }\nlet mut acc = 0 ; for i in range 1 5 { acc = $acc + $i } ; echo sum-$acc\nloop { acc = $acc - 1 ; if $acc < 8 { break } }\necho done-$acc\n";
    // A MEDIUM jarring file (~15 KB) that formats well past one write buffer, so it exercises the
    // multi-flush, block-aligned streamed write (the tiny files above are a single flush).
    let mut med: Vec<u8> = Vec::new();
    for i in 0..300 {
        med.extend_from_slice(format!("n = {0} ;   if $n > 3 {{echo a-{0}}} else {{echo b-{0}}}\n", i).as_bytes());
    }
    // A 10 MB jarring monster (fmt refuses it - past the format bound).
    let mut huge: Vec<u8> = Vec::with_capacity(10 * 1024 * 1024 + 4096);
    huge.extend_from_slice(b"let n = 0\n");
    let mut i: u64 = 0;
    while huge.len() < 10 * 1024 * 1024 {
        huge.extend_from_slice(format!("n = {0} ;   if $n > 3 {{echo a-{1}}} else {{echo b-{1}}}\n  for j in range 0 3 {{echo blk-{1}-$j}}\n", i % 9, i).as_bytes());
        i += 1;
    }
    println!("fmt-demo: baking jar.gsh ({} B) + huge_fmt.gsh ({:.1} MiB)...", jar.len(), huge.len() as f64 / 1024.0 / 1024.0);

    let _ = std::fs::create_dir_all("build/tests");
    let disk = "build/tests/fmt_disk.img";
    // 64 MiB: the 10 MB source and its (larger) formatted output coexist during the temp+rename.
    std::fs::write(disk, vec![0u8; 64 * 1024 * 1024]).expect("failed to create disk");
    format_superblock(disk);
    gsfs_add_file(disk, "jar.gsh", jar);
    gsfs_add_file(disk, "med.gsh", &med);
    gsfs_add_file(disk, "huge_fmt.gsh", &huge);

    crate::shell_test::run_fmt_demo(&image_path, disk, 4);
}

/// §22 Test 13 (Phase D): fs survives its own restart. Bare-metal shell + AHCI disk; the
/// harness writes a file, KILLs fs over the control channel, and reads it back after the
/// supervisor respawns fs and the shell reacquires it by name.
/// The FORCED-WINDOW test (`osdev test peer-storm`). Kill `block-driver` on a fixed cadence over the
/// control channel while the shell drives file I/O, so `fs` spends most of the run unable to resolve
/// its peer - the state a hardware outage sits in, manufactured instead of waited for.
///
/// It exists because the hardware failure cannot be reproduced under emulation. arm32 QEMU never
/// enumerates a USB stick, so `block-driver` reports 0 sectors and `fs` issues no block I/O at all;
/// x86 respawns faster than a guest can miss. This does not reproduce the CAUSE - a forced window is
/// not evidence about the race that opens one - it reproduces the CONSEQUENCE, which is the half
/// nobody has been able to watch: what `fs` does once the peer is gone, and whether it comes back.
/// Does an ADOPTED service keep its name? (`osdev test adopt-storm`) - storms the SUPERVISOR so
/// adoption happens repeatedly on purpose, then asks whether the filesystem still works. See
/// `shell_test::run_adopt_storm` for the hypothesis and why it has never been tested.
fn run_adopt_storm_test() {
    println!("
=== adopt-storm: does an adopted service keep its name? ===");
    cmd_build_bare_metal();
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_adopt_storm.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("failed to create raw disk");
    crate::shell_test::run_adopt_storm(&image_path, persist, 4);
}

/// The bare-metal set plus `remote` and `remote-shell`, logging in over SSH (backlog/148). In no ordinary image yet.
fn cmd_build_remote() {
    let ok = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "remote", "--target", "x86_64-unknown-none"])
        .status().is_ok_and(|s| s.success());
    if !ok { eprintln!("build: remote FAILED"); std::process::exit(1); }
    cmd_build_bare_metal_with("remote-test");
}

/// `osdev test remote-shell` (backlog/148): the shell serving a caller on another machine while the local shell goes on.
/// The connection is plain TCP with no login, so `remote` is built and embedded for this test alone.
fn run_remote_shell_test() {
    println!("\n=== remote-shell: a shell for a caller on another machine ===");
    // This image holds `remote`, so its shell lists what `remote` links (`about sbom`).
    std::env::set_var("GODSPEED_REMOTE", "1");
    cmd_build_remote();
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_remote_shell.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("failed to create raw disk");
    format_superblock(persist);
    gsfs_add_file(persist, "t.txt", b"one\ntwo\nthree\n");
    gsfs_layout(persist);
    crate::shell_test::run_remote_shell(&image_path, persist, 4, &|name, bytes| gsfs_add_file(persist, name, bytes));
}

/// `osdev test bus-unanswered` (backlog/fixed/143): `hw-enumerator` cannot be asked for the first 20 s, so no driver's
/// device can be named at boot. Every one of them, the disk's included, must be started once it can.
fn run_bus_unanswered_test() {
    println!("\n=== bus-unanswered: drivers whose device nobody could name at boot ===");
    cmd_build_bare_metal_with("bus-unanswered-test");
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_bus_unanswered.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("failed to create raw disk");
    format_superblock(persist);
    gsfs_add_file(persist, "t.txt", b"the-disk-came-back");
    gsfs_layout(persist);
    crate::shell_test::run_bus_unanswered(&image_path, persist, 4);
}

/// `osdev test replace` (backlog/fixed/149): a development image, signed for with a key of this test's own, whose built-ins
/// are replaced from files. Each good file is the service's own binary with one string changed, so the serial log says
/// whose bytes are running.
fn run_replace_test() {
    println!("\n=== replace: a built-in service restarted from a file ===");
    const SEED: [u8; 32] = [7; 32];
    // Every cargo this starts inherits it; no developer's key is read.
    std::env::set_var("GODSPEED_DEVELOPMENT_KEY", godspeed_package::ManifestSignature::public_key(&SEED).to_string());
    // Before the supervisor, which `embed_order_check.py` wants newest.
    let ok = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "fault-test", "--target", "x86_64-unknown-none"])
        .status().is_ok_and(|s| s.success());
    if !ok { eprintln!("build: fault-test FAILED"); std::process::exit(1); }
    cmd_build_bare_metal();
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let elf = |name: &str| service_file::trim_elf(&std::fs::read(format!("target/x86_64-unknown-none/release/{name}")).expect("service ELF"))
        .expect("trim");
    // The same length, so nothing in the binary moves.
    let changed = |name: &str, from: &str, to: &str| {
        let mut b = elf(name);
        assert_eq!(from.len(), to.len());
        // Every copy: the compiler may keep a text that is used twice twice, and which one a command prints is its choice.
        let at: Vec<usize> = (0..=b.len() - from.len()).filter(|&i| &b[i..i + from.len()] == from.as_bytes()).collect();
        assert!(!at.is_empty(), "{name} holds no `{from}`");
        for i in at { b[i..i + to.len()].copy_from_slice(to.as_bytes()); }
        b
    };
    let pack = |seed: &[u8; 32], name: &str, image: &[u8], extra: &str| {
        let c = std::fs::read_to_string(format!("services/{name}/contracts/{name}.toml")).expect("contract") + extra;
        service_file::pack(seed, name, "0.1.0", c.as_bytes(), godspeed_package::Arch::X86_64, image)
    };
    let time = changed("time", "time: starting", "time: REPLACED");
    let good = pack(&SEED, "time", &time, "");
    let mut damaged = good.clone();
    let mid = damaged.len() / 2;
    damaged[mid] ^= 0x55;
    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_replace.img";
    std::fs::write(persist, vec![0u8; 32 * 1024 * 1024]).expect("failed to create raw disk");
    format_superblock(persist);
    gsfs_layout(persist);
    gsfs_add_file(persist, "t.txt", b"the-disk-came-back");
    gsfs_add_file(persist, "disk.gsp", &pack(&SEED, "block-driver", &changed("block-driver", "block-driver: AHCI HBA v", "BLOCK-REPLACEDAHCI HBA v"), ""));
    gsfs_add_file(persist, "shell.gsp", &pack(&SEED, "shell", &changed("shell", "usage: restart <name>", "usage: RESTART <name>"), ""));
    for (name, bytes) in [
        ("time.gsp", good),
        ("crash.gsp", pack(&SEED, "time", &elf("fault-test"), "")),
        ("other-key.gsp", pack(&[9; 32], "time", &time, "")),
        ("contract.gsp", pack(&SEED, "time", &time, "\n[placement]\ncore = 0\n")),
        ("damaged.gsp", damaged),
    ] {
        gsfs_add_file_in(persist, "users/default", name, &bytes);
    }
    crate::shell_test::run_replace(&image_path, persist, 4);
}

/// `osdev test storage-adopt` (backlog/fixed/144): a storage driver started with no USB host, whose supervisor died before
/// the host reported its disk. The next supervisor must give it the disk, and one after that must leave it alone.
fn run_fs_heldlost_test() {
    println!("\n=== fs-heldlost: a USB driver that dies holding pieces of a file ===");
    cmd_build_bare_metal();
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_fs_heldlost.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("failed to create raw disk");
    format_superblock(persist);
    gsfs_add_file(persist, "t.txt", b"the-disk-came-back");
    gsfs_layout(persist);
    crate::shell_test::run_fs_heldlost(&image_path, persist, 4);
}

/// `osdev test usb-off` (backlog/fixed/168): `hardware <device> off` and `on` on `xhci` - a stick on a root port, and a keyboard
/// and a mouse behind a hub.
fn run_usb_off_test() {
    println!("\n=== usb-off: USB devices switched off, on, and pulled out ===");
    cmd_build_bare_metal();
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_usb_off.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("failed to create raw disk");
    format_superblock(persist);
    gsfs_add_file(persist, "t.txt", b"the-disk-came-back");
    gsfs_layout(persist);
    crate::shell_test::run_usb_off(&image_path, persist, 4);
}

fn run_storage_adopt_test() {
    println!("\n=== storage-adopt: a storage driver adopted without its disk ===");
    cmd_build_bare_metal_with("report-lost-test");
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_storage_adopt.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("failed to create raw disk");
    format_superblock(persist);
    gsfs_add_file(persist, "t.txt", b"the-disk-came-back");
    gsfs_layout(persist);
    crate::shell_test::run_storage_adopt(&image_path, persist, 4);
}

fn run_peer_storm_test() {
    println!("
=== peer-storm: fs against a block-driver that keeps dying (forced window) ===");
    cmd_build_bare_metal();
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_peer_storm.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("failed to create raw disk");
    crate::shell_test::run_peer_storm(&image_path, persist, 4);
}

/// `osdev test audio` (`utilities/57_audio.md`, `docs/audio.md`): the `audio` utility, the driver behind it
/// and the sound, on the bare-metal image with QEMU's HD Audio device and a data disk formatted here, so
/// `/system/services/<driver>/settings` has somewhere to live from the first boot.
fn run_audio_test() {
    println!("
=== audio: the utility, the driver, and the sound it makes ===");
    cmd_build_bare_metal();
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_audio.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("failed to create raw disk");
    format_superblock(persist);
    // Files for `audio play`, made here so the test needs nothing from outside the repository: two it
    // must play (48 kHz stereo, 44.1 kHz mono), and two it must refuse with the reason (24-bit, 8 kHz).
    gsfs_add_file(persist, "song.wav", &wav_sine(48_000, 2, 16, 660, 2000));
    gsfs_add_file(persist, "mono.wav", &wav_sine(44_100, 1, 16, 330, 1000));
    gsfs_add_file(persist, "deep.wav", &wav_sine(48_000, 2, 24, 440, 100));
    gsfs_add_file(persist, "phone.wav", &wav_sine(8_000, 1, 16, 440, 100));
    crate::shell_test::run_audio(&image_path, persist, 4);
}

/// A WAV file holding a sine at half scale - the shape QEMU's capture is then read back for.
fn wav_sine(rate: u32, channels: u16, bits: u16, hz: u32, ms: u32) -> Vec<u8> {
    let frames = rate as u64 * ms as u64 / 1000;
    let bps = bits as u32 / 8;
    let data_len = frames as u32 * channels as u32 * bps;
    let mut v = Vec::with_capacity(44 + data_len as usize);
    v.extend_from_slice(b"RIFF");
    v.extend_from_slice(&(36 + data_len).to_le_bytes());
    v.extend_from_slice(b"WAVEfmt ");
    v.extend_from_slice(&16u32.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&channels.to_le_bytes());
    v.extend_from_slice(&rate.to_le_bytes());
    v.extend_from_slice(&(rate * channels as u32 * bps).to_le_bytes());
    v.extend_from_slice(&(channels * bits / 8).to_le_bytes());
    v.extend_from_slice(&bits.to_le_bytes());
    v.extend_from_slice(b"data");
    v.extend_from_slice(&data_len.to_le_bytes());
    for i in 0..frames {
        let s = (16_383.0 * (2.0 * std::f64::consts::PI * hz as f64 * i as f64 / rate as f64).sin()) as i32;
        for _ in 0..channels {
            match bits {
                24 => v.extend_from_slice(&(s << 8).to_le_bytes()[..3]),
                _ => v.extend_from_slice(&(s as i16).to_le_bytes()),
            }
        }
    }
    v
}

fn run_fs_restart_test() {
    println!("\n=== fs: restartable - survives its own restart (Phase D, §22 Test 13) ===");
    cmd_build_bare_metal();
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_fs_restart.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("failed to create raw disk");
    crate::shell_test::run_fs_restart(&image_path, persist, 4);
}

/// `examples/counter` survives its OWN restart (§14 restart, §15 persistence). Bare-metal shell +
/// AHCI disk + the `counter` service (counter-test build). The harness flashes the disk so `fs`
/// mounts, lets `counter` persist a couple of increments to /counter.dat, KILLs counter over the
/// control channel, and - after the supervisor respawns it - asserts the fresh instance RECOVERED a
/// non-zero count from the file (not "starting at 0"). That single assertion is the proof.
/// The five examples that nothing else ever spawned (`examples/`), each asserted to RUN.
///
/// Until this existed, `hello`, `stdlib-hello`, `cap-grant`, `e1000` and `driver-skeleton` compiled
/// on four architectures and had never been executed - including the two HELLO examples the README
/// and CLAUDE.md 17 point a newcomer at first. "Example" was doing more work as a word than the
/// repository could back.
///
/// A real disk is attached because `stdlib-hello` reads a file; the others need nothing but their log.
fn run_examples_test() {
    println!("\n=== examples: the five that nothing else ever ran (examples/) ===");
    cmd_build_examples();
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_examples.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("failed to create raw disk");
    // Formatted, so `fs` mounts and `stdlib-hello` has somewhere to write. A raw disk left `fs`
    // with nothing to serve, which the old check could not tell from success.
    format_superblock(persist);
    crate::shell_test::run_examples(&image_path, persist, 4);
}

fn run_counter_test() {
    println!("\n=== counter: stateful service survives its own restart (examples/counter, §14/§15) ===");
    cmd_build_counter();
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_counter.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("failed to create raw disk");
    crate::shell_test::run_counter(&image_path, persist, 4);
}

/// `examples/reply-server` exercised by its client `examples/asker` (the request/reply RPC pattern,
/// §8/§8.9). Boots the bare-metal set + reply-server + asker (reply-test build). No disk and no
/// control channel needed - the pair runs autonomously: asker sends reply-server a request carrying an
/// embedded reply cap, reply-server replies over it, asker checks the echo. The test asserts asker
/// logged `asker: reply = <N> (echo OK)` and reply-server logged `replied to a request`, no panic.
fn run_reply_server_test() {
    println!("\n=== reply-server: request/reply round-trip, driven by examples/asker (§8/§8.9) ===");
    cmd_build_reply();
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    crate::shell_test::run_reply_server(&image_path, 4);
}

/// `trace` against a REAL blocked chain (`utilities/46_trace.md`, mechanism A).
///
/// The multi-hop walk is the one thing a healthy machine cannot prove: with nothing blocked, the
/// chain never gets past one hop and the endpoint-to-owner resolution is never exercised. This reuses
/// the reply-test build, where `asker` sends `reply-server` a request it never answers and blocks in
/// a synchronous `Call` - a deterministically stuck chain - then reads it with `trace`.
fn run_trace_chain_test() {
    println!("
=== trace: reading a REAL blocked chain (utilities/46_trace.md mechanism A) ===");
    cmd_build_reply();
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    crate::shell_test::run_trace_chain(&image_path, 4);
}

/// Reply-side death-wake: a caller blocked awaiting a reply wakes with `ReplyDead`, it does not hang
/// (§8.6, Commandment VIII; kernel syscall 41 `Call`). Reuses the reply-test build (bare-metal set +
/// reply-server + asker) with a COM2 control channel. `asker` sends the server a request it never
/// answers (b"HANG") and blocks for the reply; the harness KILLs `reply-server` while asker is blocked
/// and asserts asker wakes with `ReplyDead` (`request_with_reply` -> None) instead of hanging - the
/// reply-side twin of §22 Test 4 (a blocked sender wakes with `EndpointDead`). No panic.
fn run_reply_dead_test() {
    println!("\n=== reply-dead: a blocked caller wakes with ReplyDead on peer death, never hangs (§8.6, VIII) ===");
    cmd_build_reply();
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    crate::shell_test::run_reply_dead(&image_path, 4);
}

/// `examples/resource-server` exercised by its client `examples/holder` - delegated resource
/// capabilities (§7.10, P2 file-as-capability). Boots the bare-metal set + resource-server + holder
/// (resource-test build). No disk and no control channel needed - the pair runs autonomously:
/// resource-server mints a resource it owns, narrows a READ-ONLY copy of the cap, and grants it to
/// holder; holder USEs it (read OK), over-reaches (write denied - non-escalation), and after the
/// owner revokes uses it again (CapRevoked). The test asserts holder logged all three receipts, no
/// panic - the three §7.3 properties that make a delegated resource cap a GENUINE capability.
fn run_resource_server_test() {
    println!("\n=== resource-server: mint a delegated resource cap, proven by examples/holder (§7.10) ===");
    cmd_build_resource();
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    crate::shell_test::run_resource_server(&image_path, 4);
}

/// Phase G: `drives check` (fsck) repairs a drifted free count. Bake a GSFS0008 disk with a
/// file, deliberately corrupt the superblock's free count (both copies, CRC re-stamped so it
/// still mounts), boot, and assert `drives check` rebuilds the correct free count from the tree
/// and the file survives.
fn run_fs_check_test() {
    println!("\n=== fs: drives check (fsck) - rebuild a drifted free count from the tree (Phase G) ===");
    cmd_build_bare_metal();
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");

    // Pre-format the disk with a couple of files (host-side), then read the CORRECT free count.
    let persist = "build/tests/persist_fs_check.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("create disk");
    format_superblock(persist);
    gsfs_add_file(persist, "alpha.txt", b"alpha-payload");
    gsfs_add_file(persist, "beta.txt", b"beta-payload");
    let mut data = std::fs::read(persist).unwrap();
    let correct_free = u64::from_le_bytes(data[64..72].try_into().unwrap());
    let total = u64::from_le_bytes(data[16..24].try_into().unwrap());

    // Drift the free count to a bogus value in BOTH superblock copies, re-stamping each CRC so
    // the filesystem still mounts (the lie is internally consistent until fsck recomputes it).
    let bogus = correct_free.wrapping_add(123_456);
    let stamp = |d: &mut [u8], off: usize| {
        d[off + 64..off + 72].copy_from_slice(&bogus.to_le_bytes());
        let crc = crc32::crc32(&d[off..off + FS_SB_CRC_OFF]);
        d[off + FS_SB_CRC_OFF..off + FS_SB_CRC_OFF + 4].copy_from_slice(&crc.to_le_bytes());
    };
    stamp(&mut data, 0);                                   // primary @ LBA 0
    stamp(&mut data, ((total - 1) as usize) * 512);        // backup @ last LBA
    std::fs::write(persist, &data).unwrap();
    println!("fs-check: drifted free count {} -> {} (both copies), correct value is {}", correct_free, bogus, correct_free);

    crate::shell_test::run_fs_check(&image_path, persist, correct_free, 4);
    crate::shell_test::run_fs_check_names(&image_path, persist, 4);
}

/// Phase M - the adversarial suite. `fs` takes client-supplied paths, offsets, sizes and names over
/// IPC and had no red-team coverage, while every other subsystem has some (§22 F1-F8, A1-A20).
///
/// **The bar is not that a hostile request succeeds or fails in some particular way. It is that
/// `fs` NEVER panics, NEVER hangs, and never serves a wrong answer as a right one** - and that
/// afterwards the filesystem is still consistent, which the run proves by ending with `drives check`
/// and a read of a file that was there before the assault started.
///
/// This boots ONE machine and drives the hostile cases through the shell, so every request travels
/// the path a real client travels. Cases the shell legitimately refuses to send (a move into a
/// directory's own subtree) are not reachable here by design; those need the protocol path
/// (`docs/gsfs-next.md` §1c).
/// Phase O - timestamps must survive a REBOOT, which no single-boot test can prove. Boots the SAME
/// disk twice: the first boot writes a file and reads its date, the second reads it again from
/// blocks that have been through a mount. Also proves the `compat` claim from the other side - a
/// file baked into a 0008 image reads `unknown` on BOTH boots and is never given an invented date.
/// Phase M §1b - a disk that is WRONG BUT CRC-VALID, which is what a hostile disk actually is.
///
/// `fs-corrupt` already covers bit-rot: flip a byte, the CRC fails, `fs` refuses loudly. That is the
/// accident case, and it is well handled. **This is the deliberate case, and it is the harder one:**
/// somebody who crafts a disk re-stamps the CRC, so every check `fs` currently performs passes and
/// the metadata is still nonsense. A record can name a first block past the end of the device, a
/// block count of 2^64, a name longer than any name may be, or a directory that contains ITSELF.
///
/// The bar is the same as the rest of the suite and it is not "the data survives" - the data is
/// already gone, somebody wrote over it. It is that **`fs` never panics, never hangs, and never
/// serves a wrong answer as a right one.** A machine that refuses a corrupt tree is working; a
/// machine that walks a crafted cycle forever, or reads a block outside the disk, is not.
/// Every `fs` suite, one command, one tally - `backlog/32`.
///
/// **This exists because two of them were RED on `main` and nobody noticed.** The storage stack is
/// the one subsystem whose failure mode is losing the user's data, it has the deepest test coverage
/// in the project, and none of it runs in any gate before a merge. The suites were run by hand when
/// somebody was working on storage, and rotted quietly in between: `fs-check` had been pinning a
/// free-block count that two later features invalidated, and `fs-corrupt` had been matching one of
/// two correct log sentences. Neither was a filesystem bug. Both were red for months.
///
/// A meta-suite does not make anything automatic, and that is the honest limit of it - the gate
/// question is still open in `backlog/32`. What it does is remove the excuse: running all fourteen
/// is now one command rather than fourteen, and a person or a workflow has a single thing to call.
///
/// **Each suite runs as a SUBPROCESS, deliberately.** They call `std::process::exit` on failure, so
/// calling them in-process would let the first failure kill the run and hide every suite after it -
/// which is the exact shape of problem this is meant to end. Isolated, one failure costs one line
/// and the rest still report.
/// Carnage §3.11: one GSFS volume carried x86-64 -> riscv64 -> x86-64.
///
/// **It builds its own x86 image first, and that is not boilerplate.** `build/os.img` is rebuilt by
/// nearly every `fs` suite with whatever fault-injection feature it needs, so inside `fs-all` this
/// one would inherit the previous suite's `fs`. It did: run straight after `fs-twoclient` it came
/// back 6/6, with riscv64 mounting a volume that was formatted but EMPTY - leg 1 had written files
/// that never reached the backing file. The script already builds the riscv64 kernel it needs for
/// exactly this reason (a board-linked kernel boots nothing on `virt`); this is the same rule
/// applied to the other machine. A suite that trusts what is lying in `build/` is a suite whose
/// result depends on what ran before it.
fn run_cross_isa_test() {
    build_blockdev_fs("", "");
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    run_python_suite("fs: one volume across two architectures (§3.11)", "cross_isa.py");
}

/// Run a suite that lives in `scripts/` rather than in this binary.
///
/// TWO SUITES DRIVE A NON-x86 MACHINE, and that is why they are Python. `cross_isa.py` boots x86-64
/// AND riscv64 over one raw image; `fs_unplug.py` needs riscv64 because QEMU's AHCI refuses
/// `device_del` ("Bus 'ahci.0' does not support hotplugging") so only a USB bus can be unplugged.
/// The riscv64 launch, its kernel build and its board-vs-QEMU load address already live in
/// `scripts/`, and re-implementing them in Rust to keep every suite in one language would be
/// duplicating the thing most likely to drift.
///
/// What matters is that `osdev test <name>` remains the ONE way to run a suite, so `fs-all` needs
/// no special case and nobody has to remember that two of them are different.
fn run_python_suite(name: &str, script: &str) {
    println!("\n=== {name} (scripts/{script}) ===");
    match std::process::Command::new("python").args([&format!("scripts/{script}")]).status() {
        Ok(st) if st.success() => {}
        Ok(_) => std::process::exit(1),
        Err(e) => {
            eprintln!("osdev: cannot run scripts/{script} ({e}). A suite that cannot run is not a suite that passed.");
            std::process::exit(1);
        }
    }
}

fn run_fs_all_tests() {
    // Ordered cheapest-first so a broken build or a broken mount is reported in a minute rather than
    // at the end of a long run.
    const SUITES: &[&str] = &[
        "fs-restart", "fs-check", "fs-scrub", "fs-corrupt", "fs-compat",
        "fs-journal", "fs-djournal", "fs-ioretry", "fs-frag", "fs-large",
        "file-cap", "fs-fuzz", "fs-hostile", "fs-time",
        // LAST, and by far the longest: `fs-tear` boots QEMU once per tear point, 75 of them plus a
        // recording boot per operation and a negative control. It roughly doubles this run. It is in
        // the list anyway, because a suite that exists outside "every fs suite" is precisely the rot
        // `backlog/32` is about - the two suites that sat RED on `main` did so because nothing swept
        // them. Cheapest-first ordering means a broken build still reports in a minute.
        // The DIFFERENTIAL gate. Cheap (one boot, ~200 shell round trips) and it attacks something
        // no other suite here can: every one of them tests GSFS against assertions written about
        // GSFS, so a wrong BELIEF passes all of them. A fixed seed, so a green result means the same
        // thing every run - explore with `fs-model:<seed>:<ops>`.
        "fs-model",
        // Proves the CONTENT detector can fire at all, and that it sees something the structural
        // checks truthfully do not. One boot.
        "fs-tear-detect",
        "fs-tear",
        // The same sweep, with every file's space marked the way a large one's is (backlog/226).
        "fs-tear-large",
        "fs-full",
        // The two power-cut suites. `fs-window` aims at ONE known window and proves recovery runs;
        // `fs-churn` cuts at a moment nobody chose and checks the permitted-outcome table holds
        // whatever the cut hit. A proof and a search - they answer different questions.
        "fs-window",
        "fs-churn",
        // §3.7. The other two attack the DEVICE (a power cut, an I/O error); this one attacks the
        // COMPLETION STREAM - duplicate, missing and out-of-order replies - which is the failure
        // `backlog/fixed/31` recorded one layer up and which no suite reached until now.
        "fs-blockchaos",
        // ...and the driver dying mid-request, which is a different recovery path: `SendFailed`
        // plus a reacquire, rather than a wrong answer that has to be detected.
        "fs-blockdeath",
        // §3.5. Not a device fault at all - a DESTRUCTIVE op whose reply is lost, and what the
        // client does next. It found a real gap and the fix is in the shell, not the filesystem.
        "fs-dupop",
        // §3.5, the same fault on the OTHER side of the commit: the request is discarded BEFORE it
        // runs, so the move never happened. Indistinguishable from `fs-dupop` at the client, which
        // is why both exist - one proves the conservative answer is necessary, this one proves it
        // stays honest when nothing happened, and that an abandoned request leaves no partial state.
        "fs-lostreq",
        // One directory read fails and the next works: the write must be refused, not make a second
        // entry of the same name (backlog/fixed/75).
        "fs-lostlookup",
        // A USB driver answers a piece of a file while it still holds it, and dies (backlog/fixed/159).
        "fs-heldlost",
        // §3.5, the third bullet: TWO REAL CLIENTS on one directory. `recorder` writes a capture
        // through `fs` on its own schedule while the shell churns a path beside it, so the
        // contention is on a shared directory block rather than simulated. Pins the guarantee
        // written down in `docs/persistence.md` 6.18.
        "fs-twoclient",
        "fs-metafull",
        "fs-reuse",
        "fs-rtear",
        // Job control. It lives in this sweep rather than beside the shell suites because it
        // is disk-backed - it copies 5.2 MiB, deletes a subtree, and its real assertions are
        // filesystem ones: fsck finds nothing to repair after a copy, after a CANCELLED copy,
        // and after a detached recursive delete. A suite that sits outside "every fs suite" is
        // precisely the rot `backlog/32` is about.
        "jobs",
        // §3.7 and §3.11, and the two that are NOT x86: both drive riscv64, so both live in
        // `scripts/`. Last because each builds a second kernel before it boots anything.
        "fs-unplug",
        "cross-isa",
        // §3.3. The only suite that cuts a drive which had NOT yet committed what it acknowledged.
        "fs-cache",
        "fs-lyingflush",
    ];
    println!("\n=== fs: EVERY storage suite, one tally (backlog/32) ===");
    println!("fs-all: {} suites, each in its own process\n", SUITES.len());
    run_each("fs-all", "fs_all_", SUITES);
    println!("fs-all: the storage stack is green");
}

/// Run each suite in its own process, one at a time, and tally them. The checks run once, here: a suite is told which files
/// they passed on, and runs them itself if one has changed since. `osdev test fs-all` ran them 35 times over.
fn run_each(who: &str, log_prefix: &str, suites: &[&str]) {
    commandment_check();
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => { eprintln!("{who}: cannot find my own binary: {e}"); std::process::exit(1); }
    };
    let _ = std::fs::create_dir_all("build/tests");
    let passed_on = tree_digest();
    let started = std::time::Instant::now();
    let mut failed: Vec<&str> = Vec::new();

    for (i, name) in suites.iter().enumerate() {
        print!("{who}: [{:>2}/{}] {:<12} ", i + 1, suites.len(), name);
        use std::io::Write as _;
        let _ = std::io::stdout().flush();
        let t0 = std::time::Instant::now();
        let log = format!("build/tests/{log_prefix}{name}.log");
        let mut run = std::process::Command::new(&exe);
        run.args(["test", name]);
        if let Some(d) = &passed_on { run.env(PASSED_ON, d); }
        let out = run.output();
        let secs = t0.elapsed().as_secs();
        match out {
            Ok(o) => {
                // The full output goes to a file either way: a PASS nobody reads still carries the
                // numbers somebody will want when the next one fails.
                let mut text = String::from_utf8_lossy(&o.stdout).into_owned();
                text.push_str(&String::from_utf8_lossy(&o.stderr));
                let _ = std::fs::write(&log, &text);
                // Report the suite's OWN tally where it has one, rather than just "ok" - the number
                // is what tells you a suite silently stopped asserting.
                let tally = text.lines().rev()
                    .find(|l| l.contains(" passed, ") || l.contains(" passed "))
                    .map(|l| l.trim().to_string())
                    .unwrap_or_default();
                if o.status.success() {
                    println!("PASS  {:>3}s   {}", secs, tally);
                } else {
                    println!("FAIL  {:>3}s   {}  -> {}", secs, tally, log);
                    failed.push(name);
                }
            }
            Err(e) => { println!("FAIL  {:>3}s   could not run: {e}", secs); failed.push(name); }
        }
    }

    let mins = started.elapsed().as_secs() / 60;
    println!("\n{who}: {} of {} suites passed in ~{} min",
             suites.len() - failed.len(), suites.len(), mins);
    if !failed.is_empty() {
        println!("{who}: FAILED - {}", failed.join(", "));
        println!("{who}: each failing suite's full output is in build/tests/{log_prefix}<name>.log");
        std::process::exit(1);
    }
}

fn run_fs_hostile_test() {
    println!("\n=== fs: a CRC-VALID but hostile disk - crafted metadata, not bit-rot (Phase M 1b) ===");
    cmd_build_bare_metal();
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");

    // Find a named record in the root block and hand it to `edit`, then RE-STAMP the CRC so the
    // block still validates. That re-stamp is the whole point: without it this would just be
    // `fs-corrupt` again.
    let craft = |path: &str, name: &[u8], edit: &dyn Fn(&mut [u8])| {
        let mut d = std::fs::read(path).unwrap();
        let root = u64::from_le_bytes(d[48..56].try_into().unwrap()) as usize;
        let base = root * 512;
        let mut found = false;
        for slot in 0..FS_RECS_PER_BLOCK {
            let r = base + slot * 64;
            let nl = d[r + 1] as usize;
            if d[r] != 0 && nl <= 38 && &d[r + 2..r + 2 + nl] == name {
                edit(&mut d[r..r + 64]);
                found = true;
                break;
            }
        }
        assert!(found, "could not find the record to craft");
        let mut blk = [0u8; 512];
        blk.copy_from_slice(&d[base..base + 512]);
        fs_dir_stamp_crc(&mut blk);
        d[base..base + 512].copy_from_slice(&blk);
        std::fs::write(path, &d).unwrap();
    };

    let mut pass = 0usize;
    let mut fail = 0usize;

    // Each case gets its OWN disk, because the point is what `fs` does with one crafted record - not
    // what it does with four at once, where the first refusal would mask the rest.
    let cases: &[(&str, &dyn Fn(&mut [u8]), &str)] = &[
        ("first_block past the end of the device",
         &|r: &mut [u8]| r[48..56].copy_from_slice(&0xFFFF_FFFFu64.to_le_bytes()),
         "reading it must be refused, not attempted"),
        ("block_count of 2^64 - 1",
         &|r: &mut [u8]| r[56..64].copy_from_slice(&u64::MAX.to_le_bytes()),
         "no loop may be bounded by this number"),
        ("size larger than the whole disk",
         &|r: &mut [u8]| r[40..48].copy_from_slice(&(1u64 << 40).to_le_bytes()),
         "a read must not trust it"),
        ("an itype no build defines",
         &|r: &mut [u8]| r[0] = 0x5A,
         "an unknown kind is neither a file nor a directory"),
        ("name_len claiming 255 in a 38-byte field",
         &|r: &mut [u8]| r[1] = 0xFF,
         "the name must not be read past its field"),
    ];

    for (what, edit, why) in cases {
        let disk = format!("build/tests/persist_fs_hostile_{}.img",
                           what.split_whitespace().next().unwrap_or("x"));
        std::fs::write(&disk, vec![0u8; 16 * 1024 * 1024]).expect("create disk");
        format_superblock(&disk);
        gsfs_add_file(&disk, "victim.txt", b"the record naming this file is about to be crafted");
        gsfs_add_file(&disk, "bystander.txt", b"this file is untouched and must still be readable");
        craft(&disk, b"victim.txt", *edit);
        println!("\nfs-hostile: {what} - {why}");
        let (ok, note) = crate::shell_test::run_fs_hostile_case(&image_path, &disk, what, 4);
        if ok { println!("fs-hostile: PASS - {what}: {note}"); pass += 1; }
        else   { println!("fs-hostile: FAIL - {what}: {note}"); fail += 1; }
    }

    // A DIRECTORY THAT CONTAINS ITSELF. Crafted separately because it needs a directory rather than
    // a file: the record for `loop` is pointed at the ROOT's own first block, so walking into it
    // arrives back where it started. `MAX_TREE_DEPTH` is what must stop this, and a tree walk that
    // trusted the disk instead would run until something else broke.
    {
        let disk = "build/tests/persist_fs_hostile_cycle.img";
        std::fs::write(disk, vec![0u8; 16 * 1024 * 1024]).expect("create disk");
        format_superblock(disk);
        gsfs_add_file(disk, "bystander.txt", b"this file is untouched and must still be readable");
        let mut d = std::fs::read(disk).unwrap();
        let root = u64::from_le_bytes(d[48..56].try_into().unwrap());
        let base = root as usize * 512;
        // Take the first free slot and make it a directory pointing at the root itself.
        for slot in 0..FS_RECS_PER_BLOCK {
            let r = base + slot * 64;
            if d[r] == 0 {
                d[r] = 2;                                   // ITYPE_DIR
                d[r + 1] = 4;
                d[r + 2..r + 6].copy_from_slice(b"loop");
                d[r + 40..r + 48].copy_from_slice(&0u64.to_le_bytes());
                d[r + 48..r + 56].copy_from_slice(&root.to_le_bytes());   // <- itself
                d[r + 56..r + 64].copy_from_slice(&1u64.to_le_bytes());
                break;
            }
        }
        let mut blk = [0u8; 512];
        blk.copy_from_slice(&d[base..base + 512]);
        fs_dir_stamp_crc(&mut blk);
        d[base..base + 512].copy_from_slice(&blk);
        std::fs::write(disk, &d).unwrap();
        println!("\nfs-hostile: a directory that CONTAINS ITSELF - the walk must be bounded");
        let (ok, note) = crate::shell_test::run_fs_hostile_case(&image_path, disk, "self-referential directory", 4);
        if ok { println!("fs-hostile: PASS - self-referential directory: {note}"); pass += 1; }
        else   { println!("fs-hostile: FAIL - self-referential directory: {note}"); fail += 1; }
    }

    println!("\nfs-hostile: {pass} passed, {fail} failed");
    if fail > 0 { std::process::exit(1); }
}

fn run_fs_time_test() {
    println!("
=== fs: timestamps survive a reboot, and a 0008 file is never given a date (Phase O) ===");
    cmd_build_bare_metal();
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");

    let persist = "build/tests/persist_fs_time.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("create disk");
    format_superblock(persist);
    // Baked host-side, so it carries no time at all - the 0008 case, which must stay `unknown`.
    gsfs_add_file(persist, "canary.txt", b"a file that predates timestamps");

    crate::shell_test::run_fs_time(&image_path, persist, 4);
}

fn run_fs_nested_test() {
    println!("\n=== fs: INTERRUPT THE RECOVERY ITSELF - is it restartable? (carnage 3.8) ===");
    // TWO images, because the two pauses must never fire in one boot. The `crash-window` build holds
    // the COMMIT window open (boots 1 and 3); the `crash-window-replay` build holds a REPLAY open
    // (boot 2). A single build carrying both would pause twice and the test could not tell which
    // window it had cut.
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    let limine_dir = std::path::Path::new("tools/limine");
    let _ = std::fs::create_dir_all("build/tests");

    build_blockdev_fs("selftest,crash-window", "");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let window_img = disk_image::create_at(kernel_elf, limine_dir, std::path::Path::new("build/os-cw.img"));
    disk_image::install_bootloader(limine_dir, &window_img);

    build_blockdev_fs("selftest,crash-window-replay", "");
    let replay_img = disk_image::create_at(kernel_elf, limine_dir, std::path::Path::new("build/os-cwr.img"));
    disk_image::install_bootloader(limine_dir, &replay_img);

    let persist = "build/tests/persist_fs_nested.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("create disk");
    format_superblock(persist);
    gsfs_add_file(persist, "canary.txt", b"untouched-by-any-of-this");

    crate::shell_test::run_fs_nested(&window_img, &replay_img, persist, 4);
}

/// `osdev test fs-model[:seed[:ops]]` - the independent-oracle gate (carnage §3.2).
fn run_fs_model_test(suite: &str) {
    println!("\n=== fs: DIFFERENTIAL - GSFS against a model that knows nothing about it ===");
    // A SHIPPING BUILD, no test feature. The model compares what a user would see, so anything that
    // changed `fs` for the benefit of the test would be comparing against the wrong thing.
    build_blockdev_fs("selftest", "");
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");

    let persist = "build/tests/persist_fs_model.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("create disk");
    format_superblock(persist);

    // A FIXED DEFAULT SEED, not a random one. A suite that picks a new sequence every run is a
    // suite whose green result means something different each time and whose red result may not
    // reproduce - the opposite of what a gate is for. Pass a seed to explore; the default is what
    // CI and `fs-all` run, and a failure found by exploring becomes a second fixed entry here.
    // `osdev test fs-model:<seed>:<ops>` - both optional.
    let extra: Vec<&str> = suite.split(":").skip(1).collect();
    let seed = extra.first().and_then(|a| a.parse::<u64>().ok()).unwrap_or(0x5EED_0001);
    let ops = extra.get(1).and_then(|a| a.parse::<usize>().ok()).unwrap_or(120);

    crate::shell_test::run_fs_model(&image_path, persist, 4, seed, ops);
}

/// `osdev test fs-tear-detect` - prove the CONTENT detector fires (carnage 3.9 / 5).
fn run_fs_tear_detect_test() {
    println!("
=== fs: TEAR then DETECT - a file whose blocks are perfect and whose content lies ===");
    build_blockdev_fs("selftest", "");
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_fs_tear_detect.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("create disk");
    format_superblock(persist);
    crate::shell_test::run_fs_tear_detect(&image_path, persist, 4);
}

fn run_fs_churn_test() {
    println!("\n=== fs: CHURN then CUT - a power cut at a moment nobody chose ===");
    // NO test feature on `fs`. `churn` is an ordinary shell command on a shipping build, and that is
    // the point of it: a fault that only appears in a build nobody ships is a fault about that build.
    build_blockdev_fs("selftest", "");
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");

    let persist = "build/tests/persist_fs_churn.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("create disk");
    format_superblock(persist);
    gsfs_add_file(persist, "canary.txt", b"untouched-by-any-of-this");

    crate::shell_test::run_fs_churn(&image_path, persist, 4);
}

fn run_fs_window_test() {
    println!("\n=== fs: the CRASH WINDOW - kill inside it, and the journal must recover ===");
    // The `crash-window` build holds the commit-to-checkpoint window open for ten seconds when a
    // path begins `/cutme`. It exists so an operator with a power cable can aim at a window that is
    // normally sub-millisecond - three real cuts on a Dell Wyse produced three clean mounts and not
    // one recovery. This proves the mechanism works before anybody carries it to a board.
    build_blockdev_fs("selftest,crash-window", "");
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");

    let persist = "build/tests/persist_fs_window.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("create disk");
    format_superblock(persist);
    gsfs_add_file(persist, "canary.txt", b"untouched-by-any-of-this");

    crate::shell_test::run_fs_window(&image_path, persist, 4);
}

fn run_fs_full_test() {
    println!("\n=== fs: EXHAUSTION - what a refused allocation leaves behind (carnage 3.4) ===");
    build_blockdev_fs("selftest", "");
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");

    let persist = "build/tests/persist_fs_full.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("create disk");
    format_superblock(persist);
    // The canary goes in FIRST, so it sits low in the data region and the big files are allocated
    // around it. A file written after everything else would be a weaker control: what is being asked
    // is whether a failure reaches a bystander, and a bystander in the middle is a better test.
    gsfs_add_file(persist, "canary.txt", b"do-not-disturb");
    // Three large files take the volume to the edge. 16 MiB is 32768 blocks; ~138 are the superblock,
    // bitmap, journal and root, so about 32630 remain. Three files of 10,600 blocks each leave a few
    // hundred blocks free - enough that the volume is healthy and mountable, too few for another file.
    let filler = vec![0xA5u8; 10_600 * 508];
    for name in ["fill1.bin", "fill2.bin", "fill3.bin"] {
        gsfs_add_file(persist, name, &filler);
    }

    crate::shell_test::run_fs_full(&image_path, persist, 4);
}

fn run_fs_tear_test(also: &str) {
    println!("\n=== fs: TORN WRITES - every prefix of one operation's writes, booted (carnage 3.1){} ===", also.replace(',', ", "));
    // TWO IMAGES, and the reason is that one of them was corrupting its own measurement.
    //
    // `write-tap` logs every sector written - eight lines of serial per sector - which is exactly
    // what the RECORDING boot needs and pure noise during the REPLAYS. It is not harmless noise:
    // under that load the kernel splices one log line into another (a known defect), so a
    // `drives check` verdict came back with a `btap` line spliced INTO the middle of it and the
    // oracle's phrase match failed. Three tear points were reported as filesystem defects when the
    // filesystem was correct and the instrument had mangled its own evidence.
    //
    // `services/fs` states the principle this broke, about its own metrics: "an observer that
    // changes the thing it observes is not an observer".
    //
    // So: a TAPPED image to record with, and a PLAIN one to replay on. The replays are faster for
    // it too, which is most of the suite's wall clock.
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    let limine_dir = std::path::Path::new("tools/limine");
    let _ = std::fs::create_dir_all("build/tests");

    build_blockdev_fs(&format!("selftest{also}"), "write-tap");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let tapped = disk_image::create_at(kernel_elf, limine_dir, std::path::Path::new("build/os-tapped.img"));
    disk_image::install_bootloader(limine_dir, &tapped);

    build_blockdev_fs(&format!("selftest{also}"), "");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);

    let persist = "build/tests/persist_fs_tear.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("create disk");
    format_superblock(persist);
    // The file the operation overwrites. Baked host-side so its OLD content is known exactly, which
    // is what makes "wholly old or wholly new" a decidable question rather than a judgement.
    gsfs_add_file(persist, "tear.txt", b"ORIGINAL");

    crate::shell_test::run_fs_tear(&tapped, &image_path, persist, 4);
}

fn run_fs_rtear_test() {
    println!("\n=== fs: CRASHING DURING RECOVERY - cut the replay itself (carnage 3.8)"); println!("=== (was: TORN WRITES - every prefix of one operation's writes, booted (carnage 3.1) ===");
    // TWO IMAGES, and the reason is that one of them was corrupting its own measurement.
    //
    // `write-tap` logs every sector written - eight lines of serial per sector - which is exactly
    // what the RECORDING boot needs and pure noise during the REPLAYS. It is not harmless noise:
    // under that load the kernel splices one log line into another (a known defect), so a
    // `drives check` verdict came back with a `btap` line spliced INTO the middle of it and the
    // oracle's phrase match failed. Three tear points were reported as filesystem defects when the
    // filesystem was correct and the instrument had mangled its own evidence.
    //
    // `services/fs` states the principle this broke, about its own metrics: "an observer that
    // changes the thing it observes is not an observer".
    //
    // So: a TAPPED image to record with, and a PLAIN one to replay on. The replays are faster for
    // it too, which is most of the suite's wall clock.
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    let limine_dir = std::path::Path::new("tools/limine");
    let _ = std::fs::create_dir_all("build/tests");

    build_blockdev_fs("selftest", "write-tap");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let tapped = disk_image::create_at(kernel_elf, limine_dir, std::path::Path::new("build/os-tapped.img"));
    disk_image::install_bootloader(limine_dir, &tapped);

    build_blockdev_fs("selftest", "");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);

    let persist = "build/tests/persist_fs_rtear.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("create disk");
    format_superblock(persist);
    // The file the operation overwrites. Baked host-side so its OLD content is known exactly, which
    // is what makes "wholly old or wholly new" a decidable question rather than a judgement.
    gsfs_add_file(persist, "tear.txt", b"ORIGINAL");

    crate::shell_test::run_fs_rtear(&tapped, &image_path, persist, 4);
}

fn run_fs_fuzz_test() {
    println!("
=== fs: adversarial - hostile paths, names, and limits (Phase M) ===");
    cmd_build_bare_metal();
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");

    let persist = "build/tests/persist_fs_fuzz.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("create disk");
    format_superblock(persist);
    // A CANARY that predates the assault. Every hostile case runs after this, and the run ends by
    // reading it back: if the filesystem were damaged along the way, this is what notices.
    gsfs_add_file(persist, "canary.txt", b"canary-must-survive-every-hostile-request");
    // A HOSTILE FILENAME, baked host-side because the shell's line editor accepts only printable
    // ASCII (`main.rs` input loop) so this cannot be typed. That is exactly the threat: the name
    // arrives on a disk somebody else prepared. `ESC [ 2J` is "clear the screen" - if `dir` prints a
    // name unfiltered, listing a directory lets the DISK drive the terminal, and a file can hide
    // itself (or anything after it) from the listing that is supposed to reveal it.
    gsfs_add_file(persist, "a[2Jb.txt", b"a filename must not be able to drive the terminal");

    crate::shell_test::run_fs_fuzz(&image_path, persist, 4);
}

/// Phase K: `drives scrub` (read-only integrity sweep). Bake a clean file and a file with a
/// CORRUPTED data block (a flipped payload byte), boot, and `drives scrub`: it must report the
/// bad block (`1 bad`) without panicking, leave the disk UNCHANGED (a second scrub still reports
/// `1 bad` - read-only, no repair), and the clean file must still read back. Proves a routine,
/// non-destructive integrity sweep that detects bit-rot.
fn run_fs_scrub_test() {
    println!("\n=== fs: drives scrub (read-only integrity sweep) - detect bit-rot, change nothing (Phase K) ===");
    cmd_build_bare_metal();
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");

    let persist = "build/tests/persist_fs_scrub.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("create disk");
    format_superblock(persist);
    gsfs_add_file(persist, "good.txt", b"good-payload-survives-the-scrub");
    gsfs_add_file(persist, "bad.txt", b"this payload will be corrupted host-side to fail its data CRC");

    // Flip a payload byte in bad.txt's first data block (not the CRC @508) → its data CRC fails.
    let mut d = std::fs::read(persist).unwrap();
    let root = u64::from_le_bytes(d[48..56].try_into().unwrap()) as usize;
    let rd = root * 512;
    let mut bad_block = 0usize;
    for slot in 0..7 {
        let r = rd + slot * 64;
        if d[r] == 1 && &d[r + 2..r + 2 + d[r + 1] as usize] == b"bad.txt" {
            bad_block = u64::from_le_bytes(d[r + 48..r + 56].try_into().unwrap()) as usize;
            break;
        }
    }
    assert!(bad_block != 0, "could not locate bad.txt data block");
    d[bad_block * 512] ^= 0xFF;
    std::fs::write(persist, &d).unwrap();
    println!("fs-scrub: corrupted bad.txt's data block at LBA {} (good.txt left intact)", bad_block);

    crate::shell_test::run_fs_scrub(&image_path, persist, 4);
}

/// §22 Test 14 - file-as-capability (P2). Boot bare-metal + an AHCI disk, create a file, then run
/// the shell's `fcap` command, which opens the file as a real kernel capability and exercises every
/// property the model promises: read/write THROUGH the cap, non-escalation (a READ-only cap cannot
/// write - at both the kernel and fs layers), a forged handle rejected, and revocation on close.
fn run_fs_filecap_test() {
    println!("\n=== fs: file-as-capability - open→read/write via cap, non-escalation, revoke (§22 Test 14) ===");
    cmd_build_bare_metal();
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");

    let persist = "build/tests/persist_fs_filecap.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("create disk");
    format_superblock(persist);

    crate::shell_test::run_fs_filecap(&image_path, persist, 4);
}

/// Set an UNKNOWN feature bit in a superblock mask and re-stamp the CRC on BOTH copies, so the
/// disk still passes `sb_valid` but carries a feature this build doesn't recognise.
fn set_unknown_feature(path: &str, mask_off: usize, bit: u32) {
    let mut d = std::fs::read(path).unwrap();
    let total = u64::from_le_bytes(d[16..24].try_into().unwrap()) as usize;
    for off in [0usize, (total - 1) * 512] {
        let cur = u32::from_le_bytes(d[off + mask_off..off + mask_off + 4].try_into().unwrap());
        d[off + mask_off..off + mask_off + 4].copy_from_slice(&(cur | bit).to_le_bytes());
        let crc = crc32::crc32(&d[off..off + FS_SB_CRC_OFF]);
        d[off + FS_SB_CRC_OFF..off + FS_SB_CRC_OFF + 4].copy_from_slice(&crc.to_le_bytes());
    }
    std::fs::write(path, &d).unwrap();
}

/// Phase L: GSFS0008 feature-flag compatibility policy. Bake three otherwise-identical disks
/// (each with a `/baked.txt`), then set an UNKNOWN bit in a different feature mask on each (CRC
/// re-stamped so they still validate), and boot each: an unknown `incompat` bit must REFUSE the
/// mount, an unknown `ro_compat` bit must mount READ-ONLY, an unknown `compat` bit must mount
/// normally. This is the mechanism that lets the format evolve past 0008 without reformatting.
fn run_fs_compat_test() {
    println!("\n=== fs: GSFS0008 feature flags - compat / ro_compat / incompat mount policy (Phase L) ===");
    cmd_build_bare_metal();
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");

    const UNKNOWN_BIT: u32 = 0x8000_0000; // bit 31 - defined in no KNOWN_* set
    let mk = |name: &str, mask_off: usize| -> String {
        let p = format!("build/tests/persist_fs_compat_{name}.img");
        std::fs::write(&p, vec![0u8; 16 * 1024 * 1024]).expect("create disk");
        format_superblock(&p);
        gsfs_add_file(&p, "baked.txt", b"baked-payload-survives");
        set_unknown_feature(&p, mask_off, UNKNOWN_BIT);
        p
    };
    let d_incompat = mk("incompat", FS_FEAT_INCOMPAT_OFF);
    let d_ro       = mk("ro",       FS_FEAT_RO_COMPAT_OFF);
    let d_compat   = mk("compat",   FS_FEAT_COMPAT_OFF);

    crate::shell_test::run_fs_compat(&image_path, &d_incompat, &d_ro, &d_compat, 4);
}

/// Phase H: block I/O retry. Build block-driver with `io-error-test` (forces the first couple
/// of read/write commands to fail), boot, and assert the driver RETRIES + RECOVERS the
/// transient error (the boot self-test read still succeeds) - and that normal operation is
/// unaffected (fs mounts + round-trips). QEMU never fails a real disk read, so the fault must
/// be injected.
/// Carnage §3.3: a power cut against a drive with a VOLATILE WRITE CACHE.
fn run_fs_cache_test() {
    println!("\n=== fs: power cut with a VOLATILE WRITE CACHE - acknowledged is not durable (§3.3) ===");
    build_blockdev_fs("", "volatile-cache-test");
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_fs_cache.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("create disk");
    format_superblock(persist);
    crate::shell_test::run_fs_cache(&image_path, persist, 4, false);
}

/// Carnage §3.3: the drive that ACCEPTS the barrier and commits nothing.
///
/// `CLAUDE.md` §6.1 withholds the recovery guarantee for exactly this medium, so this suite asserts
/// what still holds rather than what does not: damage is DETECTED and named, never silently
/// believed, and no live block is marked free.
fn run_fs_lyingflush_test() {
    println!("\n=== fs: the drive that ACCEPTS the barrier and does nothing (§3.3, §6.1) ===");
    build_blockdev_fs("", "lying-flush-test");
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_fs_lyingflush.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("create disk");
    format_superblock(persist);
    crate::shell_test::run_fs_cache(&image_path, persist, 4, true);
}

/// Carnage §3.4: exhaustion reached through DIRECTORY GROWTH rather than one large file.
fn run_fs_reuse_test() {
    println!("\n=== fs: a file capability across an `fs` RESTART (stale-handle / block reuse) ===");
    build_blockdev_fs("selftest", "");
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_fs_reuse.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("create disk");
    format_superblock(persist);
    gsfs_add_file(persist, "canary.txt", b"do-not-disturb");
    crate::shell_test::run_fs_reuse(&image_path, persist, 4);
}

/// `osdev test godspeed`: the package manager against a real disk and the network
/// (`utilities/61_godspeed.md`). The registry part reaches the real registry through SLIRP, so it needs this
/// machine online; offline, those checks are reported as skipped rather than passed.
fn run_godspeed_test() {
    println!("
=== godspeed: settings on a real disk, and the registry over verified TLS ===");
    build_blockdev_fs("selftest", "");
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_godspeed.img";
    // BLANK: no filesystem until the suite's `drives flash`, so it sees what a machine never flashed says first.
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("create disk");
    crate::shell_test::run_godspeed(&image_path, persist, 2);
}

/// `osdev test deps`: a package that requires another (`docs/developer-services-design.md` 16), from two unpublished
/// package files signed by the fixtures' test key.
fn run_deps_test() {
    println!("\n=== deps: a package that needs another ===");
    build_blockdev_fs("selftest", "");
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_deps.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("create disk");
    format_superblock(persist);
    for f in ["dep-store-0.1.0.gsp", "dep-user-0.1.0.gsp"] {
        let path = format!("osdev/fixtures/{f}");
        let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
        gsfs_add_file(persist, f, &bytes);
    }
    gsfs_layout(persist);
    crate::shell_test::run_deps(&image_path, persist, 2);
}

/// `osdev test kinds`: one package of every kind a developer makes - service, utility, app and driver - each made by
/// `godspeed new` and `godspeed package --local`, installed from its file and seen doing its job. The four files are
/// fixtures (`osdev/fixtures/README.md`); the driver drives QEMU's `edu`, which this suite adds.
fn run_kinds_test() {
    println!("
=== kinds: a service, a utility, an app and a driver, as the CLI makes them ===");
    build_blockdev_fs("selftest", "");
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_kinds.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("create disk");
    format_superblock(persist);
    for k in crate::shell_test::KINDS {
        let f = format!("kind-{k}-0.1.0.gsp");
        let path = format!("osdev/fixtures/{f}");
        let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
        gsfs_add_file(persist, &f, &bytes);
    }
    gsfs_layout(persist);
    // Not in the root, which has no room for a sixth.
    gsfs_add_file_in(persist, "users/default", "kind-keeps-0.1.0.gsp",
                     &std::fs::read("osdev/fixtures/kind-keeps-0.1.0.gsp").expect("osdev/fixtures/kind-keeps-0.1.0.gsp"));
    gsfs_add_file_in(persist, "users/default", "kind-absent-0.1.0.gsp",
                     &std::fs::read("osdev/fixtures/kind-absent-0.1.0.gsp").expect("osdev/fixtures/kind-absent-0.1.0.gsp"));
    crate::shell_test::run_kinds(&image_path, persist, 2);
}

/// `osdev test cores`: ONE CORE OR MANY, THE SAME SYSTEM (backlog/fixed/128, CLAUDE.md 11.3). The daily image boots at
/// `-smp 1`, `4` and `16`, `status` is typed at each prompt, and the test fails unless every boot reached its prompt,
/// every boot runs the same set of services, and no boot refused a spawn for its core (`PlacementInvalid`). Sixteen is
/// more cores than any board this runs on and more than any contract can name (0-15).
fn run_cores_test() {
    println!("
=== cores: one core or many, the same system ===");
    commandment_check();
    cmd_build_bare_metal();
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");

    // The service names a `status` table lists: its second column, from the header to the next prompt.
    fn services(log: &str) -> std::collections::BTreeSet<String> {
        let mut out = std::collections::BTreeSet::new();
        let Some(at) = log.rfind("slot  name") else { return out };
        for line in log[at..].lines().skip(1) {
            if line.contains("gsh>") { break; }
            let mut cols = line.split_whitespace();
            if let (Some(slot), Some(name)) = (cols.next(), cols.next()) {
                if slot.parse::<u32>().is_ok() { out.insert(name.to_string()); }
            }
        }
        out
    }

    let mut failures = Vec::new();
    let mut shapes: Vec<(u32, std::collections::BTreeSet<String>)> = Vec::new();
    for smp in [1u32, 4, 16] {
        let typed = qemu::run_shell_scripted(&image_path, smp, &["status".to_string()], 240);
        let log = String::from_utf8_lossy(&std::fs::read("build/shell_serial.log").unwrap_or_default()).into_owned();
        let _ = std::fs::write(format!("build/tests/cores_smp{smp}.log"), &log);
        if !typed { failures.push(format!("-smp {smp}: no prompt, or no answer to `status`")); continue; }
        let want = format!("smp: {} core{} ready", smp, if smp == 1 { "" } else { "s" });
        if !log.contains(&want) { failures.push(format!("-smp {smp}: the kernel did not say `{want}`")); }
        if log.contains("PlacementInvalid") { failures.push(format!("-smp {smp}: a spawn was refused for its core")); }
        let set = services(&log);
        if set.is_empty() { failures.push(format!("-smp {smp}: `status` listed no services")); }
        println!("cores: -smp {smp}: {} service(s): {}", set.len(), set.iter().cloned().collect::<Vec<_>>().join(" "));
        shapes.push((smp, set));
    }
    if let Some((base_smp, base)) = shapes.first().cloned() {
        for (smp, set) in &shapes[1..] {
            let missing: Vec<_> = base.difference(set).cloned().collect();
            let extra: Vec<_> = set.difference(&base).cloned().collect();
            if !missing.is_empty() || !extra.is_empty() {
                failures.push(format!("-smp {smp} runs a different system from -smp {base_smp}: missing {:?}, extra {:?}", missing, extra));
            }
        }
    }
    if failures.is_empty() {
        println!("cores: PASS - the same {} service(s) on 1, 4 and 16 cores, none refused for its core",
            shapes.first().map_or(0, |s| s.1.len()));
    } else {
        for f in &failures { eprintln!("cores: FAIL - {f}"); }
        std::process::exit(1);
    }
}

/// `osdev test driver-packages`: a driver package that takes a device over from a GodspeedOS driver (`kind-nic`), one
/// that drives a USB device through `xhci` (`kind-usb`), two through `ehci` at once (`kind-stick`, `kind-uas`), and the RTL8168 card's
/// package refusing QEMU's e1000 (`kind-rtl`), and a package that asks for the system-only `pci_cfg` refused at install
/// (`kind-cfg`) (`shell_test::run_driver_packages`). Five fixtures, on a disk of their own.
fn run_driver_packages_test() {
    println!("
=== driver-packages: a device taken over, and a USB device through its host ===");
    build_blockdev_fs("selftest", "");
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_driver_packages.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("create disk");
    format_superblock(persist);
    for f in ["kind-nic-0.1.0.gsp", "kind-usb-0.1.0.gsp", "kind-stick-0.1.0.gsp", "kind-rtl-0.1.0.gsp", "kind-cfg-0.1.0.gsp"] {
        let path = format!("osdev/fixtures/{f}");
        let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
        gsfs_add_file(persist, f, &bytes);
    }
    gsfs_layout(persist);
    // The root's one block is full with those, so these are in a directory.
    for f in ["kind-chip-0.1.0.gsp", "kind-nochip-0.1.0.gsp", "kind-bykind-0.1.0.gsp",
              "kind-frames-0.0.9.gsp", "kind-frames-0.1.0.gsp", "peer-nic-0.1.0.gsp", "peer-frames-0.1.0.gsp"] {
        let path = format!("osdev/fixtures/{f}");
        let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
        gsfs_add_file_in(persist, "users/default", f, &bytes);
    }
    // That one is full too.
    for f in ["usb-thief-0.1.0.gsp", "kind-uas-0.1.0.gsp", "kind-both-0.1.0.gsp", "kind-any-0.1.0.gsp"] {
        let path = format!("osdev/fixtures/{f}");
        let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
        gsfs_add_file_in(persist, "users", f, &bytes);
    }
    crate::shell_test::run_driver_packages(&image_path, persist, 2);
}

/// `osdev test gsp`: a package carried as one `.gsp` file, made on the machine and installed with no network.
fn run_gsp_test() {
    println!("
=== gsp: a package as one file, installed offline ===");
    build_blockdev_fs("selftest", "");
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_gsp.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("create disk");
    format_superblock(persist);
    // An UNPUBLISHED package file, signed by a throwaway test key (`osdev/fixtures/README.md`): the machine cannot
    // fetch one, so it is on the disk from the start, at the root, and the tree `fs` lays down goes beside it.
    let fixture = std::fs::read("osdev/fixtures/hello-utility-0.9.0.gsp").expect("osdev/fixtures/hello-utility-0.9.0.gsp");
    gsfs_add_file(persist, "hello-utility-0.9.0.gsp", &fixture);
    gsfs_layout(persist);
    crate::shell_test::run_gsp(&image_path, persist, 2);
}

/// `osdev test download`: how fast an HTTPS download runs, at sizes a package can be (needs this machine online).
fn run_download_test() {
    println!("
=== download: HTTPS throughput, measured ===");
    build_blockdev_fs("selftest", "");
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_download.img";
    // 64 MiB: two 10 MB downloads and a 4 MiB copy beside the tree `fs` lays down.
    std::fs::write(persist, vec![0u8; 64 * 1024 * 1024]).expect("create disk");
    format_superblock(persist);
    let root = std::fs::read("osdev/fixtures/gts-root-r4.der").expect("osdev/fixtures/gts-root-r4.der");
    gsfs_add_file(persist, "gts-root-r4.der", &root);
    // 4 MiB to copy: the disk's half of a download, measured beside the network's.
    let big: Vec<u8> = (0..4 * 1024 * 1024u32).map(|k| (k * 7 + k / 509) as u8).collect();
    gsfs_add_file(persist, "big.bin", &big);
    gsfs_layout(persist);
    crate::shell_test::run_download(&image_path, persist, 2);
}

/// `osdev test upload` (backlog/fixed/140): `upload` against `scripts/upload_server.py` on this host, over `http://`
/// and `https://`. The https half needs the network only to resolve the certificate's sslip.io name.
fn run_upload_test() {
    println!("\n=== upload: a file sent to a server on this host ===");
    build_blockdev_fs("selftest", "");
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_upload.img";
    std::fs::write(persist, vec![0u8; 32 * 1024 * 1024]).expect("create disk");
    format_superblock(persist);
    // 1 MiB and a little, so the last piece is short and no length is a round number: a pattern, not zeroes,
    // so a piece sent twice or out of order changes the digest.
    let up: Vec<u8> = (0..(1024 * 1024 + 1234u32)).map(|k| (k * 31 + k / 997) as u8).collect();
    gsfs_add_file(persist, "up.bin", &up);
    let root = std::fs::read("osdev/fixtures/sim-registry-root.der").expect("osdev/fixtures/sim-registry-root.der");
    gsfs_add_file(persist, "sim-registry-root.der", &root);
    gsfs_layout(persist);
    std::fs::write("build/tests/upload_expected.bin", &up).expect("write the expected file");
    crate::shell_test::run_upload(&image_path, persist, "build/tests/upload_expected.bin", 2);
}

/// `osdev test os` (`utilities/74_os.md`, `backlog/150`): the system put on blank drives, and machines started from them, the older way and by UEFI.
fn run_os_test() {
    println!("\n=== os: the system put on a drive, and a machine started from it ===");
    const SEED: [u8; 32] = [11; 32];
    // Every cargo this starts inherits it; no key of anybody's is read.
    std::env::set_var("GODSPEED_SYSTEM_KEY", godspeed_package::ManifestSignature::public_key(&SEED).to_string());
    cmd_build_bare_metal();
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    // RELEASES, each this very system with its version changed wherever it says it, in the same length: so the one that starts says which it is.
    let built = std::fs::read(kernel_elf).expect("kernel ELF");
    let this = service_file::system_version();
    let as_version = |release: &str| {
        let to = this.replacen(env!("CARGO_PKG_VERSION"), release, 1);
        assert_eq!(to.len(), this.len());
        let (mut b, mut n) = (built.clone(), 0);
        for i in 0..=b.len() - this.len() { if b[i..i + this.len()] == *this.as_bytes() { b[i..i + to.len()].copy_from_slice(to.as_bytes()); n += 1; } }
        assert!(n > 0, "the system does not say that it is {this}");
        (to, b)
    };
    let pack = |seed: &[u8; 32], arch: &str, (version, image): &(String, Vec<u8>)| service_file::pack_system(seed, version, arch, image);
    let (new, old) = (as_version("0.99.0"), as_version("0.01.0"));
    let good = pack(&SEED, "x86_64", &new);
    let mut damaged = good.clone();
    let near_end = damaged.len() - 5000;
    damaged[near_end] ^= 0x01;
    let mut renamed = good.clone();
    let at = renamed.windows(6).position(|w| w == b"0.99.0").expect("its version");
    renamed[at..at + 6].copy_from_slice(b"0.98.0");
    let files = "build/tests/os_files.img";
    std::fs::write(files, vec![0u8; 64 << 20]).expect("failed to create raw disk");
    format_superblock(files);
    gsfs_layout(files);
    for (name, bytes) in [("new.gsp", &good[..]), ("newer.gsp", &pack(&SEED, "x86_64", &as_version("0.99.1"))), ("older.gsp", &pack(&SEED, "x86_64", &old))] { gsfs_add_file(files, name, bytes); }
    // A folder made here has room for a few files only.
    for (name, bytes) in [("damaged.gsp", &damaged[..]), ("renamed.gsp", &renamed[..100_000]), ("key.gsp", &pack(&[12; 32], "x86_64", &new)[..100_000]), ("arm.gsp", &pack(&SEED, "aarch64", &new)[..100_000])] {
        gsfs_add_file_in(files, "users/default", name, bytes);
    }
    let registries = std::path::Path::new("build/tests/os_registries");
    let _ = std::fs::remove_dir_all(registries);
    std::fs::create_dir_all(registries.join("empty")).expect("create the registries' folder");
    let newer = pack(&SEED, "x86_64", &as_version("0.99.1"));
    for (which, version, file) in [("older", &old.0, &good), ("same", &this, &good), ("other", &new.0, &newer), ("key", &new.0, &pack(&[12; 32], "x86_64", &new)), ("good", &new.0, &good)] {
        service_file::publish_system(&registries.join(which), version, "x86_64", file).expect("fill a registry's folder");
    }
    crate::shell_test::run_os(&image_path, files, registries, [&this, &new.0]);
}

/// `osdev test generate` (`utilities/72_generate.md`): files made and checked, some of them made here. Offline.
fn run_generate_test() {
    println!("\n=== generate: files of a known size and known bytes ===");
    cmd_build_bare_metal();
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_generate.img";
    std::fs::write(persist, vec![0u8; 512 * 1024 * 1024]).expect("create disk");
    format_superblock(persist);
    let pattern = crate::shell_test::generated(None, 100_000);
    let mut bad = pattern.clone();
    bad[70_001] ^= 1;
    // A block in the place of its neighbour: every byte of it was once written, and it is still wrong.
    let mut swapped = pattern.clone();
    let (a, b) = swapped[5080..6096].split_at_mut(508);
    a.swap_with_slice(b);
    gsfs_add_file(persist, "host-good.bin", &pattern);
    gsfs_add_file(persist, "host-bad.bin", &bad);
    gsfs_add_file(persist, "host-swap.bin", &swapped);
    gsfs_add_file(persist, "host-seed.bin", &crate::shell_test::generated(Some(42), 5_000));
    gsfs_add_file(persist, "host-text.txt", b"not one of generate's files, and nothing like one\n");
    gsfs_layout(persist);
    crate::shell_test::run_generate(&image_path, persist, 2);
}

/// `osdev test serve` (backlog/218): `serve`, fetched from by this host. Offline.
fn run_serve_test() {
    println!("\n=== serve: files fetched from this machine by the host ===");
    build_blockdev_fs("selftest", "");
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_serve.img";
    std::fs::write(persist, vec![0u8; 32 * 1024 * 1024]).expect("create disk");
    format_superblock(persist);
    // No round length, and no two pieces alike: one sent twice or out of order changes it.
    let big: Vec<u8> = (0..(3 * 1024 * 1024 + 1234u32)).map(|k| (k * 31 + k / 997) as u8).collect();
    // Not `/big.bin`: `fs`'s own self-test writes one at the start.
    gsfs_add_file(persist, "film.bin", &big);
    gsfs_layout(persist);
    gsfs_add_file_in(persist, "users/default", "a b&c.txt", b"a name a link cannot hold\n");
    crate::shell_test::run_serve(&image_path, persist, &big, 2);
}

/// `osdev test net-speed` (backlog/fixed/119): `net speed` against `scripts/speed_server.py` on this host. Offline.
fn run_net_speed_test() {
    println!("\n=== net-speed: `net speed` against a server on this host ===");
    build_blockdev_fs("selftest", "");
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_net_speed.img";
    std::fs::write(persist, vec![0u8; 32 * 1024 * 1024]).expect("create disk");
    format_superblock(persist);
    gsfs_layout(persist);
    gsfs_add_file_in(persist, "users/default", "kind-frames-0.1.0.gsp",
                     &std::fs::read("osdev/fixtures/kind-frames-0.1.0.gsp").expect("osdev/fixtures/kind-frames-0.1.0.gsp"));
    crate::shell_test::run_net_speed(&image_path, persist, 2);
}

/// `osdev test self-hosted-registry` (backlog/fixed/113): a registry that is only a folder of files. godspeed-registry's
/// `godspeed-trust` (checked out beside this repository) makes one from nothing - its own keys, root and namespaces -
/// and publishes a CLI-built package file into it; `scripts/simulated_registry.py` serves the folder as a plain file
/// server; a machine pinned to that folder's root searches, fetches, installs and runs from it. Nothing of the official
/// registry is involved. Needs the network only to resolve the sslip.io name (the files are local).
fn run_self_hosted_registry_test() {
    println!("\n=== self-hosted-registry: a registry that is only a folder ===");
    let registry_repo = std::path::Path::new("../godspeed-registry");
    if !registry_repo.join("tools/trust/Cargo.toml").exists() {
        eprintln!("self-hosted-registry: needs godspeed-registry checked out beside this repository ({}): its \
                   tools/trust makes the registry folder", registry_repo.display());
        std::process::exit(1);
    }
    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-q", "-p", "godspeed-trust", "--manifest-path"])
        .arg(registry_repo.join("Cargo.toml"))
        .status().unwrap_or_else(|e| panic!("failed to run cargo build for godspeed-trust: {e}"));
    if !status.success() { eprintln!("build: godspeed-trust FAILED"); std::process::exit(1); }
    let tool = registry_repo.join("target/release/godspeed-trust");

    // ---- THE FOLDER, from nothing: three keys, root 1, namespaces naming the fixtures' publisher key, one release.
    let base = std::path::PathBuf::from("build/tests/selfreg");
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("keys")).expect("create build/tests/selfreg");
    let run = |args: &[&str], input: Option<&str>| -> String {
        let mut cmd = std::process::Command::new(&tool);
        cmd.args(args).current_dir(&base).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
        let mut child = cmd.spawn().unwrap_or_else(|e| panic!("godspeed-trust: {e}"));
        if let Some(text) = input {
            use std::io::Write;
            child.stdin.take().expect("stdin").write_all(text.as_bytes()).expect("write stdin");
        }
        let out = child.wait_with_output().expect("godspeed-trust");
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        if !out.status.success() {
            eprintln!("self-hosted-registry: godspeed-trust {} FAILED:\n{said}", args.join(" "));
            std::process::exit(1);
        }
        said
    };
    let mut public = Vec::new();
    for k in ["root", "namespaces", "online"] {
        let file = format!("keys/{k}.key");
        run(&["keygen", &file], None);
        public.push(run(&["pubkey", &file], None).lines().next().unwrap_or_default().trim().to_string());
    }
    // The fixtures' publisher key: its secret is printed in osdev/fixtures/README.md, on purpose.
    let publisher = run(&["pubkey", "--stdin"], Some("7e577e577e577e577e577e577e577e577e577e577e577e577e577e577e577e57"))
        .lines().find(|l| l.starts_with("ed25519:")).unwrap_or_default().trim().to_string();
    let (root_key, ns_key, online_key) = (&public[0], &public[1], &public[2]);
    run(&["root", "--dir", "reg/trust", "--expires", "2030-01-01T00:00:00Z",
          "--role", &format!("root=1:{root_key}"), "--role", &format!("namespaces=1:{ns_key}"),
          "--role", &format!("snapshot=1:{online_key}"), "--role", &format!("timestamp=1:{online_key}")], None);
    run(&["sign", "reg/trust/root/1.toml", "--key", "keys/root.key"], None);
    run(&["namespaces", "--dir", "reg/trust", "add", "godspeed", &publisher], None);
    run(&["sign", "reg/trust/namespaces.toml", "--key", "keys/namespaces.key"], None);
    let gsp = std::fs::canonicalize("osdev/fixtures/hello-utility-0.9.0.gsp").expect("osdev/fixtures/hello-utility-0.9.0.gsp");
    let published = run(&["publish", "--registry", "reg", "--key", "keys/online.key", &gsp.to_string_lossy()], None);
    print!("{published}");
    // A package that needs another (backlog/fixed/117): what it needs comes from the registry it came from.
    for f in ["dep-store-0.1.0.gsp", "dep-user-0.1.0.gsp"] {
        let gsp = std::fs::canonicalize(format!("osdev/fixtures/{f}")).unwrap_or_else(|e| panic!("osdev/fixtures/{f}: {e}"));
        print!("{}", run(&["publish", "--registry", "reg", "--key", "keys/online.key", &gsp.to_string_lossy()], None));
    }

    // The pin: the SHA-256 of root 1, exactly as it will be served.
    let pin = std::process::Command::new("python")
        .args(["-c", "import hashlib,sys;print('sha256:'+hashlib.sha256(open(sys.argv[1],'rb').read()).hexdigest())"])
        .arg(base.join("reg/trust/root/1.toml"))
        .output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    if !pin.starts_with("sha256:") { eprintln!("self-hosted-registry: could not hash root 1"); std::process::exit(1); }

    build_blockdev_fs("selftest", "");
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let persist = "build/tests/persist_self_hosted.img";
    std::fs::write(persist, vec![0u8; 32 * 1024 * 1024]).expect("create disk");
    format_superblock(persist);
    let root = std::fs::read("osdev/fixtures/sim-registry-root.der").expect("osdev/fixtures/sim-registry-root.der");
    gsfs_add_file(persist, "sim-registry-root.der", &root);
    gsfs_layout(persist);
    let folder = std::fs::canonicalize(base.join("reg")).expect("the registry folder");
    crate::shell_test::run_self_hosted_registry(&image_path, persist, 2, &folder, &pin);
}

fn run_jobs_test() {
    println!("\n=== shell: background / jobs / foreground, against a real disk ===");
    build_blockdev_fs("selftest", "");
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_jobs.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("create disk");
    format_superblock(persist);
    gsfs_add_file(persist, "canary.txt", b"do-not-disturb");
    // ONE large file and room to copy it. 32768 blocks, ~138 for superblock/bitmap/journal/root:
    // a 10,865-block source plus its copy is about 21,730, which leaves the volume comfortable.
    // The size matters for what it proves - the copy streams in 3556-byte chunks, so this is
    // roughly 1,550 round trips rather than one.
    let filler = vec![0xA5u8; 10_865 * 508];
    gsfs_add_file(persist, "fill3.bin", &filler);
    crate::shell_test::run_jobs(&image_path, persist, 4);
}

fn run_fs_metafull_test() {
    println!("\n=== fs: a DIRECTORY that runs out of room (§3.4) ===");
    build_blockdev_fs("selftest", "");
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_fs_metafull.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("create disk");
    format_superblock(persist);
    gsfs_add_file(persist, "canary.txt", b"do-not-disturb");
    // Tighter than `fs-full` on purpose. That suite leaves a few HUNDRED blocks so one large
    // copy is refused; this leaves a few DOZEN so a stream of tiny files runs the volume down
    // through the directory growths they force. 32768 blocks, ~138 for superblock/bitmap/
    // journal/root, three fills of 10,830 -> roughly 50 free.
    let filler = vec![0xA5u8; 10_865 * 508];
    for name in ["fill1.bin", "fill2.bin", "fill3.bin"] {
        gsfs_add_file(persist, name, &filler);
    }
    crate::shell_test::run_fs_metafull(&image_path, persist, 4);
}

/// Carnage §3.5, third bullet: two clients, one directory.
fn run_fs_twoclient_test() {
    println!("\n=== fs: TWO CLIENTS contending on one directory (§3.5) ===");
    build_blockdev_fs("selftest", "");
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_fs_twoclient.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("create disk");
    format_superblock(persist);
    crate::shell_test::run_fs_twoclient(&image_path, persist, 4);
}

/// Carnage §3.5, second bullet: a request discarded BEFORE it runs - the other side of the commit.
fn run_fs_lostreq_test() {
    println!("\n=== fs: a move DISCARDED before it ran - what does the client do? (§3.5) ===");
    build_blockdev_fs("drop-request-test", "");
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_fs_lostreq.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("create disk");
    format_superblock(persist);
    crate::shell_test::run_fs_lostreq(&image_path, persist, 4);
}

/// A directory block that cannot be read ONCE, while a write asks whether its name is taken (backlog/fixed/75).
fn run_fs_lostlookup_test() {
    println!("\n=== fs: one lost directory read must not make a name twice (backlog/fixed/75) ===");
    build_blockdev_fs("lost-lookup-test", "");
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_fs_lostlookup.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("create disk");
    format_superblock(persist);
    crate::shell_test::run_fs_lostlookup(&image_path, persist, 4);
}

/// Carnage §3.5: a destructive op whose reply is lost, and the retry that follows.
fn run_fs_dupop_test() {
    println!("\n=== fs: a COMPLETED move loses its reply - what does the client do? (§3.5) ===");
    build_blockdev_fs("lose-reply-test", "");
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_fs_dupop.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("create disk");
    format_superblock(persist);
    crate::shell_test::run_fs_dupop(&image_path, persist, 4);
}

/// Carnage §3.7, the other half: kill `block-driver` with requests outstanding.
///
/// No test feature at all - the driver is killed over the control channel on a SHIPPING build, so a
/// fault found here is a fault about the system rather than about a build nobody runs.
fn run_fs_blockdeath_test() {
    println!("\n=== fs: block-driver killed WITH REQUESTS OUTSTANDING (§3.7) ===");
    build_blockdev_fs("", "");
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_fs_blockdeath.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("create disk");
    format_superblock(persist);
    crate::shell_test::run_fs_blockdeath(&image_path, persist, 4);
}

/// Carnage §3.7: corrupt the COMPLETION STREAM and require the filesystem to survive it.
///
/// The device-failure half is `fs-ioretry`. This is the protocol half `backlog/fixed/31` warned about:
/// duplicate, missing and out-of-order completions, injected into ordinary churn traffic. See
/// `run_fs_blockchaos` for why every detection assertion is paired with a recovery one.
fn run_fs_blockchaos_test() {
    println!("\n=== fs: completion-stream chaos - duplicate / missing / out-of-order replies (§3.7) ===");
    build_blockdev_fs("", "completion-chaos");
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_fs_blockchaos.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("create disk");
    format_superblock(persist);
    crate::shell_test::run_fs_blockchaos(&image_path, persist, 4);
}

fn run_fs_ioretry_test() {
    println!("\n=== fs: block I/O retry - transient failure retried + recovered (Phase H) ===");
    build_blockdev_fs("selftest", "io-error-test");
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() { eprintln!("kernel ELF not found"); std::process::exit(1); }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    let _ = std::fs::create_dir_all("build/tests");
    let persist = "build/tests/persist_fs_ioretry.img";
    std::fs::write(persist, vec![0u8; 16 * 1024 * 1024]).expect("create disk");
    format_superblock(persist); // formatted so fs mounts + the selftest round-trips run
    let img = std::fs::canonicalize(&image_path).unwrap_or_else(|_| image_path.to_path_buf());
    let img_str = img.to_string_lossy().replace('\\', "/");
    let persist_abs = std::fs::canonicalize(persist).unwrap_or_else(|_| std::path::PathBuf::from(persist));
    let persist_str = persist_abs.to_string_lossy().replace('\\', "/");

    println!("fs: boot with forced transient I/O errors, ~25s …");
    let log = boot_ahci_qemu(&img_str, &persist_str, "build/tests/fs_ioretry.log", 25);
    let retried   = log.contains("failed (attempt 1/");             // a retry fired
    let recovered = log.contains("recovered after");                // the transient cleared
    let selftest_ok = log.contains("read self-test OK");            // the injected read ultimately succeeded
    let fs_works  = log.contains("round-trip OK");                  // normal operation unaffected
    let no_panic  = !log.contains("KERNEL PANIC");

    for (tag, ok) in [
        ("retried a failed command (attempt 1/N)", retried),
        ("recovered the transient error", recovered),
        ("the retried read ultimately succeeded", selftest_ok),
        ("normal fs operation unaffected (round-trip OK)", fs_works),
        ("no kernel panic", no_panic),
    ] {
        println!("  {} … {}", if ok { "PASS" } else { "FAIL" }, tag);
    }
    if retried && recovered && selftest_ok && fs_works && no_panic {
        println!("\n  [FS.ioretry]  bounded retry recovers a transient I/O error  … PASS\n\n  5 passed  0 failed");
    } else {
        println!("\n  [FS.ioretry]  block I/O retry  … FAIL\n\n  some failed");
        std::process::exit(1);
    }
}

/// `osdev test chaos-repro[:rounds[:iters]]` - loop `chaos max-carnage` in one boot (`backlog/fixed/48`).
fn run_chaos_repro_test(spec: &str) {
    let mut it = spec.split(':').skip(1);
    let rounds: u32 = it.next().and_then(|v| v.parse().ok()).unwrap_or(5);
    let iters:  u32 = it.next().and_then(|v| v.parse().ok()).unwrap_or(20);

    cmd_build_bare_metal();
    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() {
        eprintln!("kernel ELF not found at {}", kernel_elf.display());
        std::process::exit(1);
    }
    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    crate::shell_test::run_chaos_repro(&image_path, 4, rounds, iters);
}

/// Build bare-metal image and run the scripted shell suite.
fn run_shell_test() {
    cmd_build_bare_metal();

    let kernel_elf = std::path::Path::new("target/x86_64-unknown-none/release/kernel");
    if !kernel_elf.exists() {
        eprintln!("kernel ELF not found at {}", kernel_elf.display());
        std::process::exit(1);
    }

    let limine_dir = std::path::Path::new("tools/limine");
    let image_path = disk_image::create(kernel_elf, limine_dir);
    disk_image::install_bootloader(limine_dir, &image_path);
    crate::shell_test::run(&image_path, 4);
}

fn cmd_validate() {
    crate::validator::validate_all_contracts();
}
