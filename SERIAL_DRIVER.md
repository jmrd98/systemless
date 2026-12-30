# Classic Device Manager serial driver — implementation scope and test contract

Status: working design note for branch `feature/serial-driver` (fork `origin`).

## Verified implementation checkpoint (2026-12-29)

- `FixtureRunnerConfig` exposes `serial_port_a` and `serial_port_b`; runner
  construction applies those paths to the shared serial dispatcher.
- The production Unix backend is opt-in through Cargo feature `serial-unix`.
  `libc` is an optional Unix normal dependency and a Unix-only dev dependency
  for existing test/benchmark code.
- The shared channel is used by the 68K and PPC Device Manager paths. The PPC
  runner polls configured host devices after a guest slice and schedules a
  pending read completion before the next callback pass.
- The CLI accepts `--serial-a PATH` and `--serial-b PATH` and propagates them
  through GUI, regular headless, timed headless, and play-script launches.
  Supplying either path requires a Unix build with Cargo feature `serial-unix`.
- CI enables `serial-unix` in the library and desktop test steps, so PTY and
  CLI path coverage run.
- Verified on the Linux development host:
  - `cargo build --locked --release` — passed.
  - `cargo check --locked --no-default-features` — passed.
  - `cargo test --locked --lib --features test-support,serial-unix` — 9,300
    passed, 10 ignored.
  - `cargo test --locked --lib --features test-support,debug,serial-unix` —
    9,381 passed, 10 ignored.
  - `cargo test --locked --bin systemless --features test-support,serial-unix
    -- --test-threads=1` — 206 passed, 5 ignored.
  - `cargo test --locked --bin systemless --features debug-server,serial-unix
    -- --test-threads=1` — 201 passed, 4 ignored.
  - The no-feature `serial_cli_validation_requires_the_optional_unix_backend`
    test passed; path arguments are rejected without the feature.
  - `cargo tree --no-default-features --edges normal --depth 1` excludes
    `libc`; adding `serial-unix` includes it.
- `rustfmt --check` still reports broad formatting drift in touched files,
  including unrelated regions; no mass-formatting was applied.


## PPC API/ABI contract evidence (2026-12-30)

- Universal Interfaces 3.6 declares `PBKillIOSync`, `PBKillIOAsync`,
  `PBKillIOImmed`, `PBControlAsync`, and `PBStatusAsync` in
  `Interfaces/PInterfaces/Devices.p` and `Interfaces/CIncludes/Devices.h`,
  each annotated "Non-Carbon CFM: in InterfaceLib 7.1 and later". The 68K
  non-CFM forms are `ONEWORDINLINE` trapcodes (`0xA006`, `0xA406`, `0xA206`,
  `0xA404`, `0xA405`). `PBKillIO` itself is a header macro selecting the
  sync/async symbol, not an exported InterfaceLib entry point.
- System 7.1 `Devices.h`/`Devices.p` declare `PBKillIOSync` (`$A006`),
  `PBKillIOAsync` (`$A406`), `PBControlAsync` (`$A404`), and
  `PBStatusAsync` (`$A405`); they do not declare `PBKillIOImmed`. The
  `PBKillIO*`/`PBControl*`/`PBStatus*` imports take a `ParmBlkPtr` in
  `gpr[3]` and return an `OSErr` in `gpr[3]`.
- Evidence level: the corpus contains the Universal Interfaces 3.6 and
  System 7.1 header declarations above, but no independent InterfaceLib CFM
  export table or PEF. Other corpus hits for these names are symbol/debug
  artifacts of unrelated built libraries (for example ASLM
  `RootSupportLibrary.xSYM.txt` and AppleSearch `ASClientLib.xcoff.txt`),
  not an authoritative InterfaceLib export list. The PPC mappings added here
  therefore rely on the explicit header availability declarations:
  `PBKillIOSync`, `PBKillIOAsync`, and `PBKillIOImmed` map to the synchronous
  serial cancellation path (`PpcImportDispatcherTarget::PBKillIO`), while
  `PBControlAsync` and `PBStatusAsync` have distinct dispatcher targets from
  `PBControl`/`PBControlSync` and `PBStatus`/`PBStatusSync`. Task-003
  implements the async control/status contract: both return `noErr` with
  `ioResult = 1`, preserve the completion pointer, and complete exactly once
  later with the final OSErr and `csParam`/status output; synchronous forms
  keep direct result publication.
- `SerGetBuf` is declared `OSErr SerGetBuf(short refNum, long *count)` in
  Universal Interfaces 3.6 `Serial.h` and System 7.1 `Serial.h`/`Serial.p`.
  System 7.1 `OSTraps.a` implements it as InterfaceLib glue that builds a
  `_Status` request with `csCode` 2 and copies the big-endian `csParam` long
  to `*count`, returning the OSErr in `D0`. The PPC import takes the refnum in
  `gpr[3]` and the count pointer in `gpr[4]`, returns the OSErr in `gpr[3]`,
  writes the big-endian 32-bit count through the pointer only on success, and
  leaves the pointer unchanged on error (`notOpenErr` for an unopened driver
  or closed refnum).
- System 7.1 `Serial.h` convenience routines (`SerReset` through `SerStatus`,
  including `SerGetBuf`) are `OSTraps.a`/InterfaceLib glue over `_Control`
  and `_Status`, not separate 68K trap words; `OSTraps.a` builds a stack
  parameter block and executes `_Control` or `_Status`.
- PPC serial opening is through `OpenDriver(name, &refNum)`; PPC `PBOpen`
  remains the File Manager open path and does not open serial devices.


## Request, completion, and cancellation semantics (2026-12-30)

Task-003 centralizes the CPU-independent request lifecycle in
`src/systems/macintosh/trap/serial.rs`. The 68K trap adapters and the PowerPC
import adapters only translate registers, guest memory, and parameter blocks
into `SerialIoRequestSpec`/control/status requests, then apply the returned
`SerialPublication` descriptors (guest buffer bytes, `ioActCount`, `ioResult`,
`ioCompletion` clearing, `csParam`, and completion-callback addresses) through
their own memory APIs. Shared state holds the per-direction FIFO pending
queues (with async/sync mode, accumulated read bytes, and unwritten write
suffix), pending async control/status completions, and per-parameter-block
synchronous wait results.

- **Synchronous PBRead/PBWrite.** Synchronous requests wait for the full
  `ioReqCount` rather than returning `readErr` on empty input or a short count.
  A sufficiently satisfiable request (buffered input, writable output, or
  zero length) completes inline with `noErr` and `ioActCount == ioReqCount`
  (zero for zero-length requests) and clears any stale nonzero `ioCompletion`.
  A request that cannot complete immediately enters the shared FIFO behind
  earlier queued requests. On 68K the trap leaves the CPU PC at the post-trap
  return address and records `TrapDispatcher::pending_serial_sync`; the runner
  keeps polling host input/output, timers, and interrupt callbacks, and
  resumes the foreground caller with `D0` set only after the shared driver
  publishes the final parameter-block results. On PowerPC the import returns
  `PpcImportAction::Yield(u64::MAX)` while parked and re-dispatches at the
  import slot, returning the final OSErr once the shared result is ready.
  Both paths resume exactly once at the post-trap/import return PC without
  blocking the host emulator thread.
- **Async classification and completion.** Async is classified from the trap
  variant on 68K and from the imported symbol on PowerPC (`PBRead`/
  `PBReadSync`/`PBReadAsync`, `PBWrite`/`PBWriteSync`/`PBWriteAsync`, and
  `PBControl`/`PBControlAsync`, `PBStatus`/`PBStatusAsync`), never from
  `ioCompletion`. Every queued async request returns `noErr` with
  `ioResult = 1` even when immediately satisfiable, preserves the completion
  pointer, and completes exactly once later. A nonzero completion pointer
  queues a completion callback; a NULL completion publishes the final
  `ioResult`/`ioActCount` and bytes/status data with no callback. Queued error
  completions preserve the completion pointer and do not return the final
  error synchronously.
- **Transport progress.** Pending reads accumulate bytes in FIFO order until
  the head request's full count is satisfied; surplus input stays buffered or
  flows to the next queued request. Pending writes retain their unwritten
  suffix and transfer sequentially until each request is fully written. Host
  `WouldBlock`/`Interrupted` is backpressure (no guest completion/error);
  genuine host errors complete with `readErr`/`writErr` and the bytes actually
  transferred so far in `ioActCount`.
- **Cancellation.** `PBControl` csCode 1, 68K `PBKillIO`, and PowerPC
  `KillIO`/`PBKillIOSync`/`PBKillIOAsync`/`PBKillIOImmed` all route through
  the shared cancellation helper. On a successful control result all pending
  read/write requests complete once with `abortErr` and zero count; on a host
  flush failure (`controlErr`) the pending queues remain intact and no
  completions are delivered (Inside Macintosh: Devices). PowerPC `PBControl`
  csCode 1 now routes through the same cancellation path as 68K.
- **Task-004 host transport coverage.** Guest completion follows full-request
  counts in FIFO order rather than POSIX read/write return sizes. Pending reads
  accumulate host bytes across polls until the head request's full
  `ioReqCount` is satisfied, and surplus input remains buffered or flows to the
  next queued read only after the head completes. Pending writes retain their
  unwritten suffix and transfer sequentially in FIFO order until each full
  count is written. Polling drains available host progress until backpressure,
  no progress, or request completion.
  Non-blocking `WouldBlock`/`EAGAIN` and `Interrupted` on host read or write are
  temporary backpressure: outstanding requests remain pending and retry on
  later polls without completing or returning `readErr`/`writErr`. Genuine host
  failures complete with `readErr`/`writErr` and report bytes actually
  transferred so far in `ioActCount`; only the attempted head request completes
  with the error, so later queued requests remain pending for subsequent polls,
  a read failure does not discard pending writes, and a write failure does not
  discard pending reads. Full-duplex read
  and write requests progress independently, including when one direction is
  backpressured; KillIO still cancels both directions once with `abortErr` and
  zero count. The shared Unix host read/write error classifier is centralized
  in `trap/serial.rs`; test-only fault injection covers deterministic
  `WouldBlock`/`Interrupted` retry, while PTY and `/dev/full` fixtures cover
  partial-transfer error counts on both 68K and PPC paths.

Task-003/004 verification at this checkpoint:
`cargo test --locked --lib --features test-support,serial-unix --profile dev -- serial`
passed 89 tests with 0 failures (9,266 filtered out), including the consolidated
PPC async-write coverage, a runner-level 68K parking/resume check, multiple
queued write FIFO ordering on both CPU paths (synthetic and PTY-backed),
multi-read boundary splitting, partial read accumulation across polls,
full-duplex independent progress, PTY hangup and `/dev/full` genuine errors with
actual counts, host `WouldBlock`/`Interrupted` retry, and single-poll host input
draining. Existing Linux termios configuration/control tests remain intact.

## Driver identity and port lifecycle (2026-12-30)

Task-005 replaces per-open File-Manager-style positive serial references with
canonical Device Manager driver references and makes each serial driver entry's
logical open state explicit:

- **Canonical driver references.** Each configured serial driver entry has a
  stable negative reference number formed as the 16-bit complement of its
  assigned unit number: `.AOut`/unit 1, `.AIn`/unit 2, `.BOut`/unit 4, and
  `.BIn`/unit 5. Unit 3 is reserved for the classic Sound Driver (`-4`), so
  serial references never collide with that special case. References are not
  allocated per open, stored in `synthetic_drivers`, or reference-counted.
  `PBOpen` (68K) and `OpenDriver` (PPC) return the same canonical reference
  on repeated opens and after close/reopen. Tests use the returned reference
  rather than hardcoding values. Legacy unconfigured `.AIn`/`.AOut` 68K opens
  keep their existing positive synthetic-driver behavior; configured entries
  never fall back to that synthetic path.
- **Independent logical open state.** Each port records `input_open`
  separately from `output_open`. Repeated output open on an already-open
  channel returns `noErr` and the same reference without reopening/reinitializing
  the host channel; repeated input open returns the same input reference
  without side effects. A configured channel still requires the output side to
  be open for reads, writes, control, and status, so operations on a valid but
  closed side (including a closed input entered while output remains open)
  return `notOpenErr` (`-28`). The absent-unit async read regression remains:
  an unknown negative reference such as `-1` with no configured serial entry
  returns `badUnitErr` with no completion.
- **Output close.** Closing the output entry tears down the open host channel
  and drops its `File` state, clears buffered input/output and the read-error
  latch, cancels all pending reads and writes exactly once with `abortErr`
  (`-27`) and zero count, and drains them so late host/peer progress cannot
  produce another completion. A repeated close on an already-closed output side
  returns `noErr` with no side effects. Reopening returns the same canonical
  reference and a clean channel (no stale pending requests, buffered input, or
  read-error latch).
- **Input close.** Closing the input entry clears only that entry's logical
  open state, discards its buffered input/read-error state, and cancels pending
  reads submitted on that input entry exactly once with `abortErr` and zero
  count. It leaves the shared host channel, host `File`, output driver state,
  and pending writes intact; subsequent I/O/control/status through the closed
  input entry returns `notOpenErr`. Closing an already-closed input side
  returns `noErr` without side effects. Unknown non-serial references retain
  their existing dispatch errors.
- **Process/shared-state attachment.** `ProcessFileSystemState::merge_from`
  now merges `serial_driver` state rather than silently dropping a configured
  source. Attaching one file system with serial configuration into a default
  process context transfers that configuration; attaching a second default
  adapter shares the same serial allocation. Both the 68K dispatcher and PPC
  loader therefore observe the configured `.AIn`/`.AOut`/`.BIn`/`.BOut`
  entries, the canonical reference map, and all host-channel state through one
  shared `SerialDriverState`, including when a runner configures serial paths
  before installing a native PPC application.
- **Detached snapshots and app-switch boundary.** A detached VFS/process
  snapshot retains configured serial driver entries, device paths, config
  word, and baud rate, but clears host `File`/open flags, buffered input and
  output, pending read/write queues, pending control completions, synchronous
  resume entries, injected test errors, cumulative errors, and the read-error
  latch. A snapshot therefore requires a successful reopen before host I/O;
  configured entries remain configured and cannot fall back to the unconfigured
  synthetic driver. Runner app-switch path configuration survives through the
  snapshot/config handoff. **Deliberately deferred:** open serial references
  and pending serial I/O are not preserved across process switches; guest code
  must reopen its serial driver entries after an app switch. This is an HLE
  lifecycle simplification rather than a claim of full Device Manager
  wait-for-inactive preservation across process switches.
- **Verification.** Focused regression coverage now includes repeated
  open/reopen identity and closed-side errors on both 68K and PPC, output close
  aborting pending read/write once with late-completion suppression, input close
  cancelling input reads while preserving output and the host channel, PTY
  close/reopen clean-channel behavior, configured-host non-synthetic output,
  real `attach_file_system`/runner shared-state visibility across both CPU
  paths, and detached snapshot reopen lifecycle.
  `cargo test --locked --lib --features test-support,serial-unix --profile dev -- serial`
  passed 102 tests with 0 failures (9,266 filtered out), and
  `git diff --check 93fe79ad3..HEAD` reported no whitespace errors.

## Integrated regression verification and contract closure (2026-12-30)

Task-006 completes the Phase 2 regression coverage and records the final
documented contract and limitations. The implementation behavior is unchanged
in this task; the integration tests cover the cross-cutting paths and
boundary conditions that individual task suites could not establish alone.

### Coverage added/completed

- **68K/PPC/runner integration:** real shared-channel state is observed through
  both CPU paths; runner-configured PTY paths drive a 68K synchronous write and
  a PPC synchronous read on the same channel; configured serial paths reach
  both the 68K dispatcher and an installed native PPC application.
- **Guest completion callbacks:** runner tests execute actual 68K
  `fire_file_completion_callback` delivery and PPC completion-callback
  delivery, asserting that the guest completion routine runs exactly once with
  final `ioResult`/`ioActCount`, guest buffer contents, and preserved
  parameter-block state; cancellation and close deliver `abortErr` callbacks
  exactly once with zero counts and no late completion.
- **FIFO, partial transfers, full duplex, and lifecycle:** multiple queued
  writes complete in exact FIFO byte order on 68K and PPC (synthetic and PTY);
  partial reads accumulate across polls; full-duplex read and write progress
  independently even when one direction is backpressured; repeated open,
  close-once (no reference counting), reopen, close with parked synchronous
  read/write, and stale completion suppression are covered; absent-unit
  `badUnitErr` coverage is preserved under the renamed serial test.
- **Pipe command rejection and host errors:** configured paths beginning with
  `|` are rejected as `openErr` on 68K and PPC without creating the shell
  marker/child; PPC configured host open errors clear the refnum; synchronous
  PPC host read/write errors propagate `readErr`/`writErr` with zero actual
  count; PTY hangup and `/dev/full` write errors preserve actual partial
  counts.
- **Status/controls and termios effects:** PPC `PBStatus` covers `0x8000`
  version/date bytes with guest-memory guards and unsupported status codes
  returning `statusErr`; Linux PTY break controls (11/12) reach host ioctls
  and map host failures to `controlErr`; PTY modem-line controls (17/18/30/31)
  return `controlErr` when the host lacks those lines while leaving the
  channel usable; end-to-end 68K guest control dispatch applies `SerReset`
  config, baud changes, and `HUPCL` options to host termios and verifies
  readback.
- **PTY readiness:** PTY tests use deterministic payloads and bounded
  `poll(POLLIN)`/readiness synchronization (`wait_for_pty_input` or poll
  helpers) rather than arbitrary sleeps or accepting zero counts.
- **Optional backend isolation:** configured-path open fails cleanly as
  `openErr` without `serial-unix`; the library compiles with and without the
  feature; `libc` remains an optional dependency only for the feature; CLI
  path validation remains intact.

### Established Apple contract decisions and InterfaceLib evidence

The contract decisions recorded above are treated as authoritative for both
CPU paths rather than treating 68K behavior as the oracle: canonical negative
Device Manager driver references (complement of unit number, no per-open
refcount), synchronous requests parking without blocking the host thread and
completing only at the full requested count, partial host transfers and
`WouldBlock`/`Interrupted` as backpressure, `KillIO` cancellation only on
successful driver control, async control/status returning `noErr`/`ioResult=1`
and completing once later, guest parameter-block lifetime until completion
(copying write bytes is an implementation safety measure, not permission for
guests to reuse buffers), open/close lifecycle semantics, and 68K `Serial.h`
convenience routines as `OSTraps.a`/InterfaceLib glue over `_Control`/`_Status`
rather than trap-table entries.

Universal Interfaces 3.6 `Devices.p`/`.h` declarations establish that
`PBKillIOSync`, `PBKillIOAsync`, `PBKillIOImmed`, `PBControlAsync`, and
`PBStatusAsync` are InterfaceLib 7.1+ non-Carbon CFM symbols (System 7.1
declares the first four except `PBKillIOImmed`); no independent InterfaceLib
CFM export table/PEF exists in the corpus, so the PPC import mappings rest on
those header availability declarations, not a fabricated export table.
PPC serial opening is through `OpenDriver`; PPC `PBOpen` remains the File
Manager path.

### Verification

Observed at the Task-006 checkpoint:

- `PKG_CONFIG_PATH=/home/jmr/devel/scratch/alsa-dev/pkgconfig cargo test --locked --lib --features test-support,serial-unix --profile dev -- serial`
  — PASS: 119 passed, 0 failed, 0 ignored (9,265 filtered out).
- `cargo test --locked --lib --features test-support --profile dev -- serial_configured_path_open_fails_without_unix_feature`
  — PASS: 1 passed, 0 failed (the no-feature gated test was compiled and run).
- `PKG_CONFIG_PATH=/home/jmr/devel/scratch/alsa-dev/pkgconfig cargo test --locked --lib --features test-support,serial-unix`
  — PASS: 9,374 passed, 0 failed, 10 ignored (349.53s).
- `PKG_CONFIG_PATH=/home/jmr/devel/scratch/alsa-dev/pkgconfig cargo test --locked --lib --features test-support,debug,serial-unix`
  — PASS: 9,455 passed, 0 failed, 10 ignored (547.47s).
- `PKG_CONFIG_PATH=/home/jmr/devel/scratch/alsa-dev/pkgconfig cargo test --locked --bin systemless --features test-support,serial-unix -- --test-threads=1`
  — PASS: 206 passed, 0 failed, 5 ignored (260.27s).
- `PKG_CONFIG_PATH=/home/jmr/devel/scratch/alsa-dev/pkgconfig cargo check --locked --no-default-features`
  — PASS: 0 errors, 25 warnings (97.61s).
- `PKG_CONFIG_PATH=/home/jmr/devel/scratch/alsa-dev/pkgconfig cargo build --locked --release --features serial-unix`
  — PASS: 0 errors, 42 warnings (533.51s).
- `PKG_CONFIG_PATH=/home/jmr/devel/scratch/alsa-dev/pkgconfig cargo build --locked --release`
  — PASS: 0 errors, 42 warnings (525.18s).
- `git diff --check 93fe79ad3..HEAD` — PASS (no whitespace errors).

The broader verification gate therefore passed in full at this checkpoint, in
addition to independent reviewer verification of the focused suite and the
no-feature isolation test.

### Explicit remaining limitations

- Cumulative error counters (`cumErrs`) are not accumulated from live host
  modem-status transitions, and live modem-line/handshake/break behavior is
  limited to the host backend capabilities actually available (for example,
  Linux PTYs return `controlErr` for CTS/DSR/DCD/RTS/DTR line ioctls, while
  break set/clear is supported through `TIOCSBRK`/`TIOCCBRK`); unsupported
  effects return documented `controlErr` rather than emulating hardware.
- Low-memory initial serial configuration on open is not modeled; the driver
  applies an explicit config, not a boot-time `SerReset`/low-memory default.
- Control capabilities beyond Linux (and unsupported Linux devices) are
  documented `controlErr`; no cross-platform terminal-effect emulation is
  claimed.
- Open serial references and pending serial I/O are deliberately not preserved
  across process switches (`detached_vfs_snapshot` requires reopen); guest code
  must reopen driver entries after an app switch.
- Phase 3 guest-level application acceptance using the existing external serial
  exerciser (including comparative BasiliskII/Snow runs where connectivity
  permits) is deferred. No guest application acceptance is claimed complete.

## Comparative audit (2026-12-29)

Scope: the implemented Device Manager serial path, compared against this document’s contract, Apple System 7.1 `Serial.h`, BasiliskII `serial.cpp` / `Unix/serial_unix.cpp`, and Snow’s SCC/bridge implementation. This is a source audit, not a claim of runtime differential parity. No implementation changes or new tests were made for the audit.

### Comparative matrix

| Area | Apple / contract | BasiliskII | Systemless | Snow |
| --- | --- | --- | --- | --- |
| API boundary | `Serial.h` defines classic serial controls and status structures; Device Manager operations are guest-visible contract. | Implements classic driver operations and Unix host device behavior. | 68K PB routes and PPC imports reach shared A/B state; convenience/status/control behavior has the gaps below. | SCC register model and bridge commands, not classic Device Manager `.AIn`/`.AOut` refnums or PB calls. |
| Open / close | Classic driver refnums and operations. | Output open opens configured path; input open is a no-op; open I/O before output open returns `notOpenErr`; close tears down output channel. | Configured output opens the channel; input open is a no-op; shared state supports both sides. Mostly aligned. | Bridge enable/disable lifecycle is emulator-command based. Not an open/close parity oracle. |
| Controls | `SerReset`, baud, handshake, break, and related controls have defined guest-visible results. | Applies supported configuration/control effects to host serial device; unsupported controls return documented errors. | Applies supported termios, flush, modem-line, and break effects to the opened host device; readback mismatch returns `controlErr`. Apple break set/clear semantics differ from BasiliskII's timed break/no-op clear and are documented below. | SCC register writes affect emulated UART/interrupt state; these are hardware-register semantics, not Device Manager control codes. |
| Read/write | Guest observes result, actual count, bytes, completion. Classic `readErr` is -19; `writErr` is -20. | Host I/O errors complete with read/write errors; partial counts can be reported. | Sync host failures map to `readErr`/`writErr`; nonblocking “no data” remains distinct. PTY read failure and deterministic `/dev/full` write failure are covered by focused tests. | SCC TX bytes queue then drain to bridge; bridge RX bytes inject into SCC when RX is enabled. Useful byte-path reference only. |
| Async / cancellation | Device Manager queues PB requests FIFO before driver dispatch; pending requests complete once; KillIO cancels pending work with abort result. | Tracks read/write requests separately and resolves completion/cancellation. | Pending reads and writes queue FIFO and complete once on host polling. Task-004/006 verify multiple queued write FIFO order, partial-write counts, full-duplex independent progress, KillIO/PBKillIO cancellation of both directions, and runner completion-callback delivery on both 68K and PPC. | No PB request/completion or KillIO model. SCC RX/TX interrupts are not equivalent to Device Manager async completion. |
| Status / version | Apple `SerStaRec` is six bytes. System 7.1 `OSTraps.a` `SerStatus` copies the first four `csParam` bytes and next two verbatim; BasiliskII's `sta*` offsets 0–5 match that order. | Writes the eight-byte PBStatus payload; `0x8000` returns version 9 and date 1997/06. | PBStatus writes eight bytes in BasiliskII order; PPC SerStatus copies the first six. `0x8000` returns the matching version/date. | SCC reports register/interrupt state such as RX availability, TX state, and DCD; not `SerStatus`/`SerGetBuf`. |
| Snapshot / lifecycle | No snapshot semantics specified by the classic API. | Host channel lifecycle is owned by its serial driver. | Snapshot clone drops the host `File` and pending reads, clears `output_open`, and preserves the configured path. A detached clone must reopen the path before host I/O; it cannot fall back to synthetic output capture. | No matching Device Manager snapshot lifecycle. |
| Host bridge / scheduling | Not a Device Manager contract. | Unix serial backend polls/serves host device through its own channel machinery. | 68K and PPC use shared state but separate routing/polling paths; equivalence requires guest-visible tests on each path. | `core/src/emulator/mod.rs` pumps both channels each tick batch: drain SCC TX to `write_from_scc`, poll bridge, inject `read_to_scc` bytes through `push_rx`. `core/src/mac/serial_bridge.rs` provides nonblocking PTY/TCP. |

### Requirement status

- **Broadly aligned:** configured output open, input-open no-op, shared A/B channel, canonical driver-reference lifecycle, and host path wiring into 68K/PPC state.
- **Resolved during Tasks 002–006 (this audit's earlier “not established” items):** multi-write FIFO ordering, full-duplex independent progress, partial transfer accumulation, 68K/PPC guest-visible control dispatch and Linux termios/break/modem-line host effects, PPC `SerGetBuf`/status/async imports and `0x8000`/unsupported status behavior, runner completion-callback delivery, pipe-command rejection, and optional-backend isolation. Host read/write errors map to classic `readErr`/`writErr`; nonblocking “no data” remains distinct. PBStatus writes eight bytes; Apple System 7.1's public SerStatus copies the first six verbatim into the six-byte `SerStaRec`; `0x8000` returns BasiliskII's version/date. Two queued async reads complete FIFO through 68K and PPC. Async writes preserve host partial counts and complete through both CPU paths; PBKillIO aborts pending 68K reads and writes with `abortErr`, and KillIO cancellation is covered for queued writes. Unix controls apply and verify supported termios effects; unsupported readback returns `controlErr`. Detached clones clear open state and must reopen the configured backend.
- **Not established (explicit limitations):** guest application-level acceptance (Phase 3 deferred), live hardware modem-line/cumulative-error emulation, low-memory initial config on open, non-Linux control capability beyond documented `controlErr`, and open-ref/pending-I/O preservation across process switches. No guest application acceptance claim is made.
- **No Snow Device Manager parity claim:** Snow is an independent SCC hardware/bridge implementation. Its byte transport path is a comparison reference; its SCC register, interrupt, tick-pump, and no-client discard semantics are not Device Manager semantics.

### Code-quality assessment

The implementation has a useful shared per-port state and preserves the no-backend synthetic compatibility path. The Unix backend is opt-in, and the 68K/PPC paths converge on shared channel state rather than maintaining independent physical channels.

The earlier audit risks (multi-write FIFO order, full-duplex operation, PPC guest-visible control parity, and 68K/PPC control/convenience coverage) are addressed by the Tasks 003–006 regression suites, including runner-level completion callbacks and deterministic PTY readiness. Remaining limitations are explicit rather than unverified gaps: `cumErrs`/live modem lines, low-memory initial serial configuration on open, non-Linux control capabilities, process-switch open-ref preservation, and the deferred Phase 3 guest-application acceptance milestone.

### Prioritized corrective and differential-test plan

1. **Preserve distinct status buffer sizes without changing field order.** PBStatus writes eight bytes; public SerStatus returns the first six verbatim. Keep guard-byte assertions on both paths and include `0x8000`.
2. **Correct I/O error semantics and preserve host read errors.** Distinguish “no bytes available” from an actual host failure; assert exact guest `ioResult`, D0, and `ioActCount` for read and write failures.
3. **Preserve Device Manager FIFO request dispatch.** Pending reads and writes queue FIFO and complete once through 68K and PPC. Tasks 004/006 verify multiple-write FIFO order, full-duplex independent progress, and close/delayed completion suppression on both paths; do not reject a second same-direction request or overwrite the first.
4. **Fix detached snapshot lifecycle.** Confirm clone semantics at call sites. Preserve the configured path, clear `output_open` when the backend `File` is dropped, and require a successful reopen before host I/O.
5. **Apply supported control effects or return a truthful documented result.** Implemented in `fix(serial): apply Unix control effects`; verify the remaining 68K/PPC guest-visible path parity without treating POSIX internals as guest API.
6. **Run black-box coverage through both CPU paths.** Reuse guest-visible contract cases for 68K and PPC, especially open state, errors, async completion/cancellation, status, controls, and runner completion delivery. Task-006 establishes this at the emulator/runner boundary; guest-application acceptance remains Phase 3.
7. **Use Snow only for a transport-level PTY comparison.** A PTY fixture can compare bidirectional byte delivery and buffering with each system’s own guest-facing boundary. Snow’s SCC interrupts are not an oracle for PB completion/status. Validate readiness with bounded `poll(POLLIN)` before asserting incoming PTY bytes; do not use arbitrary sleeps or accept zero counts.

### Evidence and limits

Apple references were obtained through the `macos7-corpus` MCP tools, not direct database access. Source inspection covered Systemless `trap/serial.rs`, 68K `trap/resource.rs` and `trap/memory.rs`, PPC dispatch/callback paths, existing serial tests, BasiliskII `serial.cpp` and `Unix/serial_unix.cpp`, and Snow `core/src/mac/scc.rs`, `core/src/mac/serial_bridge.rs`, and `core/src/emulator/mod.rs`.

The audit did not run a new differential fixture, so PTY cross-system behavior remains a proposed test protocol, not a measured result.
## Goal

Implement the classic Macintosh **Device Manager Serial Driver** surface for
`.AIn`, `.AOut`, `.BIn`, and `.BOut` so that, when a host device path is
configured, Systemless behaves like BasiliskII's Unix serial backend.

Functional target: BasiliskII `serial.cpp` + `Unix/serial_unix.cpp`, **without**
BasiliskII's `|command` PTY-child/shell feature.

Reference source:

- `/home/jmr/devel/scratch/b2/dtseto-macemu/BasiliskII/src/serial.cpp`
- `/home/jmr/devel/scratch/b2/dtseto-macemu/BasiliskII/src/Unix/serial_unix.cpp`
- `/home/jmr/devel/scratch/b2/dtseto-macemu/BasiliskII/src/include/serial_defs.h`

## Scope

In scope:

- Classic Device Manager entry points, 68K and PPC:
  - `OpenDriver` / `PBOpen` (PPC opens serial drivers through `OpenDriver`;
    PPC `PBOpen` remains the File Manager open path)
  - `CloseDriver` / `PBClose`
  - `KillIO`
  - `PBRead` / `PBWrite` (synchronous and asynchronous)
  - `Control` / `PBControl`
  - `Status` / `PBStatus`
- `Serial.h` convenience routines that map onto those calls:
  - `SerReset`, `SerSetBuf`, `SerHShake`, `SerSetBrk`, `SerClrBrk`,
    `SerGetBuf`, `SerStatus`
- Two shared channels:
  - `.AIn` + `.AOut` (modem port A)
  - `.BIn` + `.BOut` (printer port B)
- Runtime opt-in host path per channel; an external PTY slave path such as
  `/dev/pts/N` is a normal device path.
- Preserve the current no-backend synthetic-driver behavior as a separate
  compatibility contract. A configured path enables BasiliskII-style serial
  semantics; absence of a configured path keeps existing guests working.

Out of scope:

- `|command` PTY child spawn / host shell execution. A path beginning with `|`
  must be rejected as `openErr`, never executed.
- CRM serial discovery/registration (`CRMSearch`, `CRMSerialPtr`).
- Open Transport serial API (`OTOpenEndpoint`, etc.).
- ARA / OT-PPP Serial Port Arbitrator ownership/yielding beyond classic
  Device Manager open results.
- SerialDMA hardware identity, DCD interrupt behavior, boot-time fixes, and
  physical modem-line semantics.
- Requiring internal implementation details to match BasiliskII (threads,
  semaphores, POSIX termios layout, or exact internal buffer handling).

## Current Systemless state (baseline before implementation)

68K:

- `src/systems/macintosh/trap/resource.rs:is_available_synthetic_driver_name`
  accepts `.AIn`, `.AOut`, `.BIn`, `.BOut`.
- `PBOpen` allocates a positive File Manager-style refnum and records it in
  `synthetic_drivers`.
- `PBRead` returns `noErr`/zero bytes; `PBWrite` reports the requested count
  without delivering bytes; `PBClose` removes the refnum.
- `PBStatus` returns `noErr` without filling `csParam`.
- `PBControl` has no serial branch; non-sound/non-disk controls fall through
  to display-driver handling or `controlErr`.
- 68K `Serial.h` convenience traps are `Nonterminal` in
  `src/systems/macintosh/trap/generated_default_routes.rs` and hit the
  unimplemented-trap halt.

PPC:

- `OpenDriver` always returns `openErr` and clears the output refnum
  (`src/systems/macintosh/loader/ppc/dispatch_devices.rs`).
- `Status` returns `openErr`; `CloseDriver`, `KillIO`, `SerReset`, `SerSetBuf`,
  `SerGetBuf`, and `SerStatus` return `notOpenErr` via `UnopenedDriver`.
- `PBControl`/`PBStatus` handle display/sound paths only.

Existing regression guards to preserve:

- `pbopen_synthetic_driver_refnum_supports_read_write_close` in
  `src/systems/macintosh/trap/resource/tests.rs` pins the legacy no-backend
  synthetic behavior (Task-006 also adds
  `serial_unconfigured_synthetic_driver_names_preserve_compatibility` for the
  remaining synthetic serial names).
- `serial_pb_read_async_to_empty_driver_unit_fails_without_completion`
  (formerly `pb_read_async_to_empty_driver_unit_fails_without_completion`)
  pins #7186: async read to negative refnum `-1` returns `badUnitErr` with no
  completion.

## BasiliskII functional target (classic Device Manager API)

### Open and close

- Output open (`.AOut` / `.BOut`) opens the configured host path `O_RDWR`,
  configures raw terminal mode, starts the channel, and returns `noErr`.
  - Missing/unopenable path -> `openErr`.
  - Opening an already-open output driver returns `noErr` without reopening.
- Input open (`.AIn` / `.BIn`) returns `noErr` as a no-op; the shared channel
  becomes usable only after output open.
- `PBRead`/`PBWrite`/`PBControl`/`PBStatus` on a channel whose output is not
  open return `notOpenErr`.
- Closing input is a no-op returning `noErr`; closing output tears down the
  channel and its pending requests.
- BasiliskII Unix does **not** implement in-emulator `portInUse` arbitration.
  Tests must not require `portInUse`/`portNotCf` unless we intentionally add
  ownership semantics beyond BasiliskII. Bad host paths use `openErr`.

### Control codes

BasiliskII Unix supports these guest-visible control calls:

| csCode | Behavior |
| --- | --- |
| 1 | `KillIO`: cancel pending reads with `abortErr` and zero byte count; flush the configured host tty; host flush failure returns `controlErr` |
| 8 | `SerReset`: apply stop bits, parity, data bits, and baud to the opened tty; invalid config returns `paramErr`, host apply failure returns `controlErr` |
| 9 | `SerSetBuf`: returns `noErr`; buffer selection is ignored (no internal guest buffer) |
| 10 | `SerHShake`: apply CTS hardware flow control; unsupported platform or host apply failure returns `controlErr` |
| 11 | `SerClrBrk`: clear the host break; unsupported platform or host failure returns `controlErr` |
| 12 | `SerSetBrk`: assert the host break until cleared; unsupported platform or host failure returns `controlErr` |
| 13 | Set baud word, clamp to supported rate, write actual rate back to `csParam`; host apply failure returns `controlErr` |
| 14, 28 | Apply CTS/DTR handshake flags; unsupported platform or host apply failure returns `controlErr` |
| 16 | Misc options: bit 7 controls `HUPCL`/preserve DTR; host apply failure returns `controlErr` |
| 17, 18 | Assert/negate DTR; unsupported device or host ioctl failure returns `controlErr` |
| 19, 20 | Parity replacement: accepted no-op; `noErr` |
| 27 | Reset channel: flush host input/output; host failure returns `controlErr` |
| 30, 31 | Assert/negate RTS; unsupported device or host ioctl failure returns `controlErr` |
| 115 | 115.2K baud mode; host apply failure returns `controlErr` |
| 230, `'JF'` | 230.4K/high-speed mode; host apply failure returns `controlErr` |
| `'jf'` | Poll-write flag handled in core serial dispatch; `noErr` |
| 15, 21–26, 29, unknown | `controlErr` |

`SerReset` (csCode 8) accepts BasiliskII's config-word values: `stop10`/`stop20`,
no/odd/even parity, 5–8 data bits, and supported baud table entries
(150, 300, 600, 1200, 1800, 2400, 4800, 9600, 19200, 38400, 57600).
Invalid/unsupported combinations return `paramErr`.
On a configured Unix tty, each update starts from live `tcgetattr` state and applies
the changed settings to the opened descriptor, preserving unrelated termios bits.
Host failures and termios readback mismatches return `controlErr`; a readback
mismatch triggers an attempt to restore the prior termios state. Systemless places
`PARENB`/`PARODD` in `c_cflag`, the POSIX termios field; the BasiliskII Unix
implementation writes those parity flags to `c_oflag`. PTY backend tests require
readback to match whenever a control returns `noErr`, and verify unsupported settings
return an error without changing the prior settings.
Apple's `SerSetBrk` keeps the output line in the break state until `SerClrBrk`;
BasiliskII instead sends a timed `tcsendbreak` and implements clear as a no-op.
Systemless uses `TIOCSBRK`/`TIOCCBRK` on Linux to honor Apple's set/clear contract,
and reports `controlErr` where the host backend cannot apply it.

### Status codes

- `csCode 2` (`SerGetBuf`): writes available input count as a long at
  `csParam[0]`. BasiliskII obtains this from the host tty queue (`FIONREAD`);
  with the deterministic test peer it is the queued input byte count.
- `csCode 8` (`SerStatus`): fills `SerStaRec` bytes including `cumErrs`,
  `xOffSent`, `rdPend`, `wrPend`, `ctsHold`, `xOffHold`, `dsrHold`,
  `modemStatus`; clears cumulative errors after reporting.
- `csCode 9`: writes the driver version in the first byte of `csParam`
  (BasiliskII reports `9`; tests should require a defined non-sentinel value,
  not necessarily literal `9` unless we deliberately emulate version 9).
- `csCode 0x8000`: BasiliskII extended version/date response (`csParam` byte
  version plus date words at `+4/+6`).
- `csCode 256` (`kSERDGetDCD`) and unknown status codes: `statusErr`.

### Data path and completions

- `PBRead`/`PBWrite` progress pending requests in per-direction FIFO order.
  Pending reads accumulate host bytes until the head request's full
  `ioReqCount` is available; pending writes retain their unwritten suffix and
  transfer until the full count is written. A successful request completes
  only with `ioActCount == ioReqCount`; partial host progress and
  `WouldBlock`/`Interrupted` are backpressure, not short completions or
  `readErr`/`writErr`.
- Genuine host errors complete with `readErr` / `writErr` and report bytes
  actually transferred so far in `ioActCount` (zero when none were
  transferred).
- Asynchronous requests always queue and return `noErr` with `ioResult = 1`,
  even when immediately satisfiable, preserve the completion pointer, and
  complete exactly once later (callback when nonzero, otherwise final
  `ioResult`/`ioActCount` publication without a callback).
- Synchronous requests complete inline when sufficient buffered input or
  writable output capacity exists (zero-length requests immediately with zero
  count), otherwise enter the FIFO and park guest execution without blocking
  the host emulator thread until completion, error, or abort.
- `KillIO`/`PBControl` csCode 1 on a successful driver control completes all
  pending read/write requests once with `abortErr` and zero count, clears
  pending state, and suppresses late completions. On a host flush failure
  (`controlErr`) the pending queues remain intact and no completions are
  delivered.
- Full-duplex: one pending read and one pending write may progress
  independently on the same channel.
- `SerSetBuf` need not implement a 64-byte guest buffer; do not assert buffer
  capacity or overrun behavior. `SerGetBuf` only needs to report available
  input count.

## Required guest-side test contract

Use a deterministic in-memory peer for unit tests; keep guest memory and
parameter blocks owned by Systemless. Optionally add a Unix PTY integration
test for the actual host adapter.

Required tests:

1. `legacy_unconfigured_serials_keep_existing_synthetic_api`
   - No configured backend: preserve current 68K `.AIn`/`.AOut` behavior.
2. `configured_serial_open_errors_are_documented`
   - Missing/unopenable host path returns `openErr` in D0 and `ioResult`, with
     no usable refnum.
3. `input_open_is_noop_and_io_requires_output_open`
   - `.AIn` open returns `noErr`; read/control/status before `.AOut` open
     returns `notOpenErr`; after `.AOut` open, both sides work.
4. `open_output_twice_returns_noerr_without_reopening`
   - Per BasiliskII behavior; no `portInUse` requirement.
5. `channels_a_and_b_are_independent`
   - Both pairs open; data on A does not appear on B.
6. `ser_reset_accepts_valid_config_and_rejects_invalid`
   - Control 8 with `$CC0A` returns `noErr`; invalid stop/bits/baud returns
     `paramErr`.
7. `ser_set_buf_is_accepted_and_does_not_break_io`
   - Control 9 returns `noErr`; length 0 restore returns `noErr`; subsequent
     reads/status still work.
8. `ser_hshake_and_line_control_codes_return_noerr`
   - Controls 10, 11, 12, 14, 16, 17, 18, 19, 20, 27, 28, 30, 31 return
     `noErr` and leave channel usable.
9. `serial_extended_and_unknown_control_codes_follow_basiliskii`
   - 115, 230, `'JF'`, `'jf'` return `noErr`; 15, 21–26, 29, unknown return
     `controlErr`.
10. `ser_getbuf_reports_available_input`
    - Sentinel replaced with long count; count reflects peer input and drains
      consistently with reads.
11. `ser_status_fills_record_and_tracks_pending_io`
    - Status 8 replaces sentinel bytes; `rdPend`/`wrPend` reflect pending
      requests and clear on completion; cumulative error field clears after
      reporting.
12. `status_version_9_fills_version_field`
    - Status 9 replaces sentinel with defined version byte; status 256/unknown
      return `statusErr`.
13. `pbwrite_delivers_bytes_with_actual_count`
    - Peer receives written bytes; `ioActCount` matches delivered count; error
      returns `writErr` and zero count, not false success.
14. `pbread_returns_delivered_bytes_with_actual_count`
    - Peer-delivered bytes land in guest `ioBuffer`; partial counts allowed.
15. `async_read_completes_exactly_once_on_delivery`
    - Pending state visible before delivery; exactly one completion after;
      no second completion on further pumps.
16. `killio_cancels_pending_io_once`
    - `abortErr`, zero count, exactly one completion, pending flags clear, no
      late completion after delayed peer data.
    - `pbkillio_aborts_pending_68k_serial_read_and_write` covers the 68K
      `$A006` trap with both pending directions on one serial port.
17. `full_duplex_pending_read_and_write_progress_independently`
    - A held write does not prevent a read completion and vice versa.
18. `close_tears_down_channel_and_suppresses_late_completions`
    - Close input/output succeeds; stale refs fail; no late completion.
19. `68k_convenience_routines_route_to_serial_channel`
    - System 7.1 `Serial.h` convenience routines (`SerReset`–`SerStatus`,
      including `SerGetBuf`) are `OSTraps.a`/InterfaceLib glue over
      `_Control`/`_Status`, not separate 68K trap words; tests exercise the
      guest convenience routines through the shared control/status path and
      verify results matching low-level control/status behavior rather than
      expecting dedicated trap-table entries.
20. `ppc_serial_imports_use_serial_channel`
    - PPC opens serial drivers through `OpenDriver` (`PBOpen` remains the
      File Manager path); `Ser*`, `PBControl`/`PBControlSync`/
      `PBControlAsync`, `PBStatus`/`PBStatusSync`/`PBStatusAsync`, `KillIO`,
      and `PBKillIOSync`/`PBKillIOAsync`/`PBKillIOImmed` reach the channel
      with their declared ABIs (including `SerGetBuf`'s `gpr[4]` count
      pointer); no-backend `OpenDriver` `openErr` stays a separate
      compatibility guard.
21. `pipe_command_syntax_is_rejected`
    - A configured path beginning with `|` returns `openErr` and does not spawn
      a shell/child process.
22. `absent_unit_async_read_regression_stays_intact`
    - Preserve #7186 `badUnitErr` + no completion for refnum `-1`.

## Implementation notes

- `FixtureRunnerConfig::serial_port_a` and `serial_port_b` provide the library
  API; the CLI options above configure the same paths in all launch modes.
- Keep the synthetic path when no path is configured; do not make
  `/dev/ttyS0` an implicit default.
- The host adapter opens the configured device path directly; use raw termios
  for serial-like devices and treat an external PTY slave path as a device
  path. Do not implement `|command`, fork, or shell execution.
- Emulator state should own pending read/write requests, cancellation, guest
  buffer copy, parameter blocks, and completion ordering. The backend supplies
  bytes, accepts output, and reports errors/readiness.
- Both 68K and PPC dispatch must share the same channel/state. Isolate serial
  refnums from display/File Manager control handling.
- PPC `SerGetBuf` takes its refnum in `gpr[3]` and count pointer in `gpr[4]`,
  returning the OSErr in `gpr[3]`. PPC `PBKillIOSync`/`PBKillIOAsync`/
  `PBKillIOImmed` use the parameter-block ABI on the serial cancellation
  path; `KillIO` keeps its short-refnum ABI. PPC `PBControlAsync`/
  `PBStatusAsync` are classified distinctly from synchronous control/status
  dispatch.
- Do not assert internal baud/termios settings or DTR/RTS line state in guest
  API tests; only assert guest-visible return codes, counts, bytes, and status
  fields.

## Open decisions on resume

- Whether status `csCode 9` reports BasiliskII's literal `9` or merely a
  defined version byte (tests currently require non-sentinel).
- Whether `SerReset` should accept additional Mac constants (`stop15`,
  `3600`/`7200`/`14400`/`28800`) beyond BasiliskII's Unix table; if broadened,
  document the divergence and update tests.
- Exact `0x8000` extended status handling (mirror BasiliskII or return
  `statusErr`; if mirrored, add tests).
