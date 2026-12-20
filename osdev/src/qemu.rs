// SPDX-License-Identifier: Apache-2.0
//! QEMU invocation for `osdev run` (§17).
//!
//! Launches `qemu-system-x86_64` with the given disk image and SMP count.
//! Serial output is written to build/serial.log so it survives across platforms
//! (on Windows, qemu-system is a GUI app and doesn't reliably pipe stdio).
//! On Windows expects QEMU at its default install path; on other platforms
//! expects it on PATH.

use std::path::Path;

pub const SERIAL_LOG: &str = "build/serial.log";
const DEBUGCON_LOG: &str = "build/debugcon.txt";
const QEMU_DEBUG_LOG: &str = "build/qemu-debug.log";

/// Launch QEMU with the given raw disk image.
/// Serial output lands in build/serial.log; its contents are printed after exit.
pub fn run(image_path: &Path, smp: u32) {
    let qemu = qemu_binary();

    println!("run: launching QEMU (smp={smp}, image={})", image_path.display());
    println!("run: serial output → {SERIAL_LOG}");

    let image_str = image_path.to_string_lossy().replace('\\', "/");

    let mut cmd = std::process::Command::new(&qemu);
    cmd.args([
        "-drive",
        &format!("format=raw,file={image_str},if=ide"),
        "-smp",
        &smp.to_string(),
        "-m",
        "512M",
        // COM1 → serial log file (kernel kprintln output).
        "-serial",
        &format!("file:{SERIAL_LOG}"),
        // COM2 → TCP server on port 5555 (`osdev restart` control channel).
        "-serial",
        "tcp::5555,server,nowait",
        "-debugcon",
        &format!("file:{DEBUGCON_LOG}"),
        "-display",
        "none",
        "-monitor",
        "telnet::4444,server,nowait",
        // Networking (docs/networking.md): an Intel e1000 NIC on a user-mode backend so
        // nic-driver can discover + drive it. A frame-dump for wire visibility arrives with
        // TX (Phase 1 step 3).
        "-device",
        "e1000,netdev=n0",
        "-netdev",
        "user,id=n0",
        // Audio (docs/audio.md): an Intel HD Audio controller with an output codec, its sound written
        // to a WAV file so a run can be checked by reading the samples back rather than by ear.
        // 48 kHz 16-bit stereo, the driver's own format, so QEMU does not resample. `mixer=on` gives the
        // codec an output amplifier (codec 1af4:0012), so `audio volume` has something to set and read
        // back - and QEMU applies it to the samples, so the WAV shows the volume as well as the tone.
        "-audiodev",
        "wav,id=snd0,path=build/qemu_audio.wav,out.frequency=48000,out.channels=2,out.format=s16",
        "-device",
        "intel-hda",
        "-device",
        "hda-output,audiodev=snd0,mixer=on",
        "-no-reboot",
        "-no-shutdown",
        "-d",
        "int,cpu_reset",
        "-D",
        QEMU_DEBUG_LOG,
    ]);
    if kvm_available() {
        cmd.arg("-enable-kvm");
    }
    let status = cmd
        .status()
        .unwrap_or_else(|e| {
            eprintln!("failed to launch QEMU at {}: {}", qemu, e);
            eprintln!("Install QEMU from https://www.qemu.org/download/");
            std::process::exit(1);
        });

    println!("run: QEMU exited ({})", status);

    // Print serial log so callers (and CI) can see kernel output without
    // having to read the file manually.
    match std::fs::read_to_string(SERIAL_LOG) {
        Ok(log) if !log.is_empty() => {
            println!("--- serial log ---");
            print!("{log}");
            println!("--- end serial log ---");
        }
        Ok(_) => println!("run: serial log is empty (kernel produced no output)"),
        Err(e) => println!("run: could not read serial log: {e}"),
    }

    // Print CPU exception/reset log to help diagnose triple faults.
    match std::fs::read_to_string(QEMU_DEBUG_LOG) {
        Ok(log) if !log.is_empty() => {
            println!("--- qemu debug log (last 100 lines) ---");
            let lines: Vec<&str> = log.lines().collect();
            let start = lines.len().saturating_sub(100);
            for line in &lines[start..] {
                println!("{line}");
            }
            println!("--- end qemu debug log ---");
        }
        _ => {}
    }

    if !status.success() {
        eprintln!("QEMU exited with non-zero status: {status}");
    }
}

/// Launch QEMU with stdin/stdout wired to COM1 for the interactive shell.
///
/// COM1 → stdio (bidirectional): shell output comes to the terminal,
/// terminal input goes to COM1 RX (the ConsoleRead syscall).
/// COM2 → TCP:5555 so `osdev restart` still works.
/// `-nographic` suppresses QEMU's VGA window and SDL/GTK dependencies.
pub fn run_shell(image_path: &Path, smp: u32) {
    let qemu = qemu_binary();

    println!("shell: launching QEMU (smp={smp}) - type 'help' at the gsh> prompt");
    println!("shell: press Ctrl-A X to quit QEMU");

    let mut cmd = shell_command(&qemu, image_path, smp, false);
    let status = cmd
        .status()
        .unwrap_or_else(|e| {
            eprintln!("failed to launch QEMU at {}: {}", qemu, e);
            eprintln!("Install QEMU from https://www.qemu.org/download/");
            std::process::exit(1);
        });

    println!("shell: QEMU exited ({})", status);
}

/// `osdev shell --cmd`: the same boot as `run_shell`, driven with nobody present (`backlog/61` item 1),
/// as `scripts/arm_run.py`, `pi4_run.py` and `riscv_run.py` drive theirs. Waits for the first prompt,
/// types each line a byte at a time, and waits for a FRESH prompt before the next, so a command that
/// runs for minutes is not typed into. Everything COM1 printed goes to stdout and to
/// `build/shell_serial.log`. Returns false, and says why, if a prompt did not come within `secs`:
/// a run that stopped early must not read as one that finished.
pub fn run_shell_scripted(image_path: &Path, smp: u32, cmds: &[String], secs: u64) -> bool {
    use std::io::{Read, Write};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    let qemu = qemu_binary();
    println!("shell: launching QEMU (smp={smp}) to type {} line(s), bound {secs} s", cmds.len());
    let mut cmd = shell_command(&qemu, image_path, smp, true);
    cmd.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped())
       .stderr(std::process::Stdio::inherit());
    let mut child = cmd.spawn().unwrap_or_else(|e| {
        eprintln!("failed to launch QEMU at {}: {}", qemu, e);
        std::process::exit(1);
    });
    let mut stdin = child.stdin.take().expect("piped stdin");
    let mut stdout = child.stdout.take().expect("piped stdout");
    let buf = Arc::new(Mutex::new(Vec::<u8>::new()));
    let sink = Arc::clone(&buf);
    std::thread::spawn(move || {
        let mut chunk = [0u8; 4096];
        while let Ok(n) = stdout.read(&mut chunk) {
            if n == 0 { break; }
            sink.lock().unwrap().extend_from_slice(&chunk[..n]);
        }
    });

    let deadline = Instant::now() + Duration::from_secs(secs);
    let prompts = |b: &Arc<Mutex<Vec<u8>>>| -> usize {
        let v = b.lock().unwrap();
        // `...> ` is the prompt inside a block typed over several lines (`backlog/fixed/105`): the shell is
        // waiting for the next line, so it is a fresh prompt as much as `gsh> ` is.
        v.windows(4).filter(|w| *w == b"gsh>" || *w == b"...>").count()
    };
    // Wait for a prompt count above `seen`, or the bound. True if it came.
    let await_prompt = |seen: usize| -> bool {
        while Instant::now() < deadline {
            if prompts(&buf) > seen { return true; }
            std::thread::sleep(Duration::from_millis(200));
        }
        false
    };

    let mut ok = await_prompt(0);
    let mut why = String::from("no gsh> prompt after boot");
    if ok {
        std::thread::sleep(Duration::from_millis(1500));
        // QEMU's -serial stdio can drop the first byte after boot (the port scripts found it): an empty
        // line the shell ignores absorbs it.
        let _ = stdin.write_all(b"\n");
        let _ = stdin.flush();
        std::thread::sleep(Duration::from_millis(500));
        for c in cmds {
            let seen = prompts(&buf);
            for byte in c.bytes().chain(std::iter::once(b'\n')) {
                if stdin.write_all(&[byte]).and_then(|_| stdin.flush()).is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(30));
            }
            if !await_prompt(seen) {
                ok = false;
                why = format!("no fresh gsh> prompt after `{c}`");
                break;
            }
        }
        // Let the last prompt's line finish printing.
        std::thread::sleep(Duration::from_millis(500));
    }

    let _ = child.kill();
    let _ = child.wait();
    let out = buf.lock().unwrap().clone();
    let _ = std::fs::create_dir_all("build");
    let _ = std::fs::write("build/shell_serial.log", &out);
    print!("{}", String::from_utf8_lossy(&out));
    if ok {
        println!("\nshell: typed {} line(s); serial in build/shell_serial.log", cmds.len());
    } else {
        eprintln!("\nshell: STOPPED within the {secs} s bound - {why}; serial in build/shell_serial.log");
    }
    ok
}

/// The QEMU command line both `run_shell` forms boot with. `scripted` drops `-nographic`, which muxes
/// QEMU's monitor onto stdio: piped input then reached the monitor as well as COM1 (the first run typed
/// `version` and the monitor answered `unknown command: 'eso'`). With `-monitor none` stdin is COM1's alone.
fn shell_command(qemu: &str, image_path: &Path, smp: u32, scripted: bool) -> std::process::Command {
    let image_str = image_path.to_string_lossy().replace('\\', "/");

    let mut cmd = std::process::Command::new(qemu);
    cmd.args([
        "-drive",
        &format!("format=raw,file={image_str},if=ide"),
        "-smp",
        &smp.to_string(),
        "-m",
        "512M",
        // COM1 → stdio: bidirectional for the shell.
        "-serial",
        "stdio",
        // COM2 → TCP control channel for `osdev restart`.
        "-serial",
        "tcp::5555,server,nowait",
        // Audio (docs/audio.md), as in `run` above: the sound goes to a WAV file, at the driver's own
        // format and unscaled, so what it played can be read back.
        "-audiodev",
        "wav,id=snd0,path=build/qemu_audio.wav,out.frequency=48000,out.channels=2,out.format=s16",
        "-device",
        "intel-hda",
        "-device",
        "hda-output,audiodev=snd0,mixer=on",
        "-display",
        "none",
        "-no-reboot",
        "-no-shutdown",
    ]);
    if scripted {
        cmd.args(["-monitor", "none"]);
    } else {
        cmd.arg("-nographic");
    }
    if kvm_available() {
        cmd.arg("-enable-kvm");
    }
    cmd
}

// ---------------------------------------------------------------------------
// Test harness support.
// ---------------------------------------------------------------------------

/// A QEMU process spawned for a single test run.
pub struct QemuTestInstance {
    child:       std::process::Child,
    serial_path: std::path::PathBuf,
}

impl QemuTestInstance {
    pub fn serial_path(&self) -> &std::path::Path { &self.serial_path }

    /// Kill the QEMU process and wait for it to exit.
    pub fn kill(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Spawn QEMU for a test run (non-blocking).
///
/// COM1 (serial) is written to `serial_path`.
/// COM2 is bound to TCP `control_port` if `Some`; otherwise discarded.
pub fn spawn_for_test(
    image_path:   &Path,
    smp:          u32,
    serial_path:  &Path,
    control_port: Option<u16>,
) -> QemuTestInstance {
    let qemu       = qemu_binary();
    let image_str  = image_path.to_string_lossy().replace('\\', "/");
    let serial_str = format!("file:{}", serial_path.to_string_lossy().replace('\\', "/"));
    let com2_str   = match control_port {
        Some(p) => format!("tcp::{p},server,nowait"),
        None    => "null".to_string(),
    };

    let mut cmd = std::process::Command::new(&qemu);
    cmd.args([
        "-drive",   &format!("format=raw,file={image_str},if=ide"),
        "-smp",     &smp.to_string(),
        "-m",       "512M",
        "-serial",  &serial_str,
        "-serial",  &com2_str,
        "-display", "none",
        "-no-reboot",
        "-no-shutdown",
    ]);
    if kvm_available() {
        cmd.arg("-enable-kvm");
    }
    let child = cmd.spawn().unwrap_or_else(|e| {
        eprintln!("identity: failed to launch QEMU at {}: {}", qemu, e);
        std::process::exit(1);
    });

    QemuTestInstance { child, serial_path: serial_path.to_owned() }
}

/// Like `spawn_for_test` but with configurable SMP count and RAM size.
/// Used by chaos tests that need degraded boot environments (C1, C4).
pub fn spawn_for_test_custom(
    image_path:   &Path,
    smp:          u32,
    ram_mib:      u32,
    serial_path:  &Path,
    control_port: Option<u16>,
) -> QemuTestInstance {
    let qemu       = qemu_binary();
    let image_str  = image_path.to_string_lossy().replace('\\', "/");
    let serial_str = format!("file:{}", serial_path.to_string_lossy().replace('\\', "/"));
    let com2_str   = match control_port {
        Some(p) => format!("tcp::{p},server,nowait"),
        None    => "null".to_string(),
    };

    let mut cmd = std::process::Command::new(&qemu);
    cmd.args([
        "-drive",   &format!("format=raw,file={image_str},if=ide"),
        "-smp",     &smp.to_string(),
        "-m",       &format!("{ram_mib}M"),
        "-serial",  &serial_str,
        "-serial",  &com2_str,
        "-display", "none",
        "-no-reboot",
        "-no-shutdown",
    ]);
    if kvm_available() {
        cmd.arg("-enable-kvm");
    }
    let child = cmd.spawn().unwrap_or_else(|e| {
        eprintln!("chaos: failed to launch QEMU at {}: {}", qemu, e);
        std::process::exit(1);
    });

    QemuTestInstance { child, serial_path: serial_path.to_owned() }
}

pub fn qemu_binary() -> String {
    if cfg!(windows) {
        let default = r"C:\Program Files\qemu\qemu-system-x86_64.exe";
        if std::path::Path::new(default).exists() {
            return default.to_string();
        }
    }
    "qemu-system-x86_64".to_string()
}

/// Returns true when `/dev/kvm` is accessible (Linux + KVM available).
/// Enables hardware-accelerated QEMU; falls back to TCG otherwise.
pub fn kvm_available() -> bool {
    std::fs::metadata("/dev/kvm").is_ok()
}

/// Multiplier applied to every test's `timeout_secs`.
///
/// The per-test timeouts are calibrated for KVM. Without it (TCG - e.g. Windows, no `/dev/kvm`) QEMU
/// boots and runs several times slower, and the heaviest suites (chaos's fault-injection boots, fuzz)
/// false-FAIL on timeout even though the build is healthy and the markers do eventually appear. So
/// scale the budgets up on the no-KVM path. A passing test still completes the instant its marker is
/// seen and `fail_on` is still detected immediately - this only gives slow boots room; it never slows
/// a pass or masks a real failure signal. Override with `GODSPEED_TIMEOUT_SCALE=<n>` to tune per host.
pub fn timeout_scale() -> u64 {
    if let Ok(v) = std::env::var("GODSPEED_TIMEOUT_SCALE") {
        if let Ok(n) = v.parse::<u64>() {
            if n >= 1 { return n; }
        }
    }
    if kvm_available() { 1 } else { 4 }
}
