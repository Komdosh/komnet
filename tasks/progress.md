# Rust migration progress

## Reference and recovery

Work on `codex/rust-migration` from `9777e30471413235f4e1c09dad0b36772ddedaf8`.
Keep the legacy release path on main until all checkpoints pass. All compatibility
tests must use disposable homes with isolated Git settings and local transports.

On 2026-12-15, the latest GitHub release and all five npm packages were 2.0.0.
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
captured, then `cargo run --locked -p komnet-compat -- ledger /path/to/log --partial`
during development. Omit `--partial` for cutover. A passing test name is necessary and
the reviewer must also check that the assertions exercise the old behavior.

## In progress

Native workspace, wire codec, core, client surfaces, package bindings and release tooling.
Use [the checklist](todo.md) for open gates. External CI, mixed-version verification,
independent review, cutover, publication and rollback evidence are pending.

## Wire and release checks

The locked protocol, xtask and compatibility tests passed together. K083–K106 and
K414–K451 have 62 verified Rust selectors. Seven [signed fixtures](../tests/compat/protocol/README.md)
verified both directions at the codec boundary using OpenSSH. The old async verifier
waited for stdin on Node 26.15, so end-to-end old-client signature verification is
still an open gate. The isolated version test exercised manual minor, automatic patch,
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
