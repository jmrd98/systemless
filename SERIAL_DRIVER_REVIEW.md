# Independent read-only review — `feature/serial-driver`

Phase 1 review of branch `feature/serial-driver` at
`3a0c02ec4db3b9835e307817949ed545816dfa4c` (54 commits ahead of
`upstream/master` at `f9d3969dc`). This is a source-review document only:
no implementation, tests, manifests, or documentation other than this file
were modified.

## Working-tree baseline and scope

Initial `git status --short --untracked-files=all` (HEAD `3a0c02ec4`):

```text
?? .omp/HANDOFF.md
?? PRD.md
?? PROGRESS.md
```

`.omp/HANDOFF.md`, `PRD.md`, and `PROGRESS.md` were preserved untouched.
This review was written without reading `.omp/HANDOFF.md`.

Branch scope inspected directly: the 54 commits from `ab5cffdcf` through
`3a0c02ec4`, including `SERIAL_DRIVER.md`, `README.md`, `CONTRIBUTING.md`,
`Cargo.toml`, `.github/workflows/ci.yml`, the 68K trap adapters
(`trap/resource.rs`, `trap/memory.rs`, `trap/serial.rs`), the PPC loader
adapters (`loader/ppc/dispatch_devices.rs`, `dispatch_files.rs`,
`dispatch_imports.rs`, `import_targets.rs`, `loaded_app_callbacks.rs`,
`loaded_app_execution.rs`, `loaded_app_process.rs`), runner lifecycle
(`runner/mod.rs`), process/shared state (`process_context.rs`), CLI wiring
(`bin/systemless.rs`, `bin/desktop/*`), and the serial tests in
`trap/resource/tests.rs`, `trap/serial.rs`,
`loader/ppc/tests/device_manager.rs`, and `runner/tests/serial.rs`.

### Evidence-status discipline

- **Existing test coverage inspected in source:** all test functions cited
  below were read in the current checkout. Their names and file/line
  locations are from source inspection.
- **Historical recorded results:** `SERIAL_DRIVER.md` contains a
  "Verified implementation checkpoint (2026-12-29)" recording earlier
  `cargo build`/`cargo test` results (for example, 9,300 passed library
  tests and 9,381 debug-feature library tests). Those are historical notes in
  that document, not results reproduced here. The checkpoint also predates
  later commits in this branch (including the FIFO, host-control, snapshot,
  async-write, and PBKillIO commits), so the recorded counts cannot be
  assumed to describe this HEAD.
- **Independently observed test execution:** **none**. Per the Phase 1
  doc-only constraint, no `cargo build`, `cargo test`, implementation build,
  or test execution was performed. No runtime behavior is claimed as freshly
  observed. All findings below are source-inspection findings; where a
  conclusion needs a runtime reproducer, that is stated explicitly.
- Apple header/inside-Macintosh facts used for API comparison were read via
  the `macos7_corpus` MCP tools: System 7.1 `Serial.h` (corpus file 38230),
  System 7.1 `OSTraps.a` (corpus file 38892), Universal Interfaces 3.6
  `Serial.h`/`Serial.p` (corpus files 41901/42301), and Inside Macintosh:
  Devices Device Manager reference pages (corpus pages 11339/11340).

## Implementation map

- `SerialDriverState` (`src/systems/macintosh/trap/serial.rs:31-66`) owns two
  `SerialPortState` channels (`.AIn/.AOut` → port 0, `.BIn/.BOut` → port 1),
  a refnum map (`SerialRef { port, side }`), per-port `File`, input queue,
  synthetic output buffer (test mode), pending read queue, pending write
  queue, and a single `read_error` latch.
- 68K entry points: `PBOpen` (`trap/resource.rs:4109-4220`), `PBRead`
  (`resource.rs:4328-4406`), `PBWrite` through the shared `FSWrite` trap
  (`resource.rs:4473-4521`), `PBClose` through `FSClose`
  (`resource.rs:4638-4665`), `PBControl` (`trap/memory.rs:2652-2671`),
  `PBStatus` (`memory.rs:2946-2964`), and `PBKillIO`/`_KillIO`
  (`resource.rs:5200-5216`). 68K `Serial.h` convenience routines are not
  trap words in System 7.1; their `OSTraps.a` glue calls `_Control`/`_Status`
  (corpus file 38892, `SerReset`–`SerStatus`), so the 68K convenience path
  is the PBControl/PBStatus path above.
- PPC entry points: `OpenDriver` and `SerialCompat` convenience imports
  (`loader/ppc/dispatch_devices.rs:90-136`, `ppc_serial_compat` at
  `dispatch_devices.rs:223-327`), `PBControl`/`PBStatus`
  (`dispatch_devices.rs:157-218`), `PBRead`/`PBWrite`/`PBClose`
  (`loader/ppc/dispatch_files.rs:37-145`, `192-213`, `231-276`), and serial
  import classification (`loader/ppc/import_targets.rs:4168-4192`,
  `4248-4255`, `4393-4395`, `4732-4745`).
- Host I/O helpers: termios/config/baud/handshake/break/flush/modem-line
  (`serial.rs:599-836`), non-blocking read (`serial.rs:838-885`), open
  (`serial.rs:887-916`), and `#[cfg]`-gated unsupported stubs.
- Runner polling and completion delivery: 68K slice loop polls
  `serial_poll_host_input`/`serial_poll_host_output` (`runner/mod.rs:7954-7959`)
  and drains `pending_file_completions` via
  `fire_file_completion_callback` (`runner/mod.rs:13578-13610`); PPC polls
  after a native slice (`runner/mod.rs:9464-9465`, methods in
  `loaded_app_callbacks.rs:14-83`) and drains its completion queue
  (`runner/mod.rs:9524-9563`).
- Shared process state: `ProcessFileSystemState::serial_driver`
  (`process_context.rs:1453`) is a `SharedProcessValue`, attached to the 68K
  dispatcher and to PPC `PpcLoadedApp` through `attach_file_system`
  (`process_context.rs:5807-5818`, `loaded_app_process.rs:86-88`).

## Review lenses

### 1. Multiple queued asynchronous reads and writes, including FIFO ordering

- **Queued reads — satisfactory / no defect identified.** `pending_read` is
  a `VecDeque` (`serial.rs:89`, `434-450`); `deliver_input_to_pending_reads`
  drains from the front and completes every request satisfied by the
  available bytes (`serial.rs:478-504`). Both CPU paths have two-read FIFO
  tests: 68K `serial_async_read_completes_once_on_peer_delivery`
  (`trap/resource/tests.rs:14799-14865`) and PPC
  `async_pbread_waits_for_serial_input`
  (`loader/ppc/tests/device_manager.rs:608-709`). Both assert that bytes are
  split `"ab"`/`"cd"`, each PB gets its own count, completions are queued in
  request order, and extra bytes produce no additional completion.
- **Queued writes — missing test.** Writes are also queued FIFO
  (`pending_write: VecDeque` at `serial.rs:90`, `391-405`;
  `poll_pending_write` pops the front at `serial.rs:407-427`), and both CPU
  paths queue multiple async writes without rejecting them. However, neither
  the 68K tests (`trap/resource/tests.rs:14769-14797`,
  `15226-15276`) nor the PPC tests (`device_manager.rs:452-499`,
  `501-606`) submit more than one async write before polling, so FIFO order
  of two or more queued writes is not asserted anywhere.
- **Unbounded queue growth / backpressure interaction — hypothetical
  concern.** The write queue has no cap, and each `serial_poll_host_output`
  call completes at most one write per port (`serial.rs:989-1011`;
  `loaded_app_callbacks.rs:42-62`). With many queued writes the queue drains
  one entry per polling slice. This is not inherently wrong for an
  emulator, but combined with the write-error mapping in lens 3 it can
  amplify backpressure into errors (see lens 3).

### 2. Concurrent full-duplex operation

- **Structure — satisfactory / no defect identified in source.** Reads and
  writes have independent queues (`serial.rs:89-90)`), independent host poll
  entry points (`serial.rs:955-1011`), and independent completion paths: input
  completion only drains `pending_read` (`serial.rs:478-504`) and write
  completion only pops `pending_write` (`serial.rs:407-427`); `status`
  reports `rdPend` and `wrPend` from separate queues
  (`serial.rs:538-552`). Both 68K and PPC cancel both directions together
  (`serial.rs:462-476`).
- **Missing test.** The only tests holding a read and a write simultaneously
  are cancellation tests (`resource/tests.rs:15226-15300`,
  `device_manager.rs:501-606`); they assert both are aborted, not that a
  pending write can remain in progress while a read completes, or vice versa.
  No test exercises independent progress/completion of both directions on
  one open channel.

### 3. Partial transfers, backpressure, and host error propagation

- **Partial writes — satisfactory / no defect identified.** Host writes use
  a single non-blocking `File::write`, return `Ok(actual_count)` for a
  partial write, and the 68K/PPC dispatch paths publish the actual count
  (`serial.rs:375-389`, `407-427`; `trap/resource.rs:4479-4519`;
  `loader/ppc/dispatch_files.rs:107-144`). PTY tests request 1 MiB and
  assert `0 < actual < request`, delivered bytes match, and completions
  carry `noErr` with the partial count:
  `unix_serial_pty_async_write_reports_partial_count`
  (`trap/resource/tests.rs:15182-15222`) and
  `ppc_serial_pty_async_write_reports_partial_count`
  (`device_manager.rs:782-855`).
- **Partial reads — missing test.** `read_host_device` returns whatever a
  single read returned (`serial.rs:838-885`), and
  `deliver_input_to_pending_reads` completes a pending read with
  `pending.count.min(state.input.len())` (`serial.rs:486-501`), which can be
  a partial count. Existing read tests cover exact counts, empty-buffer
  errors, and full FIFO splits, but no test feeds fewer bytes than requested
  to assert a partial read count on either CPU path.
- **Host read error propagation — satisfactory for 68K; missing test for
  PPC.** `read_host_device` classifies `WouldBlock`/`Interrupted` as no data
  and other failures (including a PTY hangup with no `POLLIN`) as errors
  (`serial.rs:838-885`); `read_host_input`/`take_input` latch `readErr`
  (`serial.rs:312-345`). 68K tests cover closed PTY peer → `-19`
  (`trap/resource/tests.rs:15302-15333`) and missing path → `openErr -23`
  (`15019-15033`). PPC has no equivalent closed-peer/read-error or
  open-error PTY test; its host error path is only exercised for write
  `/dev/full` on the 68K side (`15335-15346`). Those PPC error paths are
  source-visible but not independently tested.
- **Host write error propagation — partially satisfactory, with a backpressure
  defect.** `/dev/full` returns `writErr -20` in the 68K test
  (`trap/resource/tests.rs:15335-15346`). However, **actual defect**:
  `write_output` maps every non-`Ok` host write result to `WRITE_ERR`
  (`serial.rs:380-386`), and `poll_pending_write` does the same
  (`serial.rs:410-414`). Because `open_host_device` opens with `O_NONBLOCK`
  (`serial.rs:888-900`), a full host/PTY output buffer yields
  `WouldBlock`/`EAGAIN`; that is backpressure, not a device write failure,
  yet it is reported to the guest as `writErr (-20)` and the queued bytes
  are discarded. The read path explicitly distinguishes `WouldBlock` from a
  read failure (`serial.rs:875-881`); the write path does not. This directly
  undermines the "backpressure" part of this lens. No test sends a write
  while the peer is not draining the PTY.
- **Synchronous empty read — hypothetical concern / documented HLE choice.**
  68K and PPC synchronous `PBRead` with no buffered/available data return
  `readErr (-19)` (`trap/resource.rs:4380-4385`;
  `loader/ppc/dispatch_files.rs:61-65`) rather than blocking. Both paths pin
  this behavior in tests (`trap/resource/tests.rs:14505-14522`;
  `device_manager.rs:441-447`). Inside Macintosh's classic serial driver
  synchronous read is a blocking request; this is a deliberate non-blocking
  HLE contract choice, not a branch defect relative to its own tests, but it
  is a compatibility difference that should stay explicitly documented.

### 4. `KillIO`, close, reopen, and delayed completion behavior

- **68K `PBKillIO` and control code 1 — satisfactory for the tested
  synchronous guest path.** `PBKillIO` (`trap/resource.rs:5200-5216`) routes
  open serial refs through `serial_control(..., 1, ...)`, which calls the
  driver control and cancels both pending queues (`serial.rs:924-951`);
  `PBControl` code 1 routes through the same helper
  (`trap/memory.rs:2652-2670`). `serial_control` queues `abortErr (-27)`
  completions with `ioActCount = 0` (`serial.rs:940-948`). Tests cover
  code-1 cancellation of queued reads and writes and status clearing:
  `serial_killio_cancels_pending_read_once`
  (`trap/resource/tests.rs:14867-14922`),
  `pbkillio_aborts_pending_68k_serial_read_and_write` (`15226-15300`), and
  `unix_serial_pty_async_write_reports_wrpend_and_killio_aborts`
  (`15130-15180`). Inside Macintosh: Devices says `PBKillIO` does not
  support asynchronous requests (corpus page 11340), so sync-only routing is
  appropriate; `KillIO(refNum)`'s `OSTraps.a` glue issues `_KillIO`
  (corpus file 38892 lines 1459-1471).
- **PPC `PBControl` code 1 — actual defect.** The PPC `PBControl` serial
  branch calls `serial_driver.with_mut(|driver| driver.control(...))`
  directly (`dispatch_devices.rs:170-186`) instead of the cancellation-aware
  `serial_control` helper used by 68K. A PPC guest issuing `PBControl` with
  `csCode = 1` gets the flush/noErr path but pending reads and writes are
  **not** cancelled and remain in the queues. The PPC convenience `KillIO`
  import does cancel (`dispatch_devices.rs:245-261`), so only the
  `PBControl`/`KillIO`-control-code path is affected; no test covers PPC
  `PBControl` code 1.
- **KillIO error-path inconsistency — actual defect.** 68K `serial_control`
  cancels pending I/O whenever control code 1's result is not
  `NOT_OPEN_ERR` (`serial.rs:933-937`), including a `controlErr` returned
  when the host `tcflush` fails (`serial.rs:213-218`). PPC `KillIO` cancels
  only when the control result is exactly `0` (`dispatch_devices.rs:247-254`).
  Thus on a host flush failure, 68K aborts the queues and PPC leaves them
  pending. The source paths disagree on a guest-visible edge case and no
  test exercises a failing flush.
- **Close with pending work — mostly satisfactory; missing 68K/pending-write
  test.** `close_ref` returns `(false, [])` for an unknown ref, removes the
  ref, and when closing an output side clears `output_open`, drops `file`,
  clears input/read error, and returns both pending read and write entries for
  abort completion (`serial.rs:348-373`). 68K `FSClose` queues `abortErr`
  completions (`resource.rs:4643-4656`); PPC `PBClose`
  (`dispatch_files.rs:192-213`) and `CloseDriver`
  (`dispatch_devices.rs:236-243`) do the same. Existing tests cover PPC
  close with a pending read (`device_manager.rs:118-176`, `179-246`) and 68K
  close teardown without pending requests (`resource/tests.rs:14924-14962`).
  No test closes a channel with a pending **write**, and no 68K test closes a
  channel with any pending request.
- **Reopen and open-count lifecycle — actual defect (source-evident) and
  missing tests.** `open_channel` treats a second output open as `noErr`
  without reopening (`serial.rs:169-171`), and both CPU paths allocate a new
  refnum and insert another `SerialRef` (`trap/resource.rs:4182-4204`;
  `dispatch_devices.rs:100-112`). `close_ref` then removes the refnum and,
  for any output-side close, clears `output_open`/`file` for the whole port
  (`serial.rs:348-355`). There is no open count or remaining-ref check: if a
  guest opens `.AOut` twice and closes one ref, the other still-open ref is
  left on a closed channel. The required contract behavior "open output
  twice returns noErr without reopening" is implemented, but close/reopen
  and double-open/close-once behavior are not tested (`open_output_twice`
  and `close_tears_down...` style coverage is absent for double-open).
- **Delayed completion suppression — satisfactory / no defect identified.**
  Cancellation and close drain the pending queues before any late peer data
  arrives, so subsequent `deliver_input_to_pending_reads` has nothing to
  complete. Tests verify no completion after KillIO and that a later
  `serial_receive_input` returns 0 with an empty completion queue
  (`resource/tests.rs:14898-14920`, `14954-14958`; PPC `killio` test
  `device_manager.rs:586-596`). The PTY write/KillIO test also verifies a
  later `serial_poll_host_output` returns 0 (`resource/tests.rs:15292-15297`).

### 5. Exactly-once completion and guest buffer lifetime

- **Single-completion queues — satisfactory / no defect identified in
  source.** Pending reads are popped once per satisfied request
  (`serial.rs:486-501`); pending writes are popped once
  (`serial.rs:407-427`); cancellation/close drains and empties queues
  (`serial.rs:462-476`, `348-373`). FIFO tests assert exact completion
  queues and no duplicate completion on further input
  (`resource/tests.rs:14799-14865`; `device_manager.rs:608-709`). Both
  runner completion drains pop the queue entry once (68K
  `runner/mod.rs:13583-13590`; PPC `runner/mod.rs:9524-9563`); the 68K path
  writes `ioResult` before optionally invoking the completion procedure.
- **Guest buffer lifetime — satisfactory / no defect identified for buffered
  paths.** Pending writes copy guest bytes into `SerialPendingWrite.bytes`
  when the request is queued (`trap/resource.rs:4479-4488`;
  `dispatch_files.rs:104-112`), so the guest may reuse the source buffer.
  Pending reads retain only the guest buffer address/count until data
  arrives, then write bytes at completion (`serial.rs:478-504`;
  `trap/serial.rs:1015-1038`; `loaded_app_callbacks.rs:64-82`), matching the
  documented contract that the guest buffer must remain valid until
  completion. No code holds a borrowed guest memory slice across dispatch.
- **PPC async-read immediate completion — actual defect.** The PPC read path
  treats a non-NIL `ioCompletion` as its async indicator and, whenever data
  is immediately available (or the request is zero bytes), completes
  synchronously and then clears `pb + 12` (completion address) in the
  `!pending` branch (`dispatch_files.rs:50-89`). The loader's
  `PBReadAsync` post-processing only queues a completion when
  `memory.read_u32_be(pb + 12)` is nonzero (`loaded_app_execution.rs:2623-2637`),
  so an asynchronous PPC `PBReadAsync` that is satisfied from buffered data
  returns synchronously with no completion callback, unlike the 68K path
  which always queues a completion for an async read with bytes available
  (`trap/resource.rs:4386-4399`). No PPC test covers `PBReadAsync` when
  input is already buffered. This is also recorded under lens 8.
- **End-to-end callback delivery — missing test.** Serial tests inspect
  `pending_file_completions` directly (for example
  `resource/tests.rs:14794-14797`, `14841-14848`;
  `device_manager.rs:489-498`); no serial test drives the runner's
  `fire_file_completion_callback`/PPC completion-callback loop to observe a
  guest completion procedure. The generic File Manager completion machinery
  is exercised elsewhere, but the serial-specific ioResult publication and
  callback path is not covered end to end.

### 6. Status record layout and pending-operation reporting

- **Layout and guard bytes — satisfactory / no defect identified.** Status
  code 8 writes the eight-byte BasiliskII/`serial_defs.h` payload in order
  `cumErrs, xOffSent, rdPend, wrPend, ctsHold, xOffHold, dsrHold,
  modemStatus` (`serial.rs:538-552`; layout confirmed against BasiliskII
  `src/include/serial_defs.h:191-200`). 68K `PBStatus` copies twelve bytes in
  and out, so trailing bytes are preserved; the test asserts the first eight
  and preserved guard bytes (`resource/tests.rs:14641-14666`). PPC `PBStatus`
  copies twelve bytes similarly (`dispatch_devices.rs:197-215`), guard-tested
  at `device_manager.rs:296-369`; PPC `SerStatus` writes exactly the public
  six-byte `SerStaRec` and guard-tests bytes 6–15 (`dispatch_devices.rs:307-325`,
  `device_manager.rs:348-369`). Low-level status code 2 (`serGetBuf`) writes
  the count as a big-endian long at `csParam[0..4]` with host `FIONREAD` plus
  buffered bytes (`serial.rs:516-536`), tested on 68K for synthetic and PTY
  input (`resource/tests.rs:14628-14639`, `15348-15378`).
- **Version fields — satisfactory in driver; missing PPC test for one
  variant.** Status code 9 writes version 9 and code `0x8000` writes version
  9 plus date `0x1997/0x0616`, preserving reserved bytes
  (`serial.rs:554-562`); 68K tests cover both
  (`resource/tests.rs:14668-14696`). PPC `PBStatus` code 9 is covered
  (`device_manager.rs:248-294`) but PPC `0x8000` is not.
- **Pending reports — satisfactory / no defect identified.** `rdPend` and
  `wrPend` come from the non-empty pending queues (`serial.rs:543-544`) and
  are tested before/after delivery and cancellation on 68K
  (`resource/tests.rs:14816-14864`, `14960-14973`, `15260-15298`) and PPC
  (`device_manager.rs:661-704`, `586-606`).
- **Cumulative error/modem-line fields — deliberate scope exclusion / known
  limitation.** `cumulative_errors` is initialized and cleared but never
  assigned from read/write errors (`serial.rs:88`, `541-550`); xOffSent,
  ctsHold, xOffHold, dsrHold, and modemStatus are written as zero
  (`serial.rs:542-549`). BasiliskII's `serial_unix.cpp` likewise only clears
  `cum_errors` and never assigns it during normal operation, and physical
  modem-line semantics are explicitly out of scope in `SERIAL_DRIVER.md`
  (`Out of scope`). This is a deliberate partial status implementation rather
  than an unnoticed layout defect, but guests expecting `cumErrs` or live
  modem lines should be told these fields remain zero.

### 7. Actual host effects of serial configuration and control operations

- **Termios configuration/baud/handshake/HUPCL/flush — satisfactory / no
  defect identified in source and direct-driver tests.** `update_host_termios`
  reads live termios, applies the mutation, verifies readback, and restores
  the original state on failure (`serial.rs:599-647`). `apply_host_config`
  validates stop/parity/data/baud ranges and applies CSTOPB/CSIZE/parity/
  INPCK/speed (`serial.rs:687-737`, using `c_cflag` parity bits rather than
  BasiliskII's `c_oflag` typo, documented in `SERIAL_DRIVER.md`); baud code
  13 clamps and writes the actual value back (`serial.rs:257-268`,
  `568-579`); handshake sets/clears `CRTSCTS` (`743-768`); HUPCL toggles
  (`770-779`); flush uses `tcflush(TCIOFLUSH)` (`805-812`). Direct driver
  PTY tests verify `CS8`, `CSTOPB`, parity, `INPCK`, speeds 9600/19200/
  115200/230400, `CRTSCTS`, rollback on CS6/parity rejection, HUPCL, and
  flush (`serial.rs:1121-1261`).
- **Break and modem-line effects — missing test.** Linux `TIOCSBRK`/
  `TIOCCBRK` and `TIOCMBIS`/`TIOCMBIC` paths are implemented
  (`serial.rs:782-835`) and non-Linux returns `Unsupported` → `controlErr`.
  The direct-driver tests do not exercise codes 11/12 or 17/18/30/31, so the
  actual host effect (or documented `controlErr`) is not covered by any
  test. There is also no end-to-end guest dispatch test asserting that a 68K
  or PPC control reaches a host PTY termios effect; the dispatch tests use
  `enable_for_test()` with no host `File` (`resource/tests.rs:14564-14575`;
  `device_manager.rs:857-951`), while the host-effect tests call
  `SerialDriverState::control` directly.
- **Initial open configuration vs BasiliskII — hypothetical concern.**
  `open_host_device` applies `cfmakeraw` and `HUPCL` (`serial.rs:887-907`)
  but `open_channel` does not read the guest low-memory serial configuration
  word or apply `config` on open (`serial.rs:165-187`); BasiliskII
  `SerialOpen` reads `0x1fc + (port & 2)` and calls `configure(config)` on
  open (`BasiliskII/src/serial.cpp:53-77`, `serial_unix.cpp:176-196`).
  The branch contract only specifies raw termios on open, so this is a
  documented/contract-level difference rather than a violation of
  `SERIAL_DRIVER.md`; it remains a compatibility question for guests that
  rely on the initial low-memory configuration.
- **Platform-specific behavior — deliberate architecture scope.** Break and
  modem-line ioctls are Linux-only; other Unix targets return
  `controlErr` capabilities (`serial.rs:797-803`, `831-836`). Handshake
  likewise is Linux-only (`serial.rs:750-767`). This is explicit in source
  and consistent with the branch's "unsupported platform returns controlErr"
  contract.

### 8. Consistency between 68K and PowerPC dispatch and convenience APIs

- **68K convenience traps are library glue, not trap words — documentation
  clarification / no source defect.** System 7.1 `Serial.h` defines
  `SerReset`, `SerSetBuf`, `SerHShake`, `SerSetBrk`, `SerClrBrk`,
  `SerGetBuf`, `SerStatus` as InterfaceLib/`OSTraps.a` routines that build a
  parameter block and call `_Control`/`_Status` (corpus file 38892 lines
  618-752). The branch's 68K trap dispatch has no separate serial
  convenience trap words; the 68K convenience path works through
  `PBControl`/`PBStatus` (`memory.rs:2652-2671`, `2946-2964`). The
  `SERIAL_DRIVER.md` test-contract item "68k_convenience_traps_route..."
  should be corrected to refer to low-level PBControl/PBStatus coverage (or
  an OTraps-style library fixture), not an unimplemented 68K trap table
  entry.
- **PPC `SerGetBuf` signature — actual defect.** System 7.1 `Serial.h`
  (corpus file 38230) and Universal Interfaces 3.6 `Serial.p`/`Serial.h`
  (corpus files 42301/41901) declare
  `OSErr SerGetBuf(short refNum, long *count)`; the System 7.1 `OSTraps`
  implementation on 68K likewise writes the count through the pointer and
  returns `OSErr` (corpus file 38892 lines 713-730). The PPC convenience
  implementation ignores `gpr[4]` (the count pointer), reads status code 2,
  and returns the count in `gpr[3]` as the function result
  (`dispatch_devices.rs:296-305`). The PPC test asserts `gpr[3] == 3`
  (`device_manager.rs:925-932`), encoding the wrong ABI. A PPC guest using
  the documented InterfaceLib call will receive a count/error-code confusion
  in `r3` and an unwritten `*count`. This is the clearest functional defect
  in the convenience layer.
- **PPC `PBRead` async decision — actual defect.** 68K determines
  asynchronous `PBRead` from the trap variant (`resource.rs:4233-4238`).
  PPC `PBRead`/`PBReadSync`/`PBReadAsync` all map to the same target
  (`import_targets.rs:4739-4741`) and `ppc_serial_pb_read` has no symbol
  argument; it treats a nonzero `pb + 12` (`ioCompletion`) as the async
  switch (`dispatch_files.rs:37-89`, especially `61-73`). PPC `PBWrite`
  correctly receives `binding.symbol_name == "PBWriteAsync"`
  (`dispatch_files.rs:92-115`, `268-275`). Consequences: a synchronous
  `PBReadSync` whose reused parameter block has a nonzero stale
  `ioCompletion` queues a pending read instead of completing/erroring
  synchronously, and an asynchronous `PBReadAsync` with buffered data
  completes synchronously and clears `pb + 12` so no completion callback is
  queued (see lens 5). No test covers either case.
- **PPC async read/write error-result differences — actual defect.** For an
  async write to a not-open channel, 68K sets `ioResult = 1` (in progress)
  and queues an `-28` completion (`resource.rs:4493-4514`), while PPC
  `ppc_serial_pb_write` writes `ioResult = -28` and queues a completion with
  return 0 (`dispatch_files.rs:118-140`). For an async read with a host read
  error, 68K queues a completion with the error and returns 0/in-progress
  (`resource.rs:4348-4360`), while PPC clears `pb + 12`, returns the error
  synchronously, and relies on the generic `PBReadAsync` post-processing
  (`loaded_app_execution.rs:2623-2637`) which cannot queue a callback once
  `pb + 12` has been cleared. These are source-visible CPU-path divergences;
  no PPC test covers async read/write error cases.
- **PPC `PBKillIO*`/async-control imports — unverified scope question, not a
  confirmed defect.** 68K `PBKillIO` (`$A006`) is wired to serial
  cancellation (`resource.rs:5200-5216`), and PPC has the convenience
  `KillIO` import (`import_targets.rs:4172-4174`); `import_targets.rs` has
  no mapping for `PBKillIOSync`, `PBKillIOAsync`, or `PBKillIOImmed`.
  Universal Interfaces 3.6 header comments list `PBKillIOSync`,
  `PBKillIOAsync`, and `PBKillIOImmed` with "Non-Carbon CFM: in InterfaceLib
  7.1 and later" and 68K `ONEWORDINLINE`/`INLINE` trap spellings (`Devices.h`
  corpus file 41684 lines 1372–1414; `Devices.p` corpus file 42109 lines
  1091–1128). The obsolete two-argument `PBKillIO(paramBlock, async)`
  declaration, by contrast, is explicitly marked "Non-Carbon CFM: not
  available" and is only a C macro in the Universal Interfaces header
  (`Devices.p` 42109 lines 1184–1192; `Devices.h` 41684 line 1479). This
  review did **not** inspect an actual PPC InterfaceLib export table or a
  PPC guest call site, so the header comments do not establish that a CFM
  symbol is exported or that PPC guests require these imports; it should
  therefore not be counted as an actual missing mapping without that evidence.
  The same caution applies to `PBControlAsync`/`PBStatusAsync`: they are
  mapped to the synchronous dispatch arms (`import_targets.rs:4250-4255`;
  `dispatch_devices.rs:157-218`) and do not queue a completion, but an actual
  PPC caller/availability check is needed before treating that as a defect.
- **PPC `PBOpen` does not share the 68K PBOpen serial branch — missing
  test / scope question.** 68K `PBOpen` handles both VFS files and configured
  serial driver names (`resource.rs:4178-4214`). PPC `PBOpen` goes only to
  file-manager `ppc_pb_open` (`dispatch_files.rs:539-553`), while serial
  opening is provided by the separate InterfaceLib `OpenDriver` import
  (`dispatch_devices.rs:90-126`). This is defensible for CFM because
  `OpenDriver` is the separate Device Manager export, but the contract lens
  says "OpenDriver / PBOpen" for both CPUs; the intended PPC PBOpen behavior
  should be documented and tested rather than left implied.
- **Unconfigured port behavior is intentionally CPU-asymmetric.** 68K
  unconfigured `.A*` retains the legacy synthetic-driver refnum path
  (`resource.rs:4205-4214`, pinned by
  `pbopen_synthetic_driver_refnum_supports_read_write_close`
  `resource/tests.rs:7644-7671`); PPC unconfigured `OpenDriver` returns
  `openErr` and clears the out-refnum (`dispatch_devices.rs:119-126`, pinned
  by `open_driver_reports_open_err_and_clears_the_output_refnum`
  `device_manager.rs:66-84`). This split is documented in `SERIAL_DRIVER.md`
  and is deliberate compatibility behavior; it is not a defect against the
  stated contract.
- **Cross-CPU close-error code — minor consistency issue.** PPC
  `CloseDriver` on an unknown/already-closed ref returns `notOpenErr (-28)`
  (`dispatch_devices.rs:230-243`; tested twice-close at
  `device_manager.rs:239-244`) while 68K `PBClose` on an unknown ref returns
  `rfNumErr (-51)` through the shared File Manager close path
  (`resource.rs:4657-4666`). The contract only says stale refs fail; the
  differing codes are an untested cross-CPU inconsistency.

### 9. Snapshot and process lifecycle behavior

- **Detached `SerialDriverState` snapshot — satisfactory / no defect
  identified, covered by one direct test.** `SerialDriverState::clone`
  replaces each port with `snapshot_clone`, clearing `file`, `output_open`,
  pending queues, and `read_error`, clearing `refs`, and retaining
  `configured`, `device_path`, `config_word`, `baud_rate`, buffered
  input/output, and cumulative errors (`serial.rs:69-75`, `118-133`).
  `detached_configured_clone_reopens_backend_before_io`
  (`serial.rs:1101-1118`) verifies a detached clone fails write/read until
  reopened, then works over the configured PTY. `SharedProcessFileSystem`
  clone routes through `ProcessFileSystemState::clone` and therefore through
  `SerialDriverState::clone` (`process_context.rs:3624-3627`,
  `5758-5762`).
- **Process file-system attach does not merge `serial_driver` — actual
  source gap / hypothetical runtime impact.** `ProcessFileSystemState`'s
  `merge_from` handles files, writable refs, pending completions, working
  directories, stdio streams, VFS records, and resource manager, but never
  touches `serial_driver` (`process_context.rs:1560-1666`). `attach_to`
  then replaces the source handle with the target handle
  (`process_context.rs:5807-5818`). In the normal runner order this happens
  to preserve the 68K dispatcher's configured driver because the PPC adapter
  starts from `ppc_initial_process_file_system()` (default, unconfigured)
  and later shares the target handle; however, any serial state or
  configuration placed on a PPC process file system before attachment is
  silently dropped. There is no test asserting 68K/PPC shared serial state
  across real `attach_file_system`.
- **Detached VFS snapshot drops serial state — hypothetical concern /
  missing test.** `ProcessFileSystemState::detached_vfs_snapshot` creates a
  fresh default state and copies only VFS/resource fields
  (`process_context.rs:1689-1707`), leaving `serial_driver` at default.
  `FixtureRunner::switch_to_launched_application` rebuilds the runner with a
  new config that copies `serial_port_a`/`serial_port_b`
  (`runner/mod.rs:4324-4325`) and re-applies them in
  `new_with_file_system` (`runner/mod.rs:2215-2220`), so configured paths
  survive an app switch, but open refs, pending I/O, and the detached
  driver's buffers do not. This may be intended for a new application
  process, but it is untested and should be an explicit lifecycle decision.
- **Completion queue lifecycle — satisfactory / no defect identified in
  source.** `serial_driver` and `pending_completions` are separate shared
  values; cancellation/close pushes abort completions into the process
  completion queue, and detached snapshots start with empty completion
  queues. The only missing piece is an integration test across an app switch
  or snapshot restore.

### 10. Unconfigured-port behavior and optional Unix backend isolation

- **Feature isolation — satisfactory / no defect identified.** `serial-unix
  = ["dep:libc"]` (`Cargo.toml:78`); `libc` is an optional Unix normal
  dependency (`Cargo.toml:119-120`) and all `libc` uses in production serial
  code are `#[cfg(all(unix, feature = "serial-unix"))]` or Linux-specific
  `cfg` (`serial.rs:214-294`, `519-534`, `599-916`). The non-feature
  `open_host_device` returns `Unsupported` (`serial.rs:911-916`), so a
  configured path fails cleanly rather than reaching Unix APIs. The Unix
  dev-dependency `libc = "0.2"` (`Cargo.toml:165-166`) is test-only and does
  not affect normal dependency isolation; `SERIAL_DRIVER.md` records this as
  intentional. README documents the opt-in behavior (`README.md:393-397`),
  CLI validation rejects path arguments without the feature
  (`src/bin/systemless.rs:483-493`, `4689-4694`), and tests cover CLI
  parsing/validation (`src/bin/systemless.rs:5475-5510`) and desktop
  propagation (`5895-5911`). CI enables `serial-unix` in both library and
  desktop suites (`.github/workflows/ci.yml:118-130`).
- **Unconfigured port behavior — satisfactory / no defect identified.**
  `configured_name` returns `None` unless a path was configured
  (`serial.rs:152-155`); 68K keeps the legacy synthetic driver path, while
  PPC retains its documented `openErr` compatibility guard (see lens 8).
  Runner config defaults both paths to `None` (`runner/mod.rs:1809-1831`);
  `configure_serial_port_paths` only installs `Some` paths
  (`runner/mod.rs:2176-2189`), and both `new_with_file_system` and app
  switches apply configured paths (`runner/mod.rs:2215-2220`, `4324-4325`).
  `FixtureRunnerConfig` integration is tested for path application and
  missing-path `openErr` (`runner/tests/serial.rs:5-28`).
- **Pipe-command rejection — missing test.** `open_channel` rejects any
  configured path beginning with `|` with `openErr` before calling
  `open_host_device` (`serial.rs:172-176`), satisfying the no-shell-execution
  contract, but no test covers the rejection (the required contract test
  `pipe_command_syntax_is_rejected` is absent from the repository). This is
  a straightforward missing regression test, not a source defect.
- **Unconfigured synthetic contract coverage — limited.** The 68K synthetic
  guard test covers `.ain` only (`resource/tests.rs:7644-7671`), not
  `.AOut`/`.BIn`/`.BOut`, and there is no separate test asserting that a
  configured path rejects before opening when the feature is disabled
  (`open_host_device` stub path is exercised only indirectly by unit tests
  with `enable_for_test`). This is a narrow missing-test gap rather than a
  source defect.

## Duplication, complexity, and architecture-specific observations

- **68K/PPC serial glue duplicates semantics with divergent edge cases.**
  `trap/serial.rs:955-1038` (68K polling/completion helpers) and
  `loaded_app_callbacks.rs:14-83` (PPC equivalents) duplicate host-input
  polling, pending-read delivery, and pending-write completion; dispatch
  logic is separately reimplemented in `resource.rs`/`memory.rs` and
  `dispatch_devices.rs`/`dispatch_files.rs`. The duplication has already
  produced concrete differences: PPC `PBControl` code 1 does not cancel,
  PPC KillIO cancellation is gated differently on control errors, PPC
  `PBRead` uses `ioCompletion` rather than the import variant to decide
  async, and PPC async read/write error `ioResult` differs from 68K. A
  focused refactor (not a rewrite) is justified: move the CPU-independent
  request/completion rules into `SerialDriverState` helper methods returning
  typed outcomes, and have both adapters translate memory/parameter-block
  access into those calls. The memory-bus types differ (`MacMemoryBus` vs
  `PpcSectionMem`), so a shared trait may be more machinery than needed; the
  minimum is shared result-shaping helpers plus explicit tests on both CPU
  paths.
- **Test-only synthetic branch inside production serial state.** The
  `output: Vec<u8>` buffer and the `device_path.is_none()` synthetic branches
  in `write_output`/`poll_pending_write` (`serial.rs:87`, `375-388`,
  `407-419`) are reachable in non-test builds only if `configured` is true
  while `device_path` is `None`; production `configure_port_path` always
  sets a path (`serial.rs:157-163`), and `enable_for_test` is the only
  setter that creates the pathless state (`serial.rs:592-597`). This is
  low-risk, but the test mode could be made explicit (test-only enum/peer
  backend) so production code does not carry an unreachable synthetic-output
  branch.
- **Architecture-specific host behavior is localized and deliberate.**
  Linux break/modem-line ioctls and Linux handshake are isolated behind
  `cfg` (`serial.rs:743-835`); non-Linux platforms return `controlErr` via
  `Unsupported`. `apply_host_config` deliberately uses POSIX `c_cflag`
  parity bits instead of BasiliskII's `c_oflag` parity bug (`serial.rs:712-734`),
  and `SERIAL_DRIVER.md` records that divergence. No cross-platform rewrite
  is warranted; the missing piece is test coverage for the Linux-only paths.
- **Open/ref tracking complexity.** `SerialRef` records `side`, but data
  operations only use `reference.port` (`trap/resource.rs:4331-4406`,
  `4473-4521`; `dispatch_files.rs:37-145`); direction is not enforced and
  repeated opens have no open-count state (see lens 4). If classic Device
  Manager open-count semantics are required, a per-port output open count (or
  refcount derived from `refs` by side) is a concrete, small fix; it does not
  require an architecture move.

## Four assessment sections

### 1. What is already complete and satisfactory

- Shared per-port serial state with `.AIn/.AOut` and `.BIn/.BOut` mapping,
  configuration-by-path, configured-vs-unconfigured separation, and optional
  `serial-unix` isolation are in place and directly inspected
  (`serial.rs:31-198`, `Cargo.toml:78`, `119-120`).
- 68K PBOpen/Read/Write/Close/Control/Status/PBKillIO route configured serial
  refs to the shared driver, and PPC OpenDriver/PBRead/PBWrite/PBClose/
  PBControl/PBStatus/convenience imports route to the same state
  (`resource.rs:4178-4214`, `4328-4406`, `4473-4521`, `4638-4665`,
  `5200-5216`; `memory.rs:2652-2671`, `2946-2964`;
  `dispatch_devices.rs:90-327`; `dispatch_files.rs:37-145`, `192-213`,
  `231-276`).
- FIFO queued asynchronous reads with multi-request split and exactly-once
  completion are implemented and tested on both CPU paths; cancellation and
  close drain both pending queues and suppress late completions
  (`serial.rs:434-504`, `462-476`, `348-373`; tests cited in lenses 1, 4, 5).
- Partial-write actual counts, 68K/PPC PTY round trips, `/dev/full`
  `writErr`, closed-PTY `readErr`, missing-path `openErr`, and status
  layout/guard bytes are covered by source-inspected tests (lenses 3, 6).
- Host termios configuration/baud/handshake/HUPCL/flush effects with readback
  verification and rollback are implemented and directly tested on Linux PTYs
  (`serial.rs:599-836`, `1121-1261`).
- CLI path validation, runner configuration propagation, `serial-unix`
  feature gating, README documentation, and CI feature-enabled test steps are
  present (`systemless.rs:408-420`, `483-493`, `4689-4694`;
  `runner/mod.rs:1809-1831`, `2176-2220`; `README.md:393-397`;
  `.github/workflows/ci.yml:118-130`).
- Detached `SerialDriverState` snapshots drop the host `File`/open state and
  reopen the configured backend, with a direct PTY test (`serial.rs:69-75`,
  `118-133`, `1101-1118`).

### 2. What remains defective or insufficiently verified

**Actual defects (source-visible):**

1. PPC `SerGetBuf` implements the wrong ABI: it returns the count in `r3`
   and ignores the caller's `count *` pointer instead of returning `OSErr`
   and writing the long count (`dispatch_devices.rs:296-305`); the PPC test
   asserts the wrong result (`device_manager.rs:925-932`). Apple System 7.1
   and Universal Interfaces 3.6 both specify `OSErr SerGetBuf(short,
   long *)`.
2. PPC `PBRead`/`PBReadSync`/`PBReadAsync` async detection uses a nonzero
   `ioCompletion` field rather than the import symbol
   (`dispatch_files.rs:37-89`), and asynchronous PPC reads with immediately
   available data clear `pb + 12` and complete without queuing the requested
   callback (`dispatch_files.rs:75-88`; `loaded_app_execution.rs:2623-2637`).
   This also makes sync reads with stale nonzero `ioCompletion` hang as
   pending.
3. PPC `PBControl` code 1 bypasses pending-I/O cancellation
   (`dispatch_devices.rs:180-181` vs `serial.rs:931-938`), and PPC `KillIO`
   only cancels when the host flush result is exactly `0`
   (`dispatch_devices.rs:247-254`), whereas 68K cancels on any non-
   `NOT_OPEN_ERR` result. Host flush failure therefore produces divergent
   guest-visible state.
4. Host write backpressure is misclassified as a hard write error:
   non-blocking `WouldBlock`/`EAGAIN` from `File::write` maps to
   `WRITE_ERR (-20)` in both synchronous and queued paths
   (`serial.rs:375-389`, `407-427`), unlike the read path's explicit
   `WouldBlock` handling (`serial.rs:875-881`). Queued bytes are discarded
   instead of remaining pending/backpressured.
5. Repeated output opens are not reference-counted: open-twice returns
   `noErr` and allocates a second ref (`serial.rs:169-171`;
   `resource.rs:4182-4204`; `dispatch_devices.rs:100-112`), but closing
   either output ref clears `output_open`/`file` for the entire port
   (`serial.rs:348-355`), leaving the other ref on a closed channel.
6. PPC async read/write error completion behavior diverges from 68K:
   PPC async write to a not-open port writes `ioResult = -28` and queues a
   return-0 completion (`dispatch_files.rs:118-140`), while 68K writes
   in-progress `1` (`resource.rs:4493-4514`); PPC immediate read errors clear
   the completion pointer (`dispatch_files.rs:85-88`), preventing the generic
   `PBReadAsync` callback path from firing, while 68K queues the error
   completion (`resource.rs:4348-4360`).

**Missing tests / insufficient verification:**

- Multiple queued asynchronous **writes** FIFO ordering (both CPUs) — no test.
- Full-duplex independent progress/completion of one pending read and one
  pending write (both CPUs) — only joint cancellation is tested.
- Partial read counts (68K and PPC).
- Open output twice (`noErr`, no reopen), close-then-reopen, and
  double-open/close-once lifecycle.
- Close with pending write (and 68K close with pending read/write) and
  delayed completion after close.
- Pipe-command (`|...`) rejection as `openErr` (implemented at
  `serial.rs:172-176`, but no test).
- PPC host error propagation (`openErr`, `readErr`, `writErr`), PPC status
  `0x8000`, and PPC status unsupported codes.
- Host break/modem-line control effects and end-to-end guest dispatch to a
  host PTY termios effect.
- Runner integration: a real 68K/PPC shared-channel test (including
  `attach_file_system`), and end-to-end serial completion-callback delivery
  through `fire_file_completion_callback`/PPC callback loop.
- Unverified PPC import availability/async-control contract: no InterfaceLib
  export table or PPC call site was inspected to establish whether
  `PBKillIOSync`/`PBKillIOAsync`/`PBKillIOImmed` are actually exported for
  CFM or whether `PBControlAsync`/`PBStatusAsync` callers require queued
  completions (the latter are currently mapped to synchronous arms).
- PPC `PBReadAsync` with data already available (the defect above is
  untested); PPC `PBReadSync` with nonzero `ioCompletion`.

**Historical-only verification:**

- The recorded build/test counts in `SERIAL_DRIVER.md` are not independent
  evidence for this HEAD and predate several later commits. No fresh
  `cargo test` or runtime check was performed here.

### 3. What changes are necessary to reach a usable milestone

1. Fix PPC `SerGetBuf` to the documented `OSErr SerGetBuf(short, long *)`
   ABI (`dispatch_devices.rs:296-305`) and replace the incorrect PPC assertion
   (`device_manager.rs:925-932`) with pointer/out-value plus `noErr` checks.
2. Fix PPC `PBRead` async handling to use the imported symbol/variant (as
   PPC `PBWrite` already does), preserve `pb + 12` and queue a completion for
   every `PBReadAsync` completion path (including buffered data and immediate
   errors), and align async error `ioResult`/return behavior with the 68K
   contract (`dispatch_files.rs:37-89`, `118-140`;
   `loaded_app_execution.rs:2623-2637`; compare `resource.rs:4348-4360`,
   `4493-4514`).
3. Route PPC `PBControl` code 1 through cancellation and make KillIO
   cancellation independent of a flush failure on both CPUs (share one
   `serial_control`-style helper or equivalent; `dispatch_devices.rs:180-181`,
   `247-254`; `serial.rs:924-951`).
4. Treat host non-blocking write `WouldBlock`/`Interrupted` as backpressure
   rather than `writErr` (`serial.rs:375-389`, `407-427`), with a defined
   queueing/retry or zero-progress rule and a peer-not-draining test.
5. Add output open-count/refcount handling so closing one of two open output
   refs does not tear down the shared channel (`serial.rs:348-373`), or
   explicitly document and test the single-open contract if open-count
   semantics are intentionally out of scope.
6. Add the missing contract regressions listed above, prioritizing pipe
   rejection, multiple async-write FIFO, full-duplex independent completion,
   close/reopen/delayed completion, PPC host errors, and real 68K/PPC shared
   runner/callback integration.
7. Verify against a real PPC InterfaceLib export table and/or PPC guest call
   site whether `PBKillIOSync`/`PBKillIOAsync`/`PBKillIOImmed` and
   `PBControlAsync`/`PBStatusAsync` are actually used and require queued
   completions; only then decide and document any mapping changes.

### 4. What can reasonably be deferred

- `cumErrs` accumulation and live CTS/DSR/modem-line reporting in status code
  8: currently zero and aligned with BasiliskII's unused `cum_errors` field;
  physical modem-line semantics are explicitly out of scope in
  `SERIAL_DRIVER.md`. Defer unless a guest requirement appears.
- Applying the low-memory initial serial configuration word on `OpenDriver`
  / `PBOpen` (BasiliskII `SerialOpen` behavior): current contract only
  requires raw mode on open; defer and document the difference.
- Non-Linux break/handshake/modem-line capabilities: intentionally return
  `controlErr`; no portability rewrite needed.
- Refactoring the duplicated 68K/PPC polling adapters into shared helpers:
  recommended for maintainability and to prevent recurrence of the
  divergences above, but it can follow the correctness fixes and does not
  require rewriting the host backend or memory-bus architecture.
- Process-switch preservation of open serial refs/pending requests across
  `detached_vfs_snapshot`: currently path configuration is re-applied on the
  new runner; preserving guest open state across application switches can be
  decided separately.
- Performance tuning of per-slice polling and one-write-per-poll drainage:
  correctness of backpressure and completion must be settled first.
- Direction enforcement for read/write through `.AIn` vs `.AOut` refs and the
  PPC `PBOpen` driver-lookup scope question: document or defer until a guest
  requires the restriction.

## Verification status for this task

Doc-only verification commands run for this review:

- `test -s SERIAL_DRIVER_REVIEW.md` — **PASS** (non-empty file).
- `git status --short --untracked-files=all` — before staging/commit:
  `?? .omp/HANDOFF.md`, `?? PRD.md`, `?? PROGRESS.md`,
  `?? SERIAL_DRIVER_REVIEW.md`; after commit only the three pre-existing
  untracked entries remain (`.omp/HANDOFF.md`, `PRD.md`, `PROGRESS.md`).
- `git diff --name-only; git diff --cached --name-only` — unstaged diff
  empty; after staging only `SERIAL_DRIVER_REVIEW.md` was staged (committed
  alone as `docs(serial): add independent serial driver implementation
  review [Task-001]`).
- `git diff --name-only 3a0c02ec4..HEAD -- src tests Cargo.toml Cargo.lock
  .github README.md SERIAL_DRIVER.md` — printed no paths (the task commit
  adds only `SERIAL_DRIVER_REVIEW.md`).
- `git merge-base --is-ancestor 3a0c02ec4 HEAD && git log --oneline
  3a0c02ec4..HEAD --name-only` — ancestry check passed; the only path in the
  range is `SERIAL_DRIVER_REVIEW.md`.
- **No `cargo build`/`cargo test` or implementation execution was run.**
  Consequently, every defect classification above is a source-inspection
  finding, and the historical test counts in `SERIAL_DRIVER.md` remain
  historical notes only.
