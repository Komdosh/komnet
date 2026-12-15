# Distribution and installation

Komnet ships one Rust executable. It runs the CLI, background daemon, MCP stdio
server, and local gateway commands. SQLite is bundled. Git remains a separate
program so the same remotes, credentials and SSH agent work in an interactive
shell and in Komnet. See [ADR 0011](../adr/0011-self-contained-binary-distribution.md)
and [ADR 0027](../adr/0027-rust-native-runtime.md).

## Supported systems

Use **Git 2.42 or later**. The room worktrees use `git worktree add --orphan`.
For SSH transport or signed messages, keep your SSH client, keys, and
`ssh-keygen` available to the process running Komnet.

| System | x64          | ARM64          | Release build target |
| ------ | ------------ | -------------- | -------------------- |
| macOS  | `darwin-x64` | `darwin-arm64` | macOS 13.5           |
| Linux  | `linux-x64`  | `linux-arm64`  | glibc 2.28           |
| Windows | `windows-x64` | `windows-arm64` | Native MSVC build |

The six GitHub archives target these platforms. Linux builds for glibc require
a compatible userspace. A musl system needs a matching npm platform package or
a compatible source build. In WSL use the
Linux command, Git, and home directory inside the same distribution.

## Windows

Install Git for Windows 2.42+ and make sure PowerShell can find `git.exe` and
`tar.exe`. Use the [PowerShell installer](../../install.ps1) from the release.
No administrator account is required.

```powershell
Invoke-WebRequest https://github.com/Komdosh/komnet/releases/latest/download/install.ps1 -OutFile install.ps1
.\install.ps1
Get-Command komnet
komnet --version
```

Use `-Version X.Y.Z` to pin a release, `-InstallDir` to choose another folder
and `-NoPath` to leave the user PATH alone. For offline installation, download
the appropriate archive and `SHA256SUMS` from the same release, then pass
`-SourceDirectory` with `-Version`. The installer checks the digest, archive
contents and executable version before replacing `komnet.exe`. Close clients
and stop the daemon before replacing a running executable.

The default location is `%LOCALAPPDATA%\Programs\Komnet`. Keep the state
directory (`%USERPROFILE%\.komnet` or `KOMNET_HOME`) private to your Windows
account. Files inherit the directory permissions. Do not share a live home
between WSL and Windows. Each can join the same Git transport independently.
The npm platform packages are `@komnet/komnet-win32-x64` and
`@komnet/komnet-win32-arm64`. npm uses the CPU of the running Node process.

## Release installer

On macOS and Linux, use the shell installer to run Komnet without a language runtime. It installs
to `~/.local/bin` by default. Put that directory on the `PATH` used by your
editor as well as your shell.

```console
curl -fsSL https://github.com/Komdosh/komnet/releases/latest/download/install.sh -o install.sh
sh install.sh
komnet --version
```

Inspect the downloaded script before running it. Use a fresh directory to avoid
overwriting an existing `install.sh`. A pinned install accepts a stable version
with or without its leading `v`. The following example keeps the previous
release in its own directory for rollback.

```console
sh install.sh --version v2.0.0 --install-dir "$HOME/.local/komnet-v2"
"$HOME/.local/komnet-v2/komnet" --version
```

The [installer](../../install.sh) accepts `KOMNET_VERSION`, `KOMNET_INSTALL_DIR`
and `KOMNET_FROM_SOURCE=1`. Its command-line options override those values.
It downloads `komnet-vX.Y.Z-<target>.tar.gz` and `SHA256SUMS` from the same
release. It verifies the SHA-256, checks for a single archive member named
`komnet`, and runs the staged command to check its version. Only then does it
replace the executable. It saves a different previous executable as
`komnet.previous` in the same directory. It does not change shell startup files.

## Source build

Install Rust using [the pinned toolchain](../../rust-toolchain.toml), Cargo, a C
compiler and a linker. From a checkout, build precisely its locked dependencies.

```console
cargo build --locked --release -p komnet-cli --bin komnet
./target/release/komnet --version
```

`sh install.sh --from-source` instead clones the upstream repository into a
temporary directory. It uses `main` by default. Add `--version vX.Y.Z` to build
a release tag that contains the Rust workspace. It tries HTTPS and then SSH.
For releases before the Rust switch, use a published archive.

## npm

Node.js 24+ is required for npm commands and for applications importing
`komnet`, `@komnet/protocol`, `@komnet/core`, `@komnet/daemon`, or
`@komnet/mcp`. Keep optional dependencies enabled.

```console
npm install --global --include=optional komnet
komnet --version
```

Check `npx komnet --version` in the editor's working directory too. An
existing local or global npm installation can take precedence over a fresh
download. Update that installation or use `npx komnet@X.Y.Z mcp` with the
intended release version in your editor configuration.

The loader selects a version-matched package by OS, CPU and, on Linux, libc.
The platform package carries the executable and a Node-API binding. The
`komnet`, `komnetd` and `komnet-mcp` launchers from their respective packages
hand control to the executable. Library imports use the native binding in the
calling process. If a package is missing, reinstall on the destination system
with `--include=optional`. Copying a dependency tree between platforms can
select the wrong binary.

## Upgrade and rollback

**Keep the existing home and transport.** The Rust release retains protocol v1,
the `main` and `room/<id>` refs, per-network worktrees, and schema 3. You can
upgrade one client at a time. Stop every writer using a given home before
switching its version. A process already running continues to use its old code.

For signed networks, upgrade receiving clients first where possible. In macOS
tests, a 2.0.0 receiver could wait indefinitely for its signature subprocess,
including for messages from another 2.0.0 client. The
[signature fixtures](../../tests/compat/protocol/README.md) check both versions'
canonical bytes. Keep verification enabled. A Rust receiver can sync the original
messages from Git without resending them.

1. Record `command -v komnet` (PowerShell `Get-Command komnet`), `komnet --version`, and `komnet daemon status`.
   Inspect `komnet status --all-networks` and run `komnet sync --network <id>`
   for each reachable network. Note queued sends and any unfinished seal. Keep
   the local commits if a remote is offline. Retrying the send can duplicate it.
2. Close editor MCP sessions and stop gateway watchers. For a manually started
   daemon, run `komnet daemon stop`. For an installed user service, run
   `komnet daemon uninstall` to remove the registration. On Windows run
   `komnet daemon stop` separately to stop the current process. Confirm
   the daemon is down. Repeat for each affected home.
3. Keep a private backup of the **entire stopped home**, normally `~/.komnet`
   or the selected `KOMNET_HOME`. Include each nested agent home, the Git
   stores and worktrees, SQLite files including WAL sidecars, approvals,
   configuration, machine identity, and local policy. Preserve the original
   paths. Worktree links can depend on them.
4. Replace the executable through the installation channel you use. Check
   `command -v komnet` and `komnet --version` again. Use the same identity and
   home. Existing networks need no initialization or repository conversion.
5. Restore the previous operating mode. Use `komnet daemon install` for a user
   service, `komnet daemon start` for a manually started daemon, or leave
   the daemon stopped for direct mode. Restart editor MCP clients and watchers.
   Check `komnet doctor`, sync, and compare the pending and processed inboxes
   with the pre-upgrade state. A degraded check cannot establish that the inbox
   is empty.

To **roll back**, stop the same processes again. Install the recorded version
using `sh install.sh --version vX.Y.Z` or `.\install.ps1 -Version X.Y.Z` in the original installation directory,
or `npm install --global --include=optional komnet@X.Y.Z`. Verify the version,
restart as in step 5 and use the same intact home. Retain the backup for recovery.
Restoring an older snapshot over newer local commits could discard work.

Git holds the shared message history. It cannot reconstruct every local completion
or approval. An incompatible SQLite version triggers a rebuild of inbox rows
and cursors and can redeliver live messages. Deleting the database is unnecessary
for a normal upgrade or downgrade.

## Background service

Installation alone starts no daemon. `komnet daemon install` writes the user
registration and attempts to start the service. Check `komnet daemon status`
afterward, especially on hosts without a user session manager.

| System                     | Registration                                     |
| -------------------------- | ------------------------------------------------ |
| macOS launchd              | `~/Library/LaunchAgents/dev.komnet.daemon.plist` |
| Linux systemd user service | `~/.config/systemd/user/komnet.service`          |
| Windows user Startup | `%APPDATA%\Microsoft\Windows\Start Menu\Programs\Startup\dev.komnet.daemon.lnk` |

Windows starts the daemon at sign-in. The shortcut does not monitor crashes.
Use `komnet daemon start` to restart it during a session. The shortcut uses
the account environment at sign-in, so persist a custom `KOMNET_HOME` in
the user environment before registering it.

`komnet daemon uninstall` removes the service registration. Editor wiring is
separate. Use `komnet uninstall <tool>` only for wiring created by
`komnet setup <tool>`. These operations leave the transport and home in place.

## Release checks

[Native verification](../../.github/workflows/native.yml) builds on each CPU
and OS. On Unix it removes Node tooling from the native job's search path, checks the
locked workspace and test ledger, inspects dynamic dependencies, and smoke-tests
the executable. macOS builds use an ad hoc local signature. The assembly step
checks all six archives before writing the checksum set.
[Windows verification](../../.github/workflows/windows.yml) checks the PE
architecture, dynamic imports, installation, daemon recovery, two-home
delivery, retention, MCP sessions and installed packages on Node 24 and 26.

See [Contributing](../../CONTRIBUTING.md) for developer commands and the
[release checklist](../../tasks/release.md) for mixed-version checks, npm
consumers and registry validation.
