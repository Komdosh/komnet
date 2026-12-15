# Rust migration progress

## Reference and recovery

The migration started on `codex/rust-migration` from
`9777e30471413235f4e1c09dad0b36772ddedaf8`. All compatibility
tests must use disposable homes with isolated Git settings and local transports.

At baseline on 2026-12-15, the latest GitHub release and all five npm packages were 2.0.0.
[Reference metadata](../tests/compat/reference.json) pins both revisions and the
checksums of the four downloaded archives, checksum file, installer and five npm
tarballs. All checksums matched. The arm64 macOS binary reported 2.0.0 on a PATH
without Node. The two Mach-O builds declare macOS 13.5. Both Linux ELF files reference
glibc symbols through 2.28. These are binary requirements, not tests of those OS versions.
Baseline npm metadata declares Node 24+ without OS, CPU or libc filters. Preserve the
Unix installations including musl until the package tests establish a narrower limit.

To reproduce, clone the full history with tags in a temporary directory, check out the
reference revision detached and run `pnpm install --frozen-lockfile`. In a clean temporary
HOME with GIT_CONFIG_GLOBAL=/dev/null and GIT_CONFIG_NOSYSTEM=1, redirect `pnpm verify`
to a file. An archive alone fails K103 because it lacks the Git history. With the full
clone, formatting, lint, build and all 451 tests in 89 suites passed in the reference run
(102079 ms for node:test, no skips). From this checkout run
`cargo run --locked -p komnet-compat -- legacy /path/to/log` to check the suite and case
names. That check passed. Run `cargo test --locked --workspace --all-features` with output
captured, then `cargo run --locked -p komnet-compat -- ledger /path/to/log`.
All 451 mappings are mandatory. A passing test name is necessary and
the reviewer must also check that the assertions exercise the old behavior.

## Status

All 69 [checklist items](todo.md) are complete. [Komnet 2.1.0](https://github.com/Komdosh/komnet/releases/tag/v2.1.0)
shipped on GitHub, npm and the MCP Registry. See the [publication evidence](#publication-evidence)
and [next release rehearsal](#next-release-rehearsal). Earlier entries record
the checks and issues as they occurred.

## Wire and release checks

The locked protocol, xtask and compatibility tests passed together. K083–K106 and
K414–K451 have 62 verified Rust selectors. Seven [signed fixtures](../tests/compat/protocol/README.md)
verified both directions at the codec boundary using OpenSSH. The old async verifier waits for stdin on Node 26.15. The
reference parser and OpenSSH verify the reverse direction without modifying old code.
A separate process check uses the unmodified published sender and Rust receiver,
then removes the signer and requires an explicit verification warning. The isolated version test exercised manual minor, automatic patch,
docs-only no-op, breaking stop and recovery from version drift. It does not establish
the GitHub workflow or registry behavior.

## Native direct mode

A fresh export of the protocol and core passed formatting, strict Clippy and locked
workspace tests. The partial ledger verified 278 cases including 240 new core selectors.
Tests used isolated homes, OS processes and real temporary Git remotes. Coverage includes
signed and unsigned transports, concurrent writers, remote failure, exact completion,
approvals, collaborative work and interrupted seal recovery. Tests also cover pre-boot
PID reuse with a controlled boot time and with a real timestamp predating system boot.

The first black-box run redirected only the executable in a temporary reference build.
113 of 114 original CLI and MCP checks passed. The one failed fixture simulated a reboot
by monkey-patching Node uptime. Native processes query the OS directly. Keep that legacy
test intact through cutover and exercise the native case with pre-boot lock timestamps.

Mixed-client comparison exposed two differences. Read and write the shared machine marker
as a v1 envelope. Verify the original signed bytes before trimming the final whitespace in
the inbox as the reference Git reader does. Send and live reads preserve the file newline.
Approval records and configuration remain outside the transport. Keep the candidate isolated
from main until the full release gates are green.

## Clients and migration safety

In the combined local run 509 Rust tests passed with no ignored tests. The ledger
verified 451 of 451 selectors. The parallel reference run matched all 451 case names
and passed 89 suites with no skips. The original CLI, daemon, MCP and editor tests have native replacements.
Additional tests cover two-network watch, quiet idle timeout, pre-boot locks, missing
signing keys, unsupported cache rebuilds, simultaneous filtered receipts, history limits,
and malformed, changed and deleted files. Real webhook tests use a local endpoint.

The four process combinations (2.0.0 and the candidate in either role) passed direct,
IPC and MCP exchanges, same-base push contention and interrupted seal resumption.
The stopped-process upgrade and rollback fixture retained queued work, approvals,
policy, pending and completed IDs. Repeat the matrix after sealing changes with
`cargo run --locked -p komnet-compat --example interop -- <archive> <binary>`.

Independent review identified risks around interrupted initialization, compatible
caches missing metadata, duplicate grants, receipt publication and cursor advancement.
Regression tests passed after repairs. A detached worktree now keeps unpublished raw
seal data out of main. All 34 seal tests then passed, including
recovery of interrupted legacy merges with independently advancing main.

The public npm export comparison matched 252 names across five libraries with Node 24
and 26. The strict declaration fixture compiled. A supplementary run of 83 original
tests against installed bindings passed. Tests that replace private methods of the old
implementation require native fault injection instead. A release-only macOS loader
failure was caught by the pack step. Preserving the Mach-O symbol table for the add-on fixed the load failure. The optimized
module passed local registry installs on macOS arm64 with Node 24.24 and 26.15, including
all five imports, declarations, the three executable names and omitted optional packages.

## Platform verification and follow-up

[PR 35](https://github.com/Komdosh/komnet/pull/35) keeps release automation inactive on
the branch. The [first CI run](https://github.com/Komdosh/komnet/actions/runs/49498718335)
caught a Linux ARM64 ShellCheck diagnostic and a container directory ownership issue on
both Alpine runners. Use an explicit directory rejection and have the runner create
the npm output directory. Both glibc npm architectures passed. A clean Alpine ARM64
container also passed the full installed registry exercise locally.

The refreshed process matrix verified the exact MCP schema and stopped-home round trip,
including raw merge interruption recovery tests in core. Mixed-client reply budgets
passed default and configured limits, active task exemptions and human reset in both
directions. The old Claude gateway watcher cannot unpack the 2.0.0 inbox envelope.
The old-host exercise therefore also inspected the pending item explicitly. Native
watching emitted metadata automatically. Both directions delivered the gateway reply.

Checks on the npm boundary caught missing delegation to caller-provided Git runners
and loss of JavaScript regular expression options. Verify the packed callbacks on
Node 24 and 26 with isolated homes. Preserve Git command rollback tests, caller
overrides and safe handling of text in both the scanner and send path.

## Second comparison and candidate checks

The [second hosted run](https://github.com/Komdosh/komnet/actions/runs/49501193234)
passed every legacy matrix cell. Both Linux hosts reproduced an interrupted IPC read.
A deterministic reader also failed before the fix. The client now retries reads until
the same deadline without repeating the write. All 26 daemon cases passed locally.
A clean macOS build exposed malformed Mach-O symbol tables on a release proc macro
with Apple linker 27200. Explicitly disable stripping for libraries and limit it to the CLI.
The pinned ShellCheck download avoids building Haskell dependencies on macOS Intel.

The live lock test starts two writers from different versions against one disposable
home, holds the first inside Git and checks both commit order and the remote history.
It passed in both directions. The signed delivery and changed-signer controls passed.
The native add-on now preserves custom runner, merge, compare-and-swap, fetch and
room policy callbacks. The original fault-injection tests exercise the supplied methods.
All nine targeted recovery tests passed, including lost acknowledgments and interleaving.

An isolated Rust-only checkout rejected push-triggered release before the first Rust tag.
A simulated dispatch created a 2.1.0 bundle with the changed lockfile and passed version
checks. The release sandbox exercised atomic refs, negative controls, unpublished draft
recovery, interruption after seven npm writes, conflict rejection, MCP readback and
the next automatic patch. Independent review identified and verified repairs for
draft visibility, predecessor checks, preflight integrity and pre-draft tag recovery.
Hosted checks, cutover and publication remain pending.

## Rust-only cutover

The [third dual comparison](https://github.com/Komdosh/komnet/actions/runs/49502988497)
uses the unchanged reference on the same base. The candidate removes all 107 TypeScript
sources and tests, six JavaScript scripts, root workspace tooling and temporary partial
verification mode. Every native job now requires all 451 test selectors and checks the Git
index. All 40 release tooling tests passed, including a planted, tracked legacy script.
ShellCheck and actionlint passed against the activated workflows. The local Rust-only
2.1.0 rehearsal passed 451/451 on arm64 macOS and produced a single executable archive.
Publication remains on hold pending full comparison, independent review and hosted checks.

## Independent cutover review

- A network created with a nested name in 2.0.0 blocked access to every network in the
  same home. The new mixed-version fixture checks the nested and sibling networks in
  both clients, compares status and verifies that the configuration bytes remain intact.
  Only validated relative components are accepted.
- The project-bound watcher stayed on its project after a concurrent default change.
  Tests with the released and candidate clients against a Rust daemon agreed. The
  unbound client still follows the new default.
- Packed Node 24 and 26 tests cover the stable daemon shutdown promise, explicit stop,
  IPC stop and cancellation of a pending client request on close.
- A single failed Git blob read caused both versions to advance past a valid question.
  A two-room test now forces that failure in the second room. Rust returns an error
  without committing either cursor. The retry reported both questions once. Six
  migration tests passed, including the independent malformed-content case.
- A 2.0.0 macOS receiver timed out on a signed message from a 2.0.0 sender as well as a
  Rust sender. Rust recovered and verified both. The old receiver limitation and
  upgrade order are documented in the [upgrade guide](../docs/design/10-distribution.md).
- The first hosted service exercise replaced a running Rust service with another Rust
  installation. The final job also starts with the verified 2.0.0 executable and checks
  the new process ID after each replacement. Only disposable hosted accounts run it.

## Cross-platform results and service upgrade retry

The [third comparison](https://github.com/Komdosh/komnet/actions/runs/49502988497)
at `9275e956feaedf09f9bb821cd8e569c301b164b7` passed 451/451 on each of four
reference jobs and all four independent Rust jobs through packaging and mixed-client
checks. Rechecking the downloaded reference transcripts by test and suite name gave
89 suites and zero skips in each. Both Linux service runs and container introspection
passed. All six npm targets passed installed consumers on Node 24 and 26, and the
eleven downloaded package checksums matched.

Both macOS jobs started a launchd service but failed to replace it. A stand-in launchctl
reproduced a busy label on the first bootstrap after bootout. Retrying only bootstrap,
with a ten-second limit on replacement, passed the reproduction. The
[follow-up comparison](https://github.com/Komdosh/komnet/actions/runs/49507264672)
adds a 2.0.0 service before the two Rust installs. Keep the service gate open until
both systems complete that sequence.

The additional two-room retry test also blocks the Markdown staging directory after
the Git fault. Only after both recover does the new transaction commit the inbox,
room heads and health data. Both questions arrive, the files exist and a repeated
sync delivers zero new items. An explicit project path now takes precedence over
the host directory. The four direct/daemon and bound/unbound combinations passed with
a real MCP child. A delayed request split within a UTF-8 character previously ended
the embedded server with EAGAIN. It now completes and the process exits cleanly at EOF.

## Production candidate

The [service upgrade run](https://github.com/Komdosh/komnet/actions/runs/49507264672)
passed all four reference suites, all four Rust ledgers, all six npm targets and
Linux service replacement. Both macOS CPUs ran three distinct service processes
(2.0.0, Rust, Rust replacement). Both runners checked the launchd label while
unregistration was still pending after the socket disappeared. The candidate now
requires unit removal, socket removal, process exit, supervisor deregistration and
a second successful uninstall. Recheck those conditions in the Rust-only matrix.

A combined socket test now holds a wait open during a second request. The npm
client and daemon backend correlate concurrent replies by ID, retire expired
requests, cancel outstanding waits on close and retain the selected network.
Tests passed on packed Node 24 and 26 with normal release settings. A separate
19-wait disconnect saturated every handler and the reader queue and left a stale
session. The regression failed after 30 seconds before the repair, then passed.
Independent review cleared all reported findings through `7c40801`.

The license gate checks complete reviewed expressions, including the CC0-1.0
manifest and license of notify 8.2.2. Negative controls rejected missing, unknown
and combined unreviewed licenses. A local rehearsal at `9e4651c` confirmed the
push hold, all eleven manual release edits and the bundle. Keep main on hold
until the hosted Rust candidate and the main-branch dry run have passed.

## Final review and registry isolation

The main branch was still `9777e30471413235f4e1c09dad0b36772ddedaf8` and the
latest stable release was still 2.0.0 at the final comparison. The four reference
transcripts in the dual matrix had no missing or unexpected case names. The
Rust-only checkout contains no tracked JavaScript or TypeScript sources.

A clean 2.1.0 rehearsal passed both Rust ledgers and the mixed-client suite.
Its unpinned `npx komnet mcp` check then reported 2.0.0 from a pre-existing global
installation, despite an isolated HOME. The check now selects an empty npm prefix.
The original tarballs passed with the corrected consumer on Node 24 and 26.
A separate final review through `571f67d` covered the service check, licenses,
registry isolation and workflow handoff. No blocking findings remained.

All six proposed npm platform names and the five existing package versions were
available for 2.1.0. The publishing environment provided the expected secret name.
This checks configuration only. Successful publication and registry readback must
establish effective write permission for each new name.

### Timing investigation

Three successive hosted arm64 macOS comparisons measured median send plus sync
of 944 → 557, 746 → 530 and 486 → 729 ms. The same runs measured one three-message
seal each at 1809 → 2167, 1556 → 1884 and 1840 → 2214 ms. All pairs are 2.0.0 → Rust.
A separate local run instrumented the same interop fixture with a Git command
counter. Between consecutive steady-state message commits, calls increased from
33 to 35, still with one push and one fetch. Sealing increased from 89 to 143 Git
calls, including additional lease, ancestry and worktree checks. Both performed
seven pushes. Retain recovery and ownership checks despite the observed macOS cost.
No quiet interval fetched or committed. Compare uninstrumented timings on the
same runner, since invoking a wrapper changes process costs.

## Rust-only matrix

The [Rust-only run](https://github.com/Komdosh/komnet/actions/runs/49510837937)
at `60ba4eb456f8ef9a227db60e2ca55080bac14b3e` passed 526 native tests per target
and mapped 451/451 cases on each. Both CPUs on each OS successfully started the
released 2.0.0 service, installed and replaced Rust, then removed the service twice.
The macOS checks observed launchd deregistration. Linux checked the systemd user unit.
The six npm targets passed their Node 24 and 26 consumers. The eleven downloaded
tarballs matched SHA-512. Candidate jobs had read-only permissions. GitHub reported
no branch rules or required reviews on main. No repository controls were changed.

## G6 and merge

A fresh clone of `571f67d1dfa6de279517a1bfb7d45a8b9c924287` rehearsed the hold
and manual 2.1.0 bump with an empty build target and a disposable home. The
Node-free run passed 526 tests. The full workspace passed 528. Both verified
451 unique selectors for 451 cases. All five package consumers passed on Node
24.24.0 and 26.15.0. All four old and new client combinations passed CLI, MCP,
socket, terminal, concurrent push and seal recovery checks. The stopped-process
upgrade and downgrade preserved pending and completed IDs, local approvals,
unsent changes, identities and the interrupted seal.

Only checklist and evidence changes followed before [PR 35](https://github.com/Komdosh/komnet/pull/35).
The [final PR run](https://github.com/Komdosh/komnet/actions/runs/49516205205)
passed all 15 jobs on `8659a343cc7ab5b155247057acd5f7074158516c` after retrying an
unallocated macOS runner. Main at `0e0a46b4b70f91e3adae9649f19c1ad3e817ea4b`
had the identical tree. [Main CI](https://github.com/Komdosh/komnet/actions/runs/49522632314)
passed all 15 jobs. [Auto Release](https://github.com/Komdosh/komnet/actions/runs/49522632322)
explicitly held the first Rust version. The push created no tag or publication.

The [first manual dry run](https://github.com/Komdosh/komnet/actions/runs/49522753455)
produced candidate `afc12aba59b212f4de48d4c87ffe5ac8ee5fb92a`, tree
`0c4a9f4aaabed8588c8e597efb293dbc72b55115`, with exactly the eleven rehearsed
edits and identical release notes. The packed libraries from this run also passed
local Apple Silicon tests on Node 24 and 26 against the module built from its bundle.

The first hosted dry run was rejected. An unallocated macOS runner was retried
and then exposed an intermittent failure in `mismatched_daemon_identity_and_stale_version`.
On macOS, setting a receive timeout after a peer sent its last bytes and closed
returned OS error 22, masking the response. A socket-pair regression failed
deterministically with the old read. Waiting for readiness and draining the queued
bytes with a nonblocking receive passed the same test. The existing deadline still
applies across fragments and interrupted reads. The client never resends the request.
The failed run created no release or tag. Use a new dry run from the corrected main.

The fix passed 29 daemon unit tests, 24 CLI daemon tests and all six version
integration tests on arm64 macOS. The original CLI failure also passed in a
separate focused run. Independent review found no blocking issue.

## Corrected candidate

[PR 41](https://github.com/Komdosh/komnet/pull/41) added the socket fix and a
regression that reads the reply seven bytes at a time after the peer has closed.
The [PR run](https://github.com/Komdosh/komnet/actions/runs/49536972632)
passed 15/15 jobs at `b91f6e60a98fced36b9841cb8652fcfb6800b031`. GitHub cancelled
the first Apple Silicon native job before allocating a runner. Its
[retry](https://github.com/Komdosh/komnet/actions/runs/49536972632/job/152531465605)
passed the original CLI case, the added test, all 451 mappings and the launchd
lifecycle. No failing assertion was waived.

A fresh local 2.1.0 rehearsal passed 527 native tests, all four client pairings,
interrupted sealing, signature verification, writer lock contention and the
same-home upgrade and downgrade. An app update interrupted the subsequent full
workspace run. Restarting that check on the same isolated revision passed 529
tests and all 451 selectors. Node 24.24.0 and 26.15.0 passed all five consumers.

The merged revision `ff2fa96bec59414ab98b92da2ffcea838b9ab0c1` matched the
PR tree. [The push](https://github.com/Komdosh/komnet/actions/runs/49544669041)
held publication. The [corrected dry run](https://github.com/Komdosh/komnet/actions/runs/49544777715)
produced `70975a706bdb57a25487df14e23ab2bccb0e8238` with tree
`9f564d63be416ef0a8822d29b62798fbc6447628`. The tree, eleven-file patch and
release notes matched the corrected local rehearsal exactly.

[Corrected main CI](https://github.com/Komdosh/komnet/actions/runs/49544669006)
passed all 15 jobs. GitHub's first upload of the dry run's Intel macOS npm package
failed with `ENOTFOUND` before an artifact existed. Retrying that job completed
the upload, Node 24 and 26 checks and npm assembly. All four native runs passed
527 tests and verified 451/451 mappings. All four downloaded archive digests
and eleven npm SHA-512 digests matched. The dry run skipped tagging and publication.

[Production](https://github.com/Komdosh/komnet/actions/runs/49551895884)
prepared commit `53d509c94f96a9e9f2ce0094bb697940e1c3e7e8` from the same
base. Comparing both Git bundles showed no content differences. The release
notes and version patch were byte-for-byte identical.

### Performance on the production build

Each cell shows the published 2.0.0 control followed by Rust 2.1.0 on the same
hosted runner. The interop harness used disposable local Git remotes. Launch
is the median of five new CLI processes, direct delivery the median of three
sends plus sync. Startup measures one send through daemon startup and inbox staging.
Sealing measured a single three-message batch. Times are milliseconds.

| Runner | Launch | Direct delivery | Startup delivery | Seal |
| --- | ---: | ---: | ---: | ---: |
| Linux x64 | 76.00 → 0.94 | 314 → 95 | 333 → 111 | 464 → 352 |
| Linux arm64 | 48.73 → 0.71 | 212 → 66 | 227 → 75 | 345 → 256 |
| macOS x64 | 154.14 → 10.06 | 1135 → 800 | 1247 → 1206 | 2734 → 3651 |
| macOS arm64 | 77.66 → 5.75 | 709 → 615 | 803 → 751 | 1704 → 2040 |

| Runner | Archive bytes | Idle RSS in MiB | Sampled CPU % | Quiet polls |
| --- | ---: | ---: | ---: | ---: |
| Linux x64 | 47,692,969 → 3,767,081 | 71.09 → 9.71 | 1.53 → 0 | 2 → 1 |
| Linux arm64 | 47,429,066 → 3,523,364 | 70.03 → 8.27 | 0.98 → 0 | 2 → 2 |
| macOS x64 | 46,698,828 → 3,554,783 | 62.13 → 5.63 | 0.03 → 0.05 | 2 → 1 |
| macOS arm64 | 45,157,356 → 3,299,821 | 74.73 → 7.96 | 0.30 → 0 | 2 → 1 |

RSS is the median and CPU the mean of four `ps` samples five seconds apart.
Zero denotes a rounded observation. None of the eight quiet intervals fetched
or committed. These short measurements show the cost of the macOS seal checks
discussed above. They do not predict hosted Git latency or long-term CPU usage.

## Publication evidence

[The stable GitHub release](https://github.com/Komdosh/komnet/releases/tag/v2.1.0)
and the annotated tag both identify `53d509c94f96a9e9f2ce0094bb697940e1c3e7e8`.
Each of the four native jobs passed 527 tests and verified 451 mappings. All six
npm platforms passed installed consumers on Node 24 and 26. The four public
archives, installer and [checksum file](https://github.com/Komdosh/komnet/releases/download/v2.1.0/SHA256SUMS)
matched the original production artifacts byte for byte.

| v2.1.0 archive suffix | SHA-256 |
| --- | --- |
| darwin-arm64.tar.gz | `fcd4612be3ae6ce2e639f66cbe1284dfd7241de54745541a7a20184f43581c79` |
| darwin-x64.tar.gz | `e69e817157c0711d78e94bd564a009d924b2442bf18e2e09aac29b8917a62d95` |
| linux-arm64.tar.gz | `6ab690691b40eb6b6f0b092804fa446089400da23e5aec5b13a3387c98f6587c` |
| linux-x64.tar.gz | `0c2d7342078cd585abf2df09ed1c872fd9edb50d0923566f2e0a76f8dd354bbf` |

The public pinned and latest installers yielded identical arm64 macOS executables.
The pinned source installer built from the public tag with locked dependencies.
Both the downloaded and source-built executables passed two-home delivery,
exact receipts, MCP stdio, daemon IPC, concurrent pushes and interrupted seal
recovery. The installed command passed `doctor` in a configured disposable home.
The production job exercised both archive selectors on Linux x64.

npm accepted the first two platform packages under `staging` and reported that
processing would continue. The original sixty-second readback window expired.
Before resuming, each published tarball and its SHA-512 integrity matched the
original run. npm also assigned `latest` to those previously unused names.
Recovery reused the original run and tag throughout.

The first Linux x64 GNU package took 12 minutes 14 seconds from the temporary
registry entry to the visible version. Follow-up `8ddb7a1` extends the registry
readback window for future versions.
It leaves the tagged workflow and published bytes unchanged. The regression
first failed against the shorter wait. The passing fixture verifies 645 seconds
of simulated delay, a separate 900-second timeout with no promotion, and
recovery without duplicate writes. All six version tests, ShellCheck and
actionlint passed. Independent review found no blocking issue.

### Registry verification

The six platform packages under `@komnet/` were `komnet-darwin-x64`,
`komnet-darwin-arm64`, `komnet-linux-x64-gnu`, `komnet-linux-x64-musl`,
`komnet-linux-arm64-gnu` and `komnet-linux-arm64-musl`. Those six and
`@komnet/protocol`, `@komnet/core`, `@komnet/daemon`, `@komnet/mcp` and
[komnet](https://www.npmjs.com/package/komnet/v/2.1.0) all became readable
at 2.1.0. Each accepted upload outlasted the original one-minute readback.
Before each retry the downloaded bytes and SHA-512 matched the verified package.
Attempts 3 and 11 stopped with HTTP 403 while resolving the latest GitHub
installer. Both stopped before the npm step and passed on a new runner.

`npm audit signatures` verified registry signatures and provenance for all eleven
packages. The five public consumer suites passed with registry installs on
arm64 macOS using Node 24.24.0 and 26.15.0. In a separate disposable home,
the npm `komnetd` launcher started a daemon and `komnet-mcp` connected to it
over IPC. The stdio client saw 18 tools and three resources. The daemon
stopped cleanly and removed its socket.

[Attempt 14](https://github.com/Komdosh/komnet/actions/runs/49551895884/attempts/14)
completed publication. All 17 required jobs passed. The two optional rebuilds
were unnecessary because the original run supplied verified artifacts.
Both release record digests matched the downloaded build. All eleven npm
`latest` selectors returned 2.1.0 and each registry tarball matched the original.
An unpinned global npm install reported 2.1.0 and the five pinned imports exposed
252 exports in total. The [MCP Registry entry](https://registry.modelcontextprotocol.io/v0.1/servers/io.github.Komdosh%2Fkomnet/versions/2.1.0)
was active and latest. In an isolated project, `npx komnet mcp` initialized at
2.1.0 and returned 18 tools and three resources.

An additional fresh install encountered GitHub's anonymous API limit when
looking up the latest version. The authenticated GitHub CLI lookup and
the explicit `--version v2.1.0` path both worked. The resulting binaries
were identical. Pin the version when the anonymous lookup is unavailable.

### Next release rehearsal

The isolated clone of the shipped tag had no Git remote and allowed file
transports only. Running the push handler against the release commit produced
no new release. A tested installer error message change committed as `fix:`
selected 2.1.1. While npm was processing, the continuity check rejected
preparation before creating a bundle or modifying any version file.

Once the completion record was public, the same commit passed the same
handler. The 2.1.1 bundle contained the expected eleven version edits.
All version sites agreed, the notes contained the fix and the changelog
compared v2.1.0 to v2.1.1. A documentation commit produced no release.
A breaking change required explicit selection and a manual 2.2.0 dry run
passed. The fixture created no public tag or package.

For a local downgrade, follow the [rollback instructions](../docs/design/10-distribution.md#upgrade-and-rollback)
and pin 2.0.0. Stop writers and retain the whole home, approvals, messages,
unpublished commits and transport history.
