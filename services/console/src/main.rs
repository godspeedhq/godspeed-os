// SPDX-License-Identifier: Apache-2.0
// 18.2: `unsafe` is FORBIDDEN outside the four kernel layers and the SDK`s audited ABI.
// `unsafe_check.py` greps for it; this makes the COMPILER refuse it, which catches what a
// grep cannot - unsafe produced by a macro, or spelled across lines. `deny` rather than
// `forbid` for exactly one reason: the exported `service_main` symbol needs
// `#[allow(unsafe_code)]`, because a `#[no_mangle]` declaration is itself covered by this
// lint (a colliding symbol is a soundness hole). `forbid` cannot be relaxed even there.
#![deny(unsafe_code)]
//! `console` - the terminal. Owns the display; renders what every other service writes to the console.
//!
//! This is where `kernel/src/fbcon` went (`docs/console-service.md` §9). The kernel used to interpret
//! ANSI escapes, decode UTF-8, keep a character grid and scroll it - a display driver in ring 0, which
//! §4.4 forbids by name and `scripts/commandments.py` had been failing the build over. The terminal is
//! policy, so it is a service; what the kernel kept is a boot/panic blit that cannot be a service
//! because a panic halts every core and so cannot ask one for help.
//!
//! ## How bytes get here
//!
//! Ordinary IPC, deliberately. `ConsoleWrite` (syscall 23) writes serial synchronously - serial remains
//! the source of truth and a captured log is unchanged - and then enqueues the same bytes to this
//! service's endpoint. So there is no new syscall, no new capability, no polling loop and no second ring
//! buffer in the kernel: the transport is the bounded queue and the blocking `recv` that already exist,
//! and this service simply blocks on its endpoint like every other one.
//!
//! **A full queue blocks the WRITER, not the kernel.** The writing task is recorded as a blocked sender
//! and parked until this service drains - ordinary bounded-queue back-pressure (§8.5, §8.6), the same
//! thing any userspace `send` to a full endpoint does. The kernel itself never waits on this service and
//! never depends on it.
//!
//! It dropped instead, at first, on the argument that the kernel must not block - which is true and is
//! preserved above, but the conclusion did not follow. A 16-deep queue cannot hold a thirty-write burst
//! however fast this service renders, so a full-screen `observe now` lost its tail EVERY time, and no
//! amount of rendering speed could have fixed it. A producer has no business running ahead of the
//! display it is writing to.
//!
//! If this service is dead rather than merely behind, the write is not shown and the kernel says so
//! periodically; serial still has every byte.
//!
//! ## Restartability
//!
//! A fresh instance re-maps the framebuffer, clears it, and renders from the next byte on. Scrollback is
//! lost, because scrollback lived in the dead instance's grid - a re-init, not a resume (§14.2). The
//! screen is therefore blank rather than stale, which is the honest state after a restart.

#![no_std]
#![no_main]

use godspeed as gs;
use godspeed::{ipc::Message, ServiceContext};

mod reflow;
mod render;
mod term;

use term::Term;

/// Request byte: report terminal geometry. The reply is `[rows_lo, rows_hi, cols_lo, cols_hi]`.
///
/// The shell asks for this instead of the kernel (`InspectKernel` query 9 is deleted). Terminal
/// geometry is derived from the safe-area inset, the cell size and the font-scale rule, all of which
/// live here - so this is the only party that can answer, and there is one source of truth for it.
const REQ_DIMS: u8 = 1;

// `REQ_SCROLL` IS GONE - it is the mechanism `backlog/fixed/37` was about.
//
// It moved this terminal's own view, and to answer it the service had to `paint_view` + `present`
// BEFORE the reply could be computed: a full repaint of the framebuffer, synchronously, inside the
// caller's request. On a 3840x2160 panel that is the most expensive thing here, the caller allowed
// one second, and the two ran on the same core. A scroll "taking over two seconds to answer" was
// never a lost message - the work did not fit the deadline.
//
// `REQ_HISTORY` replaced it by moving the WORK, not by widening the number. Deleted rather than
// left dead so the shape cannot be reintroduced by a future caller finding it in the header.

/// Request byte: READ the scrollback as data. `[REQ_HISTORY, from_lo, from_hi]`, where `from` is a
/// line index with 0 = the oldest line still KEPT. The reply is
/// `[n, total_lo, total_hi, aged]` followed by `n` records of `[len, bytes...]`.
///
/// **The difference from `REQ_SCROLL` is which side does the work, and it is the whole reason this
/// exists.** `REQ_SCROLL` moves this terminal's view, which forces a full repaint before the reply
/// can be computed - on a 4K panel that is the most expensive operation here, and the caller waits
/// on it with a deadline from the same core (`backlog/fixed/37`). This hands the caller BYTES and lets it
/// paint its own screen, so the cost on this side is a bounded memcpy out of the ring.
///
/// `aged` is a flag rather than a count because only its truth matters to a reader: the history is
/// BOUNDED (32 KiB / 512 lines), and a view that begins in the middle of a session while presenting
/// itself as the beginning is the same wrong answer as a truncated directory listing (§26.7).
const REQ_HISTORY: u8 = 3;

/// Request byte: the size of the text. `[REQ_TEXT, 0 normal | 1 one larger | 2 the other of normal and largest | 3 one smaller | 4, N size N, from 1]`. The reply is `REQ_DIMS`'s, then
/// which size it now is, from 1, and of how many. 0 of 0 where there is no screen.
const REQ_TEXT: u8 = 4;

/// Reply buffer for one `REQ_HISTORY`. Under the 4 KiB message ceiling (§8.5).
///
/// **A POWER OF TWO, AND THAT IS A HARD REQUIREMENT OF THE CALL PATH, not a round number.**
/// `call_deadline_into` cannot spare a whole length field for the caller's buffer size, so it
/// encodes it as a 4-bit power-of-two CLASS, rounded DOWN. A caller with a 3584-byte buffer
/// therefore declares 2048, and the kernel refuses any reply larger than that.
///
/// This was 3584 for one image, chosen so a screenful arrived in one request. The Dell Wyse printed
///     call: reply of 3568 bytes exceeds the caller's 2048-byte buffer - refused (not truncated)
/// on every keypress and `scrollback` reported no history at all. The buffer was genuinely 3584; it
/// was the DECLARATION that rounded down. Loud and conservative, exactly as that encoding intends -
/// a refusal rather than a smashed frame (§26.7).
///
/// Two requests per screen is the cost, and it is small: both go out in the fetch phase with no
/// console writes between them, which is what actually fixed the latency (`54_scrollback.md` §4a).
const HISTORY_MAX: usize = 2048;

/// `[n, total_lo, total_hi, aged]`.
const HISTORY_HDR: usize = 4;

// (A note detached from the progress counter it explained, kept as a plain comment so it attaches to
// nothing - the `passes` count in `service_main` is today's form of it.) Present because the first
// hardware boot left a question plain observation could not settle: the terminal's queue sat full at
// 16/16 while it reported ~0% CPU, which is the signature of BOTH "too slow to keep up" and "not
// running at all", and those need opposite fixes. A count that climbs says the first; a count that
// stops says the second (§26.7 - measure, do not guess).

#[allow(unsafe_code)] // the exported entry symbol - see the crate attribute
#[no_mangle]
pub extern "C" fn service_main(ctx: ServiceContext) -> ! {
    // DECLARE THIS SERVICE'S NAME, once. Identity is not ambient - a service cannot ask what it is
    // called - so a traced service says. Without it every event reads `?` in the caller column, and
    // worse, every METRIC published lands under a BLANK owner: the metric key is (owner, name), so
    // ten unnamed services all collide into one row and their counters interleave. Observed as a
    // single `msgs.received 1920` belonging to nobody.
    gs::trace::as_name(&ctx, "console");
    // The framebuffer grant. Without one there is no display to own - which is the normal case on a
    // machine with no framebuffer, and on the Pi 4 until its mapping is made non-cacheable. Say so and
    // park: a console with nothing to render is not a failure, but it must not pretend to work.
    let Some(fb) = gs::driver::framebuffer(&ctx) else {
        ctx.log("console: no framebuffer grant - nothing to render, parking");
        loop {
            let _ = gs::ipc::recv(&ctx);
        }
    };

    ctx.log_fmt(format_args!(
        "console: framebuffer {}x{} {}bpp pitch {}",
        fb.width,
        fb.height,
        fb.bpp * 8,
        fb.pitch
    ));

    // Build the terminal and clear the screen. The kernel's boot floor stopped writing when it GRANTED
    // this service the framebuffer, at spawn (CLAUDE.md 11.4 amendment; `term.rs`, "Ownership"), so
    // there is never a window with two writers.
    // Built in the caller's own storage and then attached, NEVER returned by value: `Term` carries
    // the shadow grid, its attribute plane and the scrollback ring, and a by-value return
    // materialises all of it twice during the move. See `Term::blank`.
    let mut term = Term::blank();
    term.attach(fb);
    let (rows, cols) = term.dims();
    ctx.log_fmt(format_args!("console: terminal {} cols x {} rows", cols, rows));
    ctx.log("console: serving the display");


    // Passes completed, for context in the diagnostics below.
    let mut passes: u64 = 0;
    // Said once, the first time the scrollback ring evicts anything. See the report in the loop.
    let mut sb_wrapped = false;
    // Passes that ran long enough to starve a request. See the report in the loop.
    let mut long_passes: u64 = 0;
    // PAINT CADENCE. A pass drains for at most this long before painting and returning to a blocking
    // `recv`. 16 ms is about one frame; a display that repaints that often reads as smooth.
    //
    // A DURATION, not a count, and the difference is the whole fix. Painting is the dominant cost
    // here - a scroll repaints the screen, measured at roughly two thirds of this service's work -
    // so the only way bulk output is ever cheap is to collapse many scrolls into ONE repaint. That
    // is what draining the backlog buys. Bounding the drain by a message COUNT destroyed exactly
    // that: a full repaint every 16 lines, which on hardware was five times slower overall and
    // rendered line-at-a-time. Leaving it unbounded was the opposite failure - it batched perfectly
    // and never reached the paint at all, so sustained output froze the screen.
    //
    // A deadline gets both: batch everything that has arrived, however much that is, but never defer
    // the repaint past a frame. Bounded (§26.6) by the clock rather than by a tally, because a count
    // is not a duration - it means a different amount of time on every machine.
    const PAINT_DEADLINE_MS: u64 = 16;
    // Ceiling for the adaptive deadline below: even a very slow display must repaint this often.
    const PAINT_DEADLINE_MAX_MS: u64 = 100;
    // Fallback for an uncalibrated clock: `tsc_ticks_per_10ms` reports 0, and a deadline derived
    // from it would be meaningless. Bound by count then, and say so rather than silently painting
    // per line.
    const DRAIN_BOUND: usize = 16;
    let per_10ms = gs::driver::wait::ticks_per_10ms(&ctx);
    // Cycles per microsecond, for reporting a paint in units a human can compare against a frame.
    let per_us = (per_10ms / 10_000).max(1);
    let mut paint_deadline: u64 = if per_10ms == 0 {
        ctx.log("console: TSC uncalibrated - paint cadence bounded by message count, not time");
        0
    } else {
        per_10ms.saturating_mul(PAINT_DEADLINE_MS) / 10
    };
    // How slow a single repaint must be before it is worth reporting, and how many times to say
    // so. See the regression-guard comment at the report itself.
    const SLOW_PAINT_FLOOR_US: u64 = 250_000;
    const SLOW_PAINT_REPORTS: u32 = 3;
    let mut max_paint_us: u64 = 0;
    let mut slow_paint_reports: u32 = 0;
    let mut scroll_said = false;
    // Passes that ended with the escape parser mid-sequence. See the watch in the loop.
    let mut stranded: u64 = 0;
    // ADAPTIVE PAINT CADENCE, derived from what a paint actually costs on THIS display.
    //
    // A full repaint costs the same whether it shows one new line or sixteen, so batching longer is
    // strictly better for throughput and the only price is update latency. That makes a fixed
    // deadline wrong in both directions: 16 ms asks 60 fps of a 4K display that cannot repaint
    // faster than about 40, so it is always late and spends most of its life on pixels, while on a
    // fast display a larger fixed value would batch more than it needs to.
    //
    // Measured on the slow display: a paint costs 20-25 ms against a 16 ms deadline, and the service
    // reported 63% of its time painting - against P/(D+P) = 25/(16+25) = 61% predicted. Aiming the
    // deadline at twice the paint cost holds that share near a third, whatever the machine.
    //
    // Smoothed, so one unusually expensive repaint cannot lurch the cadence, and clamped at both
    // ends: never below the 16 ms floor (a fast display stays smooth), never above
    // PAINT_DEADLINE_MAX_MS (a pathological one still refreshes).
    let deadline_floor = paint_deadline;
    let deadline_ceil = if per_10ms == 0 { 0 } else {
        per_10ms.saturating_mul(PAINT_DEADLINE_MAX_MS) / 10
    };
    let mut paint_ewma: u64 = 0;
    // THE CURSOR BLINKS WHILE NOTHING ARRIVES, so a live console looks live: an operator asked, because
    // a still underline cannot be told from a frozen machine. Half a second each way. The wait for the
    // first message is bounded by that instead of blocking, and an empty one toggles the cursor; output
    // draws it solid, so typing shows it steady. Not where the clock is uncalibrated, where the bound
    // would be one quantum: there the wait blocks as before.
    const BLINK_MS: u64 = 500;
    let mut blink_on = true;
    loop {
        // TAKE THE WHOLE QUEUE, THEN PAINT ONCE.
        //
        // Scrolling repaints the screen from the shadow grid, and this loop used to do that per
        // message. Under load that is the entire cost of the terminal: sixteen queued lines meant
        // sixteen full repaints where one shows the same result, and on hardware the service sat at
        // 100% CPU with its queue jammed at 16/16 while every other service idled at 0/16.
        //
        // The damage was not slowness, it was the queue. A full queue has no room for the shell's echo
        // of a keystroke, so typing produced no cursor and no feedback - it reads as a dead keyboard and
        // is not one - and a full-screen `observe` repainting into the same queue tore, showing half a
        // frame and then another. Draining the backlog first and painting once ends all three, because
        // the queue empties at the speed of the copy into the shadow rather than the speed of the pixels.
        //
        // A `recv` bounded at `BLINK_MS` for the first message (an idle console wakes twice a second to
        // blink the cursor; where the clock is uncalibrated it blocks), then `try_recv` for whatever else
        // has already arrived - until the pass reaches its paint deadline (`paint_deadline`, a clock),
        // or, where the clock is uncalibrated, `DRAIN_BOUND` messages (§26.6 - a bound that is stated
        // must also be enforced).
        //
        // An earlier comment claimed the drain was "bounded 16" because only 16 can be queued. That
        // was false, and the kernel guarantees it is false: dequeueing a message takes any parked
        // sender and promotes its pending_send straight into the queue, so while a writer is blocked
        // EVERY try_recv finds another message waiting. The loop ran for as long as the producer kept
        // writing - exactly the case the claim said could not happen.
        //
        // The cost was not subtle. flush() sits after this loop, so a console that never leaves it
        // never repaints: sustained output froze the display. It never blocked either, so it stayed
        // runnable and held its core, and a writer parked on the full queue then waited whole quanta
        // to be rescheduled (measured: 2.8 timer ticks and ~25 ms per park, with the console charged
        // 60% of its core while its own accounting - taken at the loop's tail - recorded exactly
        // zero, because the tail was unreachable).
        //
        // Bounding the pass bounds the work per pass, paints at least once per bound, and returns to the
        // wait for the next message so the core goes to whoever is waiting for it. A producer that keeps writing
        // cannot hold this loop here.
        //
        // (Two diagnostics that once sat here are gone: cumulative paint and busy CYCLES, reported as
        // a percentage of the window. What remains is the per-paint timing and the adaptive deadline
        // below, which is what those measurements were used to choose.)
        let mut msg = if per_10ms == 0 {
            gs::ipc::recv(&ctx)
        } else {
            match gs::ipc::recv_within_ms(&ctx, BLINK_MS) {
                // A message finds the cursor solid: drawn here if the blink had lifted it, because not
                // every message redraws it (a bare `\r`, a request), and one left lifted would read as
                // off for a whole second (Audit 19).
                Some(m) => {
                    if !blink_on { term.blink(true); }
                    blink_on = true;
                    m
                }
                None => {
                    blink_on = !blink_on;
                    term.blink(blink_on);
                    continue;
                }
            }
        };
        // Pass start, for the paint deadline below. Not diagnostics: this is what bounds the drain.
        let t_pass0 = gs::driver::wait::Since::now(&ctx);
        let mut drained: usize = 0;
        loop {
            // A request carries a REPLY CAP; console output never does. That, not the payload, is what
            // tells the two apart - a byte stream can contain any bytes at all, so discriminating on
            // content would mean a console write of the wrong single byte silently became a request.
            match gs::ipc::take_sent_cap(&ctx) {
                // Answered immediately and NOT batched: the caller is blocked on this reply, and a
                // dimensions query is cheap. Deferring it behind a paint would make every client wait
                // for pixels it is not asking about.
                Some(reply_cap) => {
                    term.flush();
                    serve_request(&ctx, reply_cap, &mut term, msg.payload_bytes());
                }
                None => {
                    let body = msg.payload_bytes();
                    term.put_bytes(body);
                }
            }
            drained += 1;
            // Deadline first; the count is only the uncalibrated-clock fallback.
            if paint_deadline != 0 {
                if t_pass0.elapsed_ticks(&ctx) >= paint_deadline {
                    break;
                }
            } else if drained >= DRAIN_BOUND {
                break;
            }
            match gs::ipc::try_recv(&ctx) {
                Some(next) => msg = next,
                None => break,
            }
        }
        // HOW LONG A PAINT ACTUALLY TAKES, because the answer decides the fix and guessing has been
        // expensive. This display is 3840x2160 at 32bpp - 31.6 MB - and the kernel maps the
        // framebuffer NON-CACHEABLE, the way a driver's register BAR is mapped. Uncached stores go to
        // the bus one at a time, so if a full repaint is hundreds of milliseconds the memory TYPE is
        // the whole story and write-combining is the fix; if it is a handful, the cost is elsewhere
        // (per-message IPC, or repainting when little changed) and mapping would not help.
        //
        // Bounded and quiet: only a paint over 20 ms is reported, and only every 32nd after the first
        // few, so a fast display prints nothing at all and a slow one cannot flood the log it is
        // already struggling to render.
        // STRANDED PARSER WATCH. A writer killed between an ESC and the sequence's final byte
        // leaves the escape state machine mid-sequence, and every byte after that is swallowed as
        // sequence body instead of being rendered. Chaos kills writers by design, so this is the
        // shape to look for behind "the console started rendering funny, and respawning it fixed
        // it": the damage lives in THIS service's parser state, not on the screen.
        //
        // Reported the first few times and then every 64th, so a genuinely stuck parser is loud
        // without flooding the log through the very console that is misbehaving. A sequence
        // legitimately spanning a message boundary shows up here once and then clears; a stranded
        // one never clears.
        // SCROLLBACK, SAID ONCE WHEN IT FIRST WRAPS. The ring is the only part of this service that
        // silently discards anything, and the moment it starts doing so is the one worth knowing:
        // before it, `Home` reaches the start of the session; after it, `Home` reaches the oldest
        // line KEPT, which is a different claim. One line, not a counter - a report that repeats is
        // a report nobody reads, and this one cannot recur because the condition cannot un-happen.
        if !sb_wrapped {
            let (kept, aged, bytes) = term.scrollback();
            if aged > 0 {
                sb_wrapped = true;
                ctx.log_fmt(format_args!(
                    "console: scrollback full at {} lines / {} bytes - older lines now age out",
                    kept, bytes));
            }
        }
        // HOW LONG A WHOLE PASS TOOK, reported only when it is long enough to be the reason a client
        // gave up. `backlog/fixed/37`: on a Dell Wyse a scroll request timed out against a 1 s deadline
        // while this service reported no slow paint at all - so either the request waited in the
        // queue behind work, or a pass ran long for a reason nothing here measures. A pass is
        // drain + paint, which is everything between two blocking `recv`s, so a pass over the
        // deadline IS a window in which no request could be answered.
        //
        // Quiet by construction: only over 250 ms, and only the first few plus every 32nd, so a
        // healthy display prints nothing and a sick one cannot flood the log it is struggling with.
        if per_us > 1 {
            let pass_us = t_pass0.elapsed_ticks(&ctx) / per_us;
            if pass_us > 250_000 {
                long_passes += 1;
                if long_passes <= 3 || long_passes % 32 == 0 {
                    ctx.log_fmt(format_args!(
                        "console: pass {} took {} ms ({} messages) - no client could be answered during it, {} so far",
                        passes, pass_us / 1000, drained, long_passes));
                }
            }
        }
        let esc = term.esc_state();
        if esc != 0 {
            stranded += 1;
            if stranded <= 5 || stranded % 64 == 0 {
                ctx.log_fmt(format_args!(
                    "console: escape parser mid-sequence (state {}) at end of pass {} - {} passes so far",
                    esc, passes, stranded
                ));
            }
        }
        let t0 = gs::driver::wait::Since::now(&ctx);
        let whole = term.flush();
        let this_paint_cycles = t0.elapsed_ticks(&ctx);
        // What one scroll costs on this display, said once: it is what "smooth" is made of, and the warning below
        // speaks only when it is very bad.
        if whole && !scroll_said && per_us > 1 {
            scroll_said = true;
            ctx.log_fmt(format_args!("console: the first scroll repainted the screen in {} us", this_paint_cycles / per_us));
        }
        if per_10ms != 0 {
            // EWMA over the last few paints, then aim at twice it.
            paint_ewma = if paint_ewma == 0 {
                this_paint_cycles
            } else {
                (paint_ewma.saturating_mul(3).saturating_add(this_paint_cycles)) / 4
            };
            paint_deadline = paint_ewma
                .saturating_mul(2)
                .clamp(deadline_floor, deadline_ceil);
        }
        passes += 1;
        if per_10ms != 0 {
            let this_paint = this_paint_cycles / per_us;
            if this_paint > max_paint_us {
                max_paint_us = this_paint;
                // REGRESSION GUARD, not a measurement. A repaint on this display costs tens of
                // milliseconds; it cost 596 ms when the framebuffer was mapped strong-uncacheable,
                // because every pixel write went to the bus alone. The floor sits well above healthy
                // and well below that, so this is SILENT on a working machine and loud the moment
                // the mapping regresses - which is a one-word change in the kernel and otherwise
                // shows up only as "the display feels slow" months later.
                if this_paint >= SLOW_PAINT_FLOOR_US && slow_paint_reports < SLOW_PAINT_REPORTS {
                    slow_paint_reports += 1;
                    ctx.log_fmt(format_args!(
                        "console: paint took {} us - far slower than this display should be;                          check the framebuffer memory type (pass {})",
                        this_paint, passes
                    ));
                }
            }
        }
    }
}

/// Answer a request on the caller's reply cap.
///
/// Sent with `try_send`, never `send`: this service is a server, and §8.9 requires the reply direction
/// to be non-blocking or a slow caller can wedge the terminal for everyone. A failure is reported rather
/// than swallowed - the caller is blocked on this reply, and dropping it silently would leave it to time
/// out with no idea why (§26.7).
///
/// AND THE REPLY CAP IS GIVEN BACK, on every path, which `gs::ipc::reply` does as part of answering. It
/// used not to be: DIMS and HISTORY sent their answer and kept the one-shot cap, so every terminal-size
/// or scrollback query leaked a slot in this service's capability table until the table was full and the
/// terminal could not take another request. Found by moving this service onto the stdlib (2026-10-09),
/// whose `reply` makes the two halves one call.
fn serve_request(ctx: &ServiceContext, reply_cap: gs::cap::Cap, term: &mut Term, req: &[u8]) {
    let reply = match req.first() {
        Some(&REQ_DIMS) => {
            let (rows, cols) = term.dims();
            [rows as u8, (rows >> 8) as u8, cols as u8, (cols >> 8) as u8]
        }
        Some(&REQ_TEXT) => {
            let (now, of) = term.set_text(match req.get(1) { Some(0) => term::Text::Normal, Some(1) => term::Text::Larger, Some(3) => term::Text::Smaller, Some(4) => term::Text::At(req.get(2).copied().unwrap_or(0).into()), _ => term::Text::Other });
            let (rows, cols) = term.dims();
            ctx.log_fmt(format_args!("console: text {} of {}, {} cols x {} rows", now, of, cols, rows));
            let reply = [rows as u8, (rows >> 8) as u8, cols as u8, (cols >> 8) as u8, now as u8, of as u8];
            if gs::ipc::reply(ctx, reply_cap, &Message::from_bytes(&reply)).is_err() {
                ctx.log("console: could not reply to a change of the text's size - the caller will see it as unavailable");
            }
            return;
        }
        Some(&REQ_HISTORY) => {
            let from = u16::from_le_bytes([req.get(1).copied().unwrap_or(0),
                                           req.get(2).copied().unwrap_or(0)]) as usize;
            let mut out = [0u8; HISTORY_MAX];
            let (n, used, total, aged) = term.history_into(from, &mut out[HISTORY_HDR..]);
            out[0] = n as u8;
            out[1] = total as u8;
            out[2] = (total >> 8) as u8;
            out[3] = u8::from(aged);
            let msg = Message::from_bytes(&out[..HISTORY_HDR + used]);
            if gs::ipc::reply(ctx, reply_cap, &msg).is_err() {
                ctx.log("console: could not reply to a history request - the caller will see it as unavailable");
            }
            return;
        }
        _ => {
            ctx.log("console: request with an unknown opcode - dropping it");
            gs::cap::remove(ctx, reply_cap);
            return;
        }
    };
    let reply = Message::from_bytes(&reply);
    if gs::ipc::reply(ctx, reply_cap, &reply).is_err() {
        ctx.log("console: could not reply to a request - the caller will see it as unavailable");
    }
}
