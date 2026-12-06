# Limitations

What the machine-checked results do NOT establish. Read this before citing any of them.

1. **The model is not the code.** Every theorem is about `MISCIS/*.lean`. That it describes the Rust is a
   source-reviewed claim: each definition names the code it models (`file:line` at `d30c6dc7`), and the
   simplifications are listed in `assumptions.md`. No tool checks the correspondence, and a kernel change can make
   the model stale without any build failing. CI re-runs the proofs on a kernel change; it cannot tell whether the
   model still matches.
2. **One responsibility of six.** Only capabilities are modelled. Memory isolation, IPC, scheduling, interrupt
   routing and SMP routing are not, and the `refuse` step stands in for all of their steps (`assumptions.md`, A9).
   The capability theorems hold for the kernel only if no step of those five changes capability state (obligation
   AUX-1, open).
3. **No concurrency.** Each step is atomic (A1). Weak memory ordering, and interleavings across cores, are not
   modelled; the registry's three stated limits stand.
4. **The general provenance theorem is not proved.** IMAGE_SPAWN's confinement is; "every authority traces to a
   mint rule or a GRANT holder" for every resource is not yet stated (proof register, CAP-L1).
5. **Generation wrap** is modelled as a refused step (A10). The code's counter check happens after the increment;
   the model does not capture another core passing the wrap first.
6. **Liveness is not addressed.** Nothing here says a call returns, a task runs, or the supervisor's respawn
   succeeds. Every theorem is a safety property.
7. **Hardware.** None of these results needs a hardware assumption, and none says anything about DMA, the MMU or
   interrupt delivery.
8. **The kernel defects found in discovery are not fixed** (discovery report, section 12). The model follows the
   code where the code is right for capability state; the spawn-name panic (LIF-L3) is a counterexample to an
   obligation the model does not yet include.
