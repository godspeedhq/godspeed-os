# kernel/src/arch/: edit-time traps

- A new `arch::imp` member that neutral code calls must be answered by every complete port (`x86_64`, `arm`, `aarch64`, `riscv64`), or `scripts/arch_seam_check.py` fails.
- Neutral code reaches an arch only through `arch::imp`: inline asm, `arch::<isa>::`, `core::arch::<isa>::` or a `core` `AtomicU64`/`AtomicI64` outside `arch/` fails `scripts/arch_boundary_check.py`.
- New `unsafe` in an arch file needs a `// SAFETY:` comment (CLAUDE.md 18.3) and its file's count raised in `audits/unsafe-audit.md`, or `scripts/unsafe_check.py` fails.
- On a port branch, edit only `arch/<isa>/` and the files `docs/porting.md` marks, or `scripts/port_scope_check.py` fails (an unavoidable edit takes a `Port-Scope:` commit trailer with its reason).
- A context switch must drop the outgoing task's TLB entries itself; nothing else does (CLAUDE.md 10.5). `write_page_table_base` is not a flush on arm or aarch64.
- Every hardware wait is bounded and returns a result its caller reads (CLAUDE.md 26.6).
- `halt_all_cores` must stop every core, or the stub says it cannot (CLAUDE.md 6.2).

More: README.md in this directory.
