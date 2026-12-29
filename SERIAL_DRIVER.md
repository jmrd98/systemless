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
  - `OpenDriver` / `PBOpen`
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
  synthetic behavior.
- `pb_read_async_to_empty_driver_unit_fails_without_completion` pins #7186:
  async read to negative refnum `-1` returns `badUnitErr` with no completion.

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
| 1 | `KillIO`: flush output/input and wait for pending I/O; pending requests finish with `abortErr` and zero byte count |
| 8 | `SerReset`: configure stop bits, parity, data bits, baud; invalid config returns `paramErr` |
| 9 | `SerSetBuf`: returns `noErr`; buffer selection is ignored (no internal guest buffer) |
| 10 | `SerHShake`: apply handshake flags; `noErr` |
| 11 | `SerClrBrk`: no-op `noErr` |
| 12 | `SerSetBrk`: assert break (`tcsendbreak`); `noErr` |
| 13 | Set baud word, clamp to supported rate, write actual rate back to `csParam`; `noErr` |
| 14, 28 | Handshake with DTR/RS-232 option; `noErr` |
| 16 | Misc options: bit 7 controls `HUPCL`/preserve DTR; `noErr` |
| 17, 18 | Assert/negate DTR; `noErr` |
| 19, 20 | Parity replacement: accepted no-op; `noErr` |
| 27 | Reset channel: flush; `noErr` |
| 30, 31 | Assert/negate RTS; `noErr` |
| 115 | 115.2K baud mode; `noErr` |
| 230, `'JF'` | 230.4K/high-speed mode; `noErr` |
| `'jf'` | Poll-write flag handled in core serial dispatch; `noErr` |
| 15, 21–26, 29, unknown | `controlErr` |

`SerReset` (csCode 8) accepts BasiliskII's config-word values: `stop10`/`stop20`,
no/odd/even parity, 5–8 data bits, and supported baud table entries
(150, 300, 600, 1200, 1800, 2400, 4800, 9600, 19200, 38400, 57600).
Invalid/unsupported combinations return `paramErr`.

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

- `PBRead`/`PBWrite` issue one host read/write per request; completion reports
  the actual byte count, which may be less than `ioReqCount` for a partial host
  read/write.
- Read/write errors complete with `readErr` / `writErr` and zero byte count.
- Asynchronous requests complete exactly once; callers must not rely on
  `ioActCount` changing before completion.
- `KillIO` before completion returns `abortErr` with zero byte count, clears
  pending state, and suppresses late completions.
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
17. `full_duplex_pending_read_and_write_progress_independently`
    - A held write does not prevent a read completion and vice versa.
18. `close_tears_down_channel_and_suppresses_late_completions`
    - Close input/output succeeds; stale refs fail; no late completion.
19. `68k_convenience_traps_route_to_serial_channel`
    - All Serial.h convenience traps return results instead of
      `UnimplementedTrap`, matching low-level control/status behavior.
20. `ppc_serial_imports_use_serial_channel`
    - `OpenDriver`, `Ser*`, `PBControl`, and `PBStatus` reach the channel;
      no-backend `OpenDriver` `openErr` stays a separate compatibility guard.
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
