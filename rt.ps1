#Requires -Version 7.0

<#
.SYNOPSIS
    Rustling-tulip dev helper -- build, run the native client, test, lint,
    format, clean, and manage the daemon process.

.DESCRIPTION
    Subcommands:

      launch     Build the daemon and tracer, then run the native (GPUI)
                 client via `cargo run -p rustling-tulip-native`. This is
                 the default when no subcommand is given; same as `native`.
      build      Build only -- the daemon, tracer and native client. Debug
                 by default; -Release for the release profile. -Pwa also
                 builds the phone app and stages it in target\<profile>\pwa
                 (needs pnpm). Then sweeps build output older than 14 days
                 out of target/ (needs cargo-sweep; a build without it
                 skips the sweep).
      setup      Install/check Windows build prerequisites via winget:
                 Git, Node.js LTS and pnpm (the phone app's build and the
                 agents' fake CLIs need them), Rust/rustup, Visual Studio
                 C++ Build Tools, cargo-sweep and cargo-nextest.
      stop       Kill any running daemon and tracer process(es) and clean
                 the stale handshake file. No-op when nothing is running.
      restart    Build the daemon and tracer, stop the running daemon
                 (tracers survive, so sessions reattach), then run the
                 native client, unless one is already running (it
                 reconnects to the new daemon). Use it after changing the
                 daemon, tracer or protocol: `launch` and `native` reuse a
                 running compatible daemon even from an older build.
      test       Run the workspace's tests with cargo-nextest
                 (`cargo nextest run --cargo-profile test-release`), then
                 the driver specs with `--features driver`, then the phone
                 app's checks (pnpm install --frozen-lockfile, typecheck and
                 vitest in apps/pwa).
                 -Reached runs only the tests the change since -Base
                 reaches, mapped through tools/test-map.json (a central or
                 unmapped file runs the full suite; a row flagged `pwa` adds
                 the phone app's checks); -PrintOnly prints the selection
                 without running it; -Validate checks the map.
      clippy     Run the agent-name seam check (tools/check-agent-names.ps1),
                 then the strict workspace clippy pass
                 (`--all-targets --all-features -- -D warnings`).
      fmt        Run `cargo fmt --all`.
      clean      Run `cargo clean`.
      mac        Run one workspace cargo command on the Mac mini builder
                 over SSH as a heavy gate run: `mac check`, `mac build`,
                 `mac clippy` or `mac test`, then extra cargo arguments.
                 For an argument that trips rt.ps1's own parameters (`-p`,
                 `--test`, or a bare `--`), call tools/rt-mac.ps1 directly.
                 Log: .tmp\rt-mac-<sub-verb>.log.
      native     Build the daemon and tracer, then run the native client.
                 Extra arguments go to the client (an optional session id
                 to focus, or to place in the active tab).
      native-e2e Build the daemon (with the `e2e-loopback-peers` feature)
                 and tracer, then run the native client's end-to-end specs
                 (`e2e_live`, `e2e_recover`, `e2e_remote`, `e2e_ssh`,
                 `e2e_multi_host`, `e2e_update`, `e2e_dispatch`, under
                 nextest `--run-ignored only`, test-release profile) against
                 a real daemon isolated under `.tmp\native-e2e\`. The agents'
                 fake CLIs (crates\agents\claude\fake), fake-tailscale and
                 fake-ssh still need `node` on PATH; pnpm is not used here.
                 Refuses -Release: the test-only daemon stays in
                 test-release.
      native-smoke
                 Build the daemon and tracer, then run the native client's
                 OS smoke specs (`smoke_window`, `--run-ignored only`): the
                 real client binary in a cloaked window that never
                 takes focus; checks it connects and that posted keys
                 reach the shell. Leaves out the live drive check.
      native-drive-check
                 Build the daemon and tracer, then run only the live drive
                 checks of `smoke_window` (`test(/live_drive_/)`, with the
                 `driver` feature): a scripted drive of the cloaked client
                 and the app's own toast windows, each of which must leave
                 the desktop's foreground window and cursor where they
                 were. .gate/desktop.toml routes it to a builder's
                 logged-on desktop; run on this PC it refuses without
                 -HandsOff.
      native-shot
                 Write a PNG of the native client's window showing one view
                 (`main`, `main-compact`, `main-narrow`, `source-control`, `diff`, `settings`,
                 `settings-claude`, `spawn`, `viewer`, `viewer-md`, `dashboard`, `dashboard-compact`, `connections`, `connections-ssh`, `connections-scan-error`, `menu`, `safe-start`, `panes-accent`, `panes-accent-chosen`, `update`, `update-countdown`, `chat`, `chat-compact`, `chat-model-picker`, `summary`, `themes`, `themes-edit`, `multi-host`, `spawn-hosts` or `settings-hosts`, `settings-accounts`, `settings-accounts-rows`, `settings-sounds`, `settings-toast-position`, `accounts`, `costs`, `dispatch`, `subagents`, `host-rebind`, `perf`, `exited`, `abandoned`, `empty-main`, `first-connect`, `phone-home`, `phone-sheet`, `phone-session`, `phone-session-sheet`, `phone-composer-edit`, `phone-terminal`, `phone-linear`; default `main`) over a fake daemon with fixed
                 content, via
                 `cargo run --example shot`. No daemon starts; the window
                 stays cloaked and never takes focus. Writes
                 `.tmp\shots\<view>.png` unless a second argument or -Out
                 gives another path, and prints the PNG's path.
      installer  Build the release binaries (daemon, tracer, native
                 client) and the phone app (needs Node.js and pnpm), sign
                 them with Azure Artifact Signing, then package them into
                 an NSIS setup exe under `target\installer\`, sign that,
                 and print its path. Always release; needs NSIS 3
                 (`winget install NSIS.NSIS`) and the signing setup on this
                 PC.
      help       Print the subcommand summary.

.PARAMETER Command
    The subcommand to run (positional). When omitted, defaults to `launch`.

.PARAMETER Release
    Applies to `build`, `launch`, `restart`, `native`, `native-smoke` and
    `native-shot`. Selects the release profile instead of debug.
    `native-e2e` refuses it: its daemon is a test-only build.

.PARAMETER Out
    Applies to `native-shot`: the PNG to write, instead of the second
    positional argument and `.tmp\shots\<view>.png`.

.PARAMETER Reached
    Applies to `test`: run only the tests the files changed since -Base
    reach (`git diff --name-only <base>` plus untracked files), mapped
    through tools/test-map.json.

.PARAMETER Base
    Applies to `test -Reached`: the ref to diff against. Default: the
    branch's `branch.<name>.base` git config, else main's merge-base with
    HEAD.

.PARAMETER PrintOnly
    Applies to `test`: print the selection without running any test.

.PARAMETER Validate
    Applies to `test`: check that tools/test-map.json has a row (or a
    central entry) for every native source and test file, and that its
    filters name real nextest binaries and modules.

.PARAMETER HandsOff
    Applies to `native-drive-check`: lets the check run on this PC, whose
    foreground it takes for a few seconds. Pass it only once you have stopped
    using the mouse and keyboard.

.PARAMETER Unsigned
    Applies to `installer`: build without code signing, for a test build on
    a PC not signed in to Azure.

.PARAMETER Pwa
    Applies to `build`: also build the phone app with pnpm and stage it in
    `target\<profile>\pwa`, where the daemon looks for it.

.EXAMPLE
    .\rt.ps1                       # = .\rt.ps1 launch
    .\rt.ps1 build -Release
    .\rt.ps1 launch -Release
    .\rt.ps1 setup
    .\rt.ps1 stop
    .\rt.ps1 restart
    .\rt.ps1 clippy
#>
[CmdletBinding()]
# Write-Host is intentional: this is an interactive dev script and the colored
# status lines are how the user sees progress.
[Diagnostics.CodeAnalysis.SuppressMessageAttribute('PSAvoidUsingWriteHost', '',
    Justification = 'Interactive dev script; colored status to console is the UX.')]
# $Release and $Rest are read by sub-functions via the script scope;
# PSScriptAnalyzer's parameter-usage check doesn't trace that.
[Diagnostics.CodeAnalysis.SuppressMessageAttribute('PSReviewUnusedParameter', '',
    Justification = 'Top-level params consumed by sub-functions via $script: scope.')]
param(
    [Parameter(Position = 0)]
    [ValidateSet('', 'build', 'launch', 'setup', 'stop', 'restart', 'test', 'clippy', 'fmt', 'clean', 'mac', 'native', 'native-e2e', 'native-smoke', 'native-drive-check', 'native-shot', 'installer', 'help')]
    [string]$Command = '',

    [switch]$Release,

    # The PNG `native-shot` writes.
    [string]$Out,

    # `test`: run only the tests the change since -Base reaches (tools/test-map.json).
    [switch]$Reached,

    # `test -Reached`: the ref to diff against.
    [string]$Base,

    # `test`: print the selection without running it.
    [switch]$PrintOnly,

    # `test`: check tools/test-map.json covers every native file and names real binaries.
    [switch]$Validate,

    # `native-e2e`: the spec files to run (e2e_live, e2e_recover, e2e_remote,
    # e2e_ssh, e2e_multi_host, e2e_update, e2e_dispatch; comma-separated).
    # Default: all of them.
    [string[]]$Test,

    # `native-e2e`: a nextest filterset narrowing the specs (passed as `-E`).
    [string]$Filter,

    # `native-drive-check`: the owner has stopped using this PC's mouse and
    # keyboard, so the check may run here.
    [switch]$HandsOff,

    # `installer`: build without code signing, for a test build on a PC not
    # signed in to Azure.
    [switch]$Unsigned,

    # `build`: also build the phone app and stage it in target\<profile>\pwa.
    [switch]$Pwa,

    # Extra arguments forwarded to the underlying tool (e.g. `cargo nextest
    # run` filters). Only meaningful for `launch`, `restart`, `test`, `clippy`,
    # `fmt`, `native`, `native-shot` (the view).
    [Parameter(ValueFromRemainingArguments = $true)]
    [string[]]$Rest
)

$ErrorActionPreference = 'Stop'

# PowerShell binds a prefix such as cargo's `-F` to -Filter, so on any other
# verb these would swallow arguments meant for cargo or nextest.
if ($Command -ne 'native-e2e' -and ($PSBoundParameters.ContainsKey('Test') -or $PSBoundParameters.ContainsKey('Filter'))) {
    throw '-Test and -Filter apply to native-e2e only; pass cargo''s features as --features <list>.'
}
if ($HandsOff -and $Command -ne 'native-drive-check') {
    throw '-HandsOff applies to native-drive-check only.'
}
if ($Unsigned -and $Command -ne 'installer') {
    throw '-Unsigned applies to installer only.'
}
if ($Pwa -and $Command -ne 'build') {
    throw '-Pwa applies to build only.'
}

# ---------------------------------------------------------------------------
# Platform
# ---------------------------------------------------------------------------

# Resolve the daemon's config directory the same way the daemon does
# (crates/daemon/src/paths.rs -> directories::ProjectDirs::config_dir),
# honoring the RUSTLING_TULIP_CONFIG_DIR override the daemon also respects.
# daemon.json (the handshake file the stop/restart commands read) lives
# directly in this directory.
function Get-ConfigDir {
    if ($env:RUSTLING_TULIP_CONFIG_DIR) {
        return $env:RUSTLING_TULIP_CONFIG_DIR
    }
    if ($IsWindows) {
        return Join-Path -Path $env:APPDATA -ChildPath 'leftos' -AdditionalChildPath 'rustling-tulip', 'config'
    }
    if ($IsMacOS) {
        return Join-Path -Path $HOME -ChildPath 'Library' -AdditionalChildPath 'Application Support', 'dev.leftos.rustling-tulip'
    }
    # Linux / other Unix: XDG config home (app name only).
    $xdg = if ($env:XDG_CONFIG_HOME) { $env:XDG_CONFIG_HOME } else { Join-Path $HOME '.config' }
    return Join-Path $xdg 'rustling-tulip'
}

# ---------------------------------------------------------------------------
# Constants
# ---------------------------------------------------------------------------

$ScriptDir       = Split-Path -Parent $MyInvocation.MyCommand.Path
$ManifestPath    = Join-Path $ScriptDir 'Cargo.toml'
$ImageName       = 'rustling-tulipd'
$TracerImageName = 'rt-tracer'
$HandshakeFile   = Join-Path (Get-ConfigDir) 'daemon.json'
$TestMapPath     = Join-Path $ScriptDir 'tools/test-map.json'

$script:SetupRestartNeeded = $false

# `build` sweeps artifacts older than this out of target/ afterwards
# (cargo-sweep); build output had grown to fill the drive.
$SweepAgeDays = 14

# ---------------------------------------------------------------------------
# Shared helpers
# ---------------------------------------------------------------------------

function Test-Tool {
    param([string]$Name, [string]$InstallHint)
    if (-not (Get-Command $Name -ErrorAction SilentlyContinue)) {
        throw "$Name not found on PATH. $InstallHint"
    }
}

function Test-CommandAvailable {
    param([string]$Name)
    return $null -ne (Get-Command $Name -ErrorAction SilentlyContinue)
}

function Update-ProcessPath {
    [CmdletBinding()]
    [Diagnostics.CodeAnalysis.SuppressMessageAttribute(
        'PSUseShouldProcessForStateChangingFunctions',
        '',
        Justification = 'Internal helper that refreshes the in-process PATH from the registry; no -WhatIf surface needed.'
    )]
    param()

    $seen = [System.Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
    $parts = [System.Collections.Generic.List[string]]::new()
    foreach ($scope in @('Process', 'Machine', 'User')) {
        $value = [Environment]::GetEnvironmentVariable('Path', $scope)
        if (-not $value) { continue }
        foreach ($part in ($value -split ';')) {
            $trimmed = $part.Trim()
            if ($trimmed -and $seen.Add($trimmed)) {
                [void]$parts.Add($trimmed)
            }
        }
    }
    $env:Path = $parts -join ';'
}

function Invoke-WingetInstall {
    [CmdletBinding()]
    param(
        [string]$Id,
        [string]$Name,
        [string[]]$ExtraArgs = @()
    )

    Test-Tool 'winget' 'Install App Installer from the Microsoft Store, then rerun `.\rt.ps1 setup`.'

    Write-Host "==> Installing $Name..." -ForegroundColor Cyan
    $wingetArgs = @(
        'install',
        '--id', $Id,
        '--exact',
        '--source', 'winget',
        '--accept-package-agreements',
        '--accept-source-agreements',
        '--disable-interactivity',
        '--silent'
    )
    $wingetArgs += $ExtraArgs

    & winget @wingetArgs
    if ($LASTEXITCODE -eq 3010 -or $LASTEXITCODE -eq 1641) {
        $script:SetupRestartNeeded = $true
        Write-Host "    $Name installed; Windows reported a restart is needed." -ForegroundColor Yellow
    } elseif ($LASTEXITCODE -ne 0) {
        throw "$Name install failed (exit $LASTEXITCODE)"
    }

    Update-ProcessPath
}

function Get-VsWherePath {
    $cmd = Get-Command 'vswhere.exe' -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }

    $defaultPath = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
    if (Test-Path $defaultPath) { return $defaultPath }
    return $null
}

function Get-MsvcInstallPath {
    $vswhere = Get-VsWherePath
    if (-not $vswhere) { return $null }

    $vsWhereArgs = @(
        '-latest',
        '-products', '*',
        '-requires', 'Microsoft.VisualStudio.Component.VC.Tools.x86.x64',
        '-property', 'installationPath'
    )
    $installPath = & $vswhere @vsWhereArgs
    if ($LASTEXITCODE -ne 0 -or -not $installPath) { return $null }
    return ($installPath | Select-Object -First 1).Trim()
}

function Test-MsvcBuildTools {
    [Diagnostics.CodeAnalysis.SuppressMessageAttribute(
        'PSUseSingularNouns',
        '',
        Justification = '"Build Tools" is the proper product name for Visual Studio Build Tools.'
    )]
    param()
    return $null -ne (Get-MsvcInstallPath)
}

function Initialize-MsvcEnvironment {
    [CmdletBinding()]
    [OutputType([bool])]
    param([switch]$Quiet)

    if (-not $IsWindows) { return $true }
    if (Test-CommandAvailable 'link.exe') { return $true }

    $installPath = Get-MsvcInstallPath
    if (-not $installPath) { return $false }

    $vsDevCmd = Join-Path $installPath 'Common7\Tools\VsDevCmd.bat'
    if (-not (Test-Path $vsDevCmd)) { return $false }

    if (-not $Quiet) {
        Write-Host '==> Loading MSVC build environment...' -ForegroundColor Cyan
    }

    # VsDevCmd.bat calls vswhere.exe by bare name, so its folder must be on PATH.
    $vsWhereDir = Split-Path (Get-VsWherePath)
    $cmd = "set `"PATH=$vsWhereDir;%PATH%`" && `"$vsDevCmd`" -arch=x64 -host_arch=x64 >nul && set"
    $lines = & cmd.exe /d /s /c $cmd
    if ($LASTEXITCODE -ne 0) { return $false }

    foreach ($line in $lines) {
        if ($line -match '^([^=]+)=(.*)$') {
            [Environment]::SetEnvironmentVariable($matches[1], $matches[2], 'Process')
        }
    }

    return (Test-CommandAvailable 'link.exe')
}

function Assert-MsvcLinker {
    if (-not $IsWindows) { return }
    if (-not (Initialize-MsvcEnvironment -Quiet)) {
        throw 'MSVC linker link.exe not found. Run `.\rt.ps1 setup` to install Visual Studio C++ Build Tools, then open a new PowerShell if setup requested it.'
    }
}

function Assert-Tooling {
    [CmdletBinding()]
    [Diagnostics.CodeAnalysis.SuppressMessageAttribute('PSUseSingularNouns', '',
        Justification = 'Asserts presence of multiple tools; plural noun is accurate.')]
    param()
    Test-Tool 'cargo' 'Install Rust via https://rustup.rs.'
    Assert-MsvcLinker
}

function Test-CargoExitOk {
    param([string]$What)
    if ($LASTEXITCODE -ne 0) { throw "$What failed (exit $LASTEXITCODE)" }
}

# True inside a gate's command: a local gate sets GATE_SLOT_HELD, a routed run on a builder sets GATE_BOX_JOB.
function Test-UnderGate {
    [OutputType([bool])]
    param()
    return [bool]($env:GATE_SLOT_HELD -or $env:GATE_BOX_JOB)
}

# Runs a command through tools/gate.ps1 from this script's checkout, or directly when already under a gate
# (Test-UnderGate): a nested gate call would queue behind the slot this run already holds.
function Invoke-Gated([string]$Slot, [string]$Name, [string[]]$Command) {
    if (Test-UnderGate) {
        & $Command[0] @($Command | Select-Object -Skip 1)
        return
    }
    $tmp = Join-Path $ScriptDir '.tmp'
    if (-not (Test-Path $tmp)) { New-Item -ItemType Directory -Force -Path $tmp | Out-Null }
    $timeout = if ($Slot -eq 'heavy') { 3600 } else { 900 }
    $log = Join-Path $tmp "rt-$Name.log"
    # --cd routes from this checkout whatever folder the caller's shell sits in; without it a
    # worktree's command started from another checkout is judged outside it and runs locally.
    & pwsh -NoProfile -File (Join-Path $ScriptDir 'tools/gate.ps1') run --cd $ScriptDir --log $log --timeout $timeout --slot $Slot -- @Command
}

function Stop-DaemonProcesses {
    [CmdletBinding()]
    [OutputType([bool])]
    [Diagnostics.CodeAnalysis.SuppressMessageAttribute('PSUseSingularNouns', '',
        Justification = 'Stops zero-or-more processes; plural noun is accurate.')]
    [Diagnostics.CodeAnalysis.SuppressMessageAttribute('PSUseShouldProcessForStateChangingFunctions', '',
        Justification = 'Dev script: the subcommand itself is the user gesture; no extra prompt needed.')]
    # Stops the specified process names. Defaults to daemon-only so
    # the routine "rebuilt the daemon, restart it" path preserves
    # Phase C.3 session reattach -- the surviving tracers keep the
    # claude/codex/shell children alive and the freshly-launched
    # daemon picks them back up. Pass an explicit -Names list when
    # the caller wants a full teardown (`rt.ps1 stop`).
    param(
        [string]$Reason,
        [string[]]$Names = @($ImageName),
        [switch]$AllowRespawn
    )
    # Append `*` so cached binary copies (`rustling-tulipd-<hash>.exe`,
    # `rt-tracer-<hash>.exe`) are caught alongside the original templates.
    # Clients and the daemon spawn from the content-addressed binary cache
    # (see crates/daemon/src/binary_cache.rs), so the running ProcessName
    # has a hash suffix and an exact-match `-Name rustling-tulipd` misses it.
    $targetNames = @($Names | ForEach-Object { "$_*" })
    $processes = @(Get-Process -Name $targetNames -ErrorAction SilentlyContinue)
    if ($processes.Count -eq 0) {
        return $false
    }
    $byName = $processes | Group-Object -Property ProcessName |
        ForEach-Object { "$($_.Count) $($_.Name)" }
    $summary = $byName -join ' + '
    $msg = if ($Reason) { "==> Stopping $summary process(es) -- $Reason..." }
           else        { "==> Stopping $summary process(es)..." }
    Write-Host $msg -ForegroundColor Yellow
    $stoppedIds = @($processes | ForEach-Object { $_.Id })
    foreach ($p in $processes) {
        Write-Host "    killing PID $($p.Id) ($($p.ProcessName))"
        Stop-Process -Id $p.Id -Force -ErrorAction Continue
    }
    # Give the OS up to 2s for handles to release.
    $remaining = @()
    for ($i = 0; $i -lt 20; $i++) {
        if ($AllowRespawn) {
            $remaining = @(Get-Process -Id $stoppedIds -ErrorAction SilentlyContinue)
        } else {
            $remaining = @(Get-Process -Name $targetNames -ErrorAction SilentlyContinue)
        }
        if ($remaining.Count -eq 0) { break }
        Start-Sleep -Milliseconds 100
    }
    if ($AllowRespawn) {
        $remaining = @(Get-Process -Id $stoppedIds -ErrorAction SilentlyContinue)
    } else {
        $remaining = @(Get-Process -Name $targetNames -ErrorAction SilentlyContinue)
    }
    if ($remaining.Count -gt 0) {
        $names = ($remaining | ForEach-Object { "$($_.ProcessName)#$($_.Id)" }) -join ', '
        throw "Failed to stop $($remaining.Count) process(es) within 2s: $names"
    }
    if (Test-Path $HandshakeFile) {
        $current = @(Get-Process -Name $targetNames -ErrorAction SilentlyContinue)
        if (-not $AllowRespawn -or $current.Count -eq 0) {
            Remove-Item $HandshakeFile -Force
        }
    }
    return $true
}

function Install-CommandDependency {
    [CmdletBinding()]
    param(
        [string]$CommandName,
        [string]$WingetId,
        [string]$DisplayName
    )

    if (Test-CommandAvailable $CommandName) {
        Write-Host "==> $DisplayName already available." -ForegroundColor DarkGray
        return
    }
    Invoke-WingetInstall -Id $WingetId -Name $DisplayName
}

function Install-CargoSubcommand {
    # Cargo subcommands are not winget packages, so they get their own
    # installer rather than Install-CommandDependency.
    [CmdletBinding()]
    param([string]$Name)

    if (Test-CommandAvailable $Name) {
        Write-Host "==> $Name already available." -ForegroundColor DarkGray
        return
    }

    Write-Host "==> Installing $Name (cargo install $Name --locked)..." -ForegroundColor Cyan
    & cargo install $Name --locked
    if ($LASTEXITCODE -ne 0) {
        throw "cargo install $Name failed (exit $LASTEXITCODE)"
    }
}

function Install-MsvcBuildTools {
    [Diagnostics.CodeAnalysis.SuppressMessageAttribute(
        'PSUseSingularNouns',
        '',
        Justification = '"Build Tools" is the proper product name for Visual Studio Build Tools.'
    )]
    param()
    if (Test-MsvcBuildTools) {
        Write-Host '==> Visual Studio C++ Build Tools already available.' -ForegroundColor DarkGray
        return
    }

    $override = '--quiet --wait --norestart --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended'
    Invoke-WingetInstall `
        -Id 'Microsoft.VisualStudio.2022.BuildTools' `
        -Name 'Visual Studio 2022 Build Tools with Desktop development with C++' `
        -ExtraArgs @('--override', $override)

    if (-not (Test-MsvcBuildTools) -and $script:SetupRestartNeeded) {
        throw 'Visual Studio Build Tools installed, but Windows requested a restart before the C++ toolchain can be detected. Restart, then rerun `.\rt.ps1 setup`.'
    }
    if (-not (Test-MsvcBuildTools)) {
        throw 'Visual Studio Build Tools installed, but the C++ toolchain was not detected. Open Visual Studio Installer and add "Desktop development with C++", then rerun `.\rt.ps1 setup`.'
    }
}

function Initialize-RustToolchain {
    Test-Tool 'rustup' 'Run `.\rt.ps1 setup` to install Rust via rustup.'

    Write-Host '==> Selecting the stable MSVC Rust toolchain...' -ForegroundColor Cyan
    & rustup default stable-msvc
    Test-CargoExitOk 'rustup default stable-msvc'

    Write-Host '==> Ensuring rustfmt and clippy are installed...' -ForegroundColor Cyan
    & rustup component add rustfmt clippy
    Test-CargoExitOk 'rustup component add rustfmt clippy'
}

function Invoke-Setup {
    if (-not $IsWindows) {
        throw 'The setup command currently supports Windows only. Install Rust and Node.js manually on this OS.'
    }

    Test-Tool 'winget' 'Install App Installer from the Microsoft Store, then rerun `.\rt.ps1 setup`.'

    Write-Host '==> Installing/checking Windows build prerequisites...' -ForegroundColor Cyan
    Install-CommandDependency -CommandName 'git' -WingetId 'Git.Git' -DisplayName 'Git'
    Install-CommandDependency -CommandName 'node' -WingetId 'OpenJS.NodeJS.LTS' -DisplayName 'Node.js LTS'
    Install-CommandDependency -CommandName 'pnpm' -WingetId 'pnpm.pnpm' -DisplayName 'pnpm'
    Update-ProcessPath

    if ((Test-CommandAvailable 'cargo') -and (Test-CommandAvailable 'rustup')) {
        Write-Host '==> Rust/rustup already available.' -ForegroundColor DarkGray
    } else {
        Invoke-WingetInstall -Id 'Rustlang.Rustup' -Name 'Rustup'
    }
    Update-ProcessPath

    Install-MsvcBuildTools
    if (-not (Initialize-MsvcEnvironment)) {
        throw 'Could not load the MSVC environment after installing Build Tools. Open a new PowerShell and rerun `.\rt.ps1 setup`.'
    }

    Initialize-RustToolchain

    Assert-Tooling
    Install-CargoSubcommand 'cargo-sweep'
    Install-CargoSubcommand 'cargo-nextest'
    if ($script:SetupRestartNeeded) {
        Write-Host '==> Setup complete. Restart Windows before building.' -ForegroundColor Yellow
    } else {
        Write-Host '==> Setup complete.' -ForegroundColor Green
    }
}

# ---------------------------------------------------------------------------
# Subcommand entry points
# ---------------------------------------------------------------------------

# Builds the phone app with pnpm and stages it where the daemon looks for it:
# target\<profile>\pwa, which is the template dir of a dev build and the
# installer's BINDIR for a release one. Gate builders run cargo only, so this
# runs only for `installer` and `build -Pwa`.
function Invoke-PwaBuild {
    [CmdletBinding()]
    [Diagnostics.CodeAnalysis.SuppressMessageAttribute('PSAvoidAssignmentToAutomaticVariable', '',
        Justification = 'The parameter shadows the read-only $Profile path; this function never reads it.')]
    param(
        [Parameter(Mandatory)]
        [ValidateSet('debug', 'release')]
        [string]$Profile
    )

    if (-not (Test-CommandAvailable 'pnpm')) {
        throw 'pnpm not found: run .\rt.ps1 setup.'
    }

    $pwaDir = Join-Path $ScriptDir 'apps/pwa'
    Write-Host "==> Building the phone app ($Profile)..." -ForegroundColor Cyan
    Invoke-Gated -Slot light -Name pwa-install -Command @('pnpm', '--dir', $pwaDir, 'install', '--frozen-lockfile')
    Test-CargoExitOk 'pnpm install (apps/pwa)'
    Invoke-Gated -Slot light -Name pwa-build -Command @('pnpm', '--dir', $pwaDir, 'build')
    Test-CargoExitOk 'pnpm build (apps/pwa)'

    $dist = Join-Path $pwaDir 'dist'
    if (-not (Test-Path -LiteralPath $dist)) {
        throw "the phone app's build left no $dist."
    }
    $target = Join-Path $ScriptDir "target/$Profile/pwa"
    if (Test-Path -LiteralPath $target) {
        Remove-Item -LiteralPath $target -Recurse -Force
    }
    $parentDir = Split-Path -Parent $target
    if (-not (Test-Path -LiteralPath $parentDir)) {
        New-Item -ItemType Directory -Force -Path $parentDir | Out-Null
    }
    Copy-Item -LiteralPath $dist -Destination $target -Recurse -Force
}

function Invoke-Build {
    Assert-Tooling
    $buildArgs = @('build', '--manifest-path', $ManifestPath, '-p', 'daemon', '-p', 'tracer', '-p', 'rustling-tulip-native')
    if ($Release) { $buildArgs += '--release' }
    $modeLabel = if ($Release) { 'release' } else { 'debug' }
    Write-Host "==> Building daemon + tracer + native client ($modeLabel)..." -ForegroundColor Cyan
    Invoke-Gated -Slot heavy -Name build -Command (@('cargo') + $buildArgs)
    Test-CargoExitOk 'cargo build -p daemon -p tracer -p rustling-tulip-native'
    if ($Pwa) { Invoke-PwaBuild -Profile $modeLabel }
    Invoke-BuildSweep
}

# Reclaims the disk the artifacts of earlier builds hold; a full target/
# had once filled the drive. Runs after a successful build, never fails
# it: a missing cargo-sweep only prints how to install it.
function Invoke-BuildSweep {
    [CmdletBinding()]
    param()

    $targetDir = Join-Path $ScriptDir 'target'
    if (-not (Test-Path $targetDir)) { return }

    if (-not (Test-CommandAvailable 'cargo-sweep')) {
        Write-Host '==> cargo-sweep not installed; skipping the build-output sweep. Run `.\rt.ps1 setup` to install it.' -ForegroundColor Yellow
        return
    }

    Write-Host "==> Sweeping build output older than $SweepAgeDays days..." -ForegroundColor Cyan
    Invoke-Gated -Slot light -Name sweep -Command @('cargo', 'sweep', '--time', $SweepAgeDays, $ScriptDir)
    if ($LASTEXITCODE -ne 0) {
        Write-Host "==> cargo sweep failed (exit $LASTEXITCODE); continuing." -ForegroundColor Yellow
    }
}

# Reads `version` from the `[workspace.package]` table of the workspace manifest.
function Get-WorkspaceVersion {
    $manifest = Get-Content -Raw -Path $ManifestPath
    $table = [regex]::Match($manifest, '(?ms)^\[workspace\.package\]\s*$(.*?)(?=^\[|\z)')
    if (-not $table.Success) { throw "No [workspace.package] table in $ManifestPath." }
    $version = [regex]::Match($table.Groups[1].Value, '(?m)^version\s*=\s*"([^"]+)"').Groups[1].Value
    if (-not $version) { throw "No version line in [workspace.package] in $ManifestPath." }
    return $version
}

# NSIS's makensis.exe: the default install location, then PATH. $null when absent.
function Get-MakensisPath {
    $roots = @(${env:ProgramFiles(x86)}, $env:ProgramFiles) | Where-Object { $_ }
    foreach ($root in $roots) {
        $candidate = Join-Path $root 'NSIS\makensis.exe'
        if (Test-Path $candidate) { return $candidate }
    }
    $onPath = Get-Command makensis -ErrorAction SilentlyContinue
    if ($onPath) { return $onPath.Source }
    return $null
}

# SignTool from the highest Windows SDK installed under Windows Kits 10. $null
# when none of them has one.
function Get-SignToolPath {
    $binRoot = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits/10/bin'
    if (-not (Test-Path $binRoot)) { return $null }
    $versions = Get-ChildItem -Path $binRoot -Directory -ErrorAction SilentlyContinue |
        Where-Object { $_.Name -match '^\d+(\.\d+)+$' } |
        Sort-Object { [version]$_.Name } -Descending
    foreach ($version in $versions) {
        $candidate = Join-Path $version.FullName 'x64/signtool.exe'
        if (Test-Path $candidate) { return $candidate }
    }
    return $null
}

# Signs files with Azure Artifact Signing, then checks that each signature is
# valid and timestamped (a Public Trust certificate lives about three days, so
# an untimestamped signature goes invalid with it). The dlib signs in through
# the Azure CLI's account, so this runs on the PC that is signed in: never
# through Invoke-Gated, which may route the call to a builder.
function Invoke-CodeSigning([string[]]$Paths) {
    if ($env:GATE_BOX_JOB) {
        throw 'code signing runs only on the PC signed in to Azure; run .\rt.ps1 installer there, or pass -Unsigned.'
    }

    $signTool = Get-SignToolPath
    if (-not $signTool) {
        throw 'Windows SDK SignTool not found under C:\Program Files (x86)\Windows Kits\10\bin: winget install -e --id Microsoft.WindowsSDK.10.0.26100'
    }
    $dlib = Join-Path $env:LOCALAPPDATA 'Microsoft\MicrosoftArtifactSigningClientTools\Azure.CodeSigning.Dlib.dll'
    if (-not (Test-Path $dlib)) {
        throw 'Artifact Signing client tools not found: winget install -e --id Microsoft.Azure.ArtifactSigningClientTools'
    }
    # A shell started before the Azure CLI was installed does not have it on PATH.
    if (-not (Get-Command az -ErrorAction SilentlyContinue)) {
        $azDir = Join-Path $env:ProgramFiles 'Microsoft SDKs/Azure/CLI2/wbin'
        if (-not (Test-Path (Join-Path $azDir 'az.cmd'))) {
            throw 'Azure CLI not found: winget install -e --id Microsoft.AzureCLI, then az login'
        }
        $env:PATH = "$azDir;$env:PATH"
    }
    $metadata = 'G:\My Drive\Private Config\rustling-tulip\artifact-signing\metadata.json'
    if (-not (Test-Path $metadata)) {
        throw "code-signing metadata not found at $metadata (Google Drive must be mounted as G:)"
    }

    Write-Host "==> Code-signing $($Paths.Count) file(s) with Azure Artifact Signing..." -ForegroundColor Cyan
    # The signing dlib prints the metadata file (account, endpoint, profile), which is private
    # config: only SignTool's own outcome lines are shown, and on a failure every line but the
    # metadata's.
    $signOutput = & $signTool sign /fd SHA256 /tr 'http://timestamp.acs.microsoft.com' /td SHA256 /dlib $dlib /dmdf $metadata @Paths 2>&1
    $signExit = $LASTEXITCODE
    if ($signExit -ne 0) {
        $signOutput | Where-Object { "$_" -notmatch 'Endpoint|CodeSigningAccountName|CertificateProfileName|codesigning\.azure\.net' } |
            ForEach-Object { Write-Host $_ }
        throw "code signing failed (exit $signExit); check that az login is current"
    }
    $signOutput | Where-Object { "$_" -match '^(Done Adding|Successfully signed|Number of files|SignTool Warning)' } |
        ForEach-Object { Write-Host $_ }
    foreach ($path in $Paths) {
        $signature = Get-AuthenticodeSignature -FilePath $path
        if ($signature.Status -ne 'Valid') {
            throw "code signing check failed for ${path}: Status is $($signature.Status), not Valid"
        }
        if ($null -eq $signature.TimeStamperCertificate) {
            throw "code signing check failed for ${path}: no TimeStamperCertificate, so the signature is not timestamped"
        }
    }
}

# Builds the release binaries and packages them into the NSIS setup exe.
# Always release: an installer ships release binaries whatever -Release says.
function Invoke-Installer {
    Assert-Tooling

    if ($Unsigned) {
        Write-Host '==> Building an UNSIGNED installer (-Unsigned)' -ForegroundColor Yellow
    }

    $makensis = Get-MakensisPath
    if (-not $makensis) {
        throw 'NSIS 3 is required to build the installer: winget install NSIS.NSIS.'
    }

    $version = Get-WorkspaceVersion
    # VIProductVersion takes four numeric parts, so the pre-release suffix
    # (`0.1.0-alpha`) stays out of it and only names the exe and DisplayVersion.
    $numericVersion = ($version -split '-', 2)[0]
    $binDir = Join-Path $ScriptDir 'target/release'
    $installerDir = Join-Path $ScriptDir 'target/installer'
    $outFile = Join-Path $installerDir "rustling-tulip-$version-setup.exe"
    $nsiScript = Join-Path $ScriptDir 'tools/installer/rustling-tulip.nsi'

    Write-Host "==> Building daemon + tracer + native client (release, $version)..." -ForegroundColor Cyan
    $releaseArgs = @(
        'cargo', 'build', '--manifest-path', $ManifestPath, '--release',
        '-p', 'daemon', '-p', 'tracer', '-p', 'rustling-tulip-native'
    )
    Invoke-Gated -Slot heavy -Name build-release -Command $releaseArgs
    Test-CargoExitOk 'cargo build --release -p daemon -p tracer -p rustling-tulip-native'
    Invoke-PwaBuild -Profile 'release'

    if (-not $Unsigned) {
        Invoke-CodeSigning @(
            (Join-Path $binDir "$ImageName.exe"),
            (Join-Path $binDir "$TracerImageName.exe"),
            (Join-Path $binDir 'rustling-tulip-native.exe')
        )
    }

    if (-not (Test-Path $installerDir)) {
        New-Item -ItemType Directory -Force -Path $installerDir | Out-Null
    }
    # A failure below must not leave an earlier run's `.sha256` beside a new, unsigned setup exe.
    Remove-Item -LiteralPath "$outFile.sha256" -ErrorAction SilentlyContinue
    Write-Host "==> Packaging rustling-tulip $version with NSIS..." -ForegroundColor Cyan
    Invoke-Gated -Slot light -Name makensis -Command @(
        $makensis, '/V2', '/WX',
        "/DVERSION=$version", "/DNUMVERSION=$numericVersion",
        "/DBINDIR=$binDir", "/DOUTFILE=$outFile", $nsiScript
    )
    Test-CargoExitOk 'makensis'

    if (-not $Unsigned) {
        Invoke-CodeSigning @($outFile)
    }

    # The release's `.sha256` asset, which the client's updater checks the
    # download against: `<64 lower-case hex>  <file name>`, one LF-terminated line.
    $hashFile = "$outFile.sha256"
    $hash = (Get-FileHash -Algorithm SHA256 -Path $outFile).Hash.ToLowerInvariant()
    $installerName = Split-Path -Leaf $outFile
    [System.IO.File]::WriteAllText($hashFile, "$hash  $installerName`n", [System.Text.UTF8Encoding]::new($false))
    Write-Host $outFile
    Write-Host $hashFile
}

function Invoke-Stop {
    # Explicit user `stop` gesture -- tear down sessions too. (Restart
    # path leaves tracers alive so Phase C.3 reattach can resume
    # sessions transparently.)
    $stopped = Stop-DaemonProcesses -Names @($ImageName, $TracerImageName)
    if ($stopped) {
        Write-Host '==> Daemon + tracer process(es) stopped.' -ForegroundColor Green
    } else {
        Write-Host "No $ImageName or $TracerImageName processes running." -ForegroundColor Yellow
        if (Test-Path $HandshakeFile) {
            Remove-Item $HandshakeFile -Force
            Write-Host 'Removed stale handshake.' -ForegroundColor Yellow
        }
    }
}

# Builds first so the daemon is down only for the stop-and-respawn, not
# for the compile. Only the daemon is stopped: the tracers keep their
# sessions alive and the daemon the client spawns reattaches them.
# -AllowRespawn because a native client already open may spawn a fresh
# daemon before the stop's wait ends. The client has no single-instance
# guard, so an open one is left to reconnect rather than joined by a second
# window sharing its layout.
function Invoke-Restart {
    Build-DaemonAndTracer
    [void](Stop-DaemonProcesses -Reason 'restart requested' -AllowRespawn)
    $running = @(Get-Process -Name 'rustling-tulip-native*' -ErrorAction SilentlyContinue)
    if ($running.Count -gt 0) {
        Write-Host '==> Native client already running; it will reconnect to the new daemon.' -ForegroundColor DarkGray
        return
    }
    Start-NativeClient
}

function Assert-Nextest {
    Test-Tool 'cargo' 'Install Rust via https://rustup.rs.'
    Test-Tool 'cargo-nextest' 'Tests run with cargo-nextest; run `.\rt.ps1 setup` to install it.'
}

# The phone app's checks need pnpm. A filtered run (`$Rest`) names exact tests and leaves the checks
# out, so it needs no pnpm.
function Assert-PwaTooling {
    if ($Rest) { return }
    Test-Tool 'pnpm' 'The phone app''s checks need pnpm; run `.\rt.ps1 setup` to install it.'
}

function Invoke-Test {
    Assert-Nextest
    if ($Validate) {
        # -Validate reads nextest's JSON listings, which a gate call would mix its
        # own lines into: re-run this script under one gate and let the child's
        # calls run directly (it is under that gate, Test-UnderGate). Heavy: its
        # nextest listings keep several cores busy.
        if (-not (Test-UnderGate)) {
            Invoke-Gated -Slot heavy -Name test-validate -Command @(
                'pwsh', '-NoProfile', '-File', $PSCommandPath, 'test', '-Validate'
            )
            exit $LASTEXITCODE
        }
        Test-TestMap
        return
    }
    if ($Reached) {
        # -PrintOnly runs nothing, so it needs no tool check.
        if (-not $PrintOnly) { Assert-PwaTooling }
        Invoke-ReachedTest
        return
    }
    if ($PrintOnly) { Write-Host 'full suite'; return }
    Assert-PwaTooling
    Invoke-FullSuite
}

function Invoke-FullSuite {
    Write-Host '==> cargo nextest run --cargo-profile test-release (workspace)...' -ForegroundColor Cyan
    $nextestArgs = @(
        'cargo', 'nextest', 'run', '--manifest-path', $ManifestPath,
        '--workspace', '--cargo-profile', 'test-release'
    )
    if ($Rest) { $nextestArgs += $Rest }
    Invoke-Gated -Slot heavy -Name test -Command $nextestArgs
    $workspaceExit = $LASTEXITCODE
    # The driver specs compile only with the off-by-default `driver` feature, which the workspace run leaves off.
    # A name filter in $Rest that matches no driver test leaves this call empty: not a failure.
    Invoke-FeatureTest -Name test-driver -Package 'rustling-tulip-native' -Features 'driver' `
        -Filter 'test(/^driver::/) | test(/^ui_driver_registry::/) | test(/^ui_driver::/)' -Extra @('--no-tests', 'warn')
    $driverExit = $LASTEXITCODE
    # The phone app's checks come last, and all three steps run even when an earlier suite failed.
    # A test filter names exact tests, so a filtered run leaves the phone app's checks out.
    $pwaExit = 0
    if ($Rest) {
        Write-Host 'phone app checks skipped: a test filter was given' -ForegroundColor DarkGray
    } else {
        Invoke-PwaTest
        $pwaExit = $LASTEXITCODE
    }
    if ($workspaceExit -ne 0) { throw "cargo nextest run failed (exit $workspaceExit)" }
    if ($driverExit -ne 0) { throw "cargo nextest run --features driver failed (exit $driverExit)" }
    if ($pwaExit -ne 0) { throw "phone app checks failed (exit $pwaExit)" }
}

# One nextest call for the tests of one package that compile only with a Cargo feature on, which a
# filterset cannot turn on. The caller reads $LASTEXITCODE.
function Invoke-FeatureTest([string]$Name, [string]$Package, [string]$Features, [string]$Filter, [string[]]$Extra) {
    Write-Host "==> cargo nextest run -p $Package --cargo-profile test-release --features $Features..." -ForegroundColor Cyan
    $nextestArgs = @(
        'cargo', 'nextest', 'run', '--manifest-path', $ManifestPath,
        '-p', $Package, '--cargo-profile', 'test-release', '--features', $Features
    ) + $Extra + @('-E', $Filter)
    if ($Rest) { $nextestArgs += $Rest }
    Invoke-Gated -Slot heavy -Name $Name -Command $nextestArgs
}

# The phone app's checks, in the order a fresh checkout needs them: install, typecheck, then vitest.
# A failed step stops the rest and leaves its exit in $LASTEXITCODE for the caller, which checks
# pnpm first (Assert-PwaTooling).
function Invoke-PwaTest {
    $pwaDir = Join-Path $ScriptDir 'apps/pwa'
    $steps = @(
        @{ Name = 'pwa-install'; Args = @('install', '--frozen-lockfile'); Label = 'pnpm install (apps/pwa)' }
        @{ Name = 'pwa-typecheck'; Args = @('typecheck'); Label = 'pnpm typecheck (apps/pwa)' }
        @{ Name = 'pwa-test'; Args = @('test'); Label = 'pnpm test (apps/pwa)' }
    )
    foreach ($step in $steps) {
        Write-Host "==> $($step.Label)..." -ForegroundColor Cyan
        Invoke-Gated -Slot light -Name $step.Name -Command (@('pnpm', '--dir', $pwaDir) + $step.Args)
        if ($LASTEXITCODE -ne 0) { return }
    }
}

# ---------------------------------------------------------------------------
# Reached tests: changed files -> nextest filters, through tools/test-map.json
# ---------------------------------------------------------------------------

function Get-TestMap {
    return Get-Content -Raw -Path $TestMapPath | ConvertFrom-Json
}

# A glob over repo-relative `/` paths: `**/` is any number of folders, `**`
# anything, `*` and `?` stay inside one path segment.
function ConvertTo-GlobRegex([string]$Glob) {
    $re = [regex]::Escape($Glob)
    $re = $re -replace '\\\*\\\*/', "`u{1}" -replace '\\\*\\\*', "`u{2}"
    $re = $re -replace '\\\*', '[^/]*' -replace '\\\?', '[^/]'
    $re = $re -replace "`u{1}", '(.*/)?' -replace "`u{2}", '.*'
    return "^$re$"
}

function Test-GlobMatch([string]$Path, [object[]]$Globs) {
    foreach ($glob in $Globs) {
        if ($Path -match (ConvertTo-GlobRegex $glob)) { return $true }
    }
    return $false
}

# The commit a reached run diffs against, and how it was chosen. -Base wins;
# else the merge-base of `branch.<name>.base` (or main) with HEAD. When that is
# HEAD itself and the tree is clean (a commit on main), the change is the last
# push's or the last commit's: @{upstream}'s merge-base when it differs, else HEAD~1.
function Get-ReachedBase {
    if ($Base) { return [pscustomobject]@{ Ref = $Base; Label = "-Base $Base" } }
    $branch = (& git -C $ScriptDir rev-parse --abbrev-ref HEAD).Trim()
    $configured = & git -C $ScriptDir config "branch.$branch.base"
    $anchor = if ($LASTEXITCODE -eq 0 -and $configured) { $configured.Trim() } else { 'main' }
    $mergeBase = (& git -C $ScriptDir merge-base $anchor HEAD)
    Test-CargoExitOk "git merge-base $anchor HEAD"
    $mergeBase = $mergeBase.Trim()
    $head = (& git -C $ScriptDir rev-parse HEAD).Trim()
    $clean = -not (& git -C $ScriptDir status --porcelain)
    if ($mergeBase -ne $head -or -not $clean) {
        return [pscustomobject]@{ Ref = $mergeBase; Label = "merge-base of $anchor and HEAD" }
    }
    $upstream = & git -C $ScriptDir merge-base '@{upstream}' HEAD 2>$null
    if ($LASTEXITCODE -eq 0 -and $upstream -and $upstream.Trim() -ne $head) {
        return [pscustomobject]@{ Ref = $upstream.Trim(); Label = "merge-base of @{upstream} and HEAD (HEAD is $anchor's tip, tree clean)" }
    }
    return [pscustomobject]@{ Ref = 'HEAD~1'; Label = "HEAD~1 (HEAD is $anchor's tip, tree clean, no other upstream)" }
}

# Tracked files that differ from the base (committed or not), plus untracked
# ones. A rename counts as both its old and its new path.
function Get-ChangedFile([string]$From) {
    & git -C $ScriptDir rev-parse --verify --quiet "$From^{commit}" *> $null
    if ($LASTEXITCODE -ne 0) { throw "Base '$From' is not a commit in this repository; pass -Base <branch, tag or sha>." }
    $tracked = @(& git -C $ScriptDir -c core.quotePath=false diff --name-only --no-renames $From --)
    Test-CargoExitOk "git diff --name-only $From"
    $untracked = @(& git -C $ScriptDir ls-files --others --exclude-standard)
    Test-CargoExitOk 'git ls-files --others'
    return @($tracked + $untracked | Where-Object { $_ } | Sort-Object -Unique)
}

function Join-Filter([string[]]$Filters) {
    return ($Filters | ForEach-Object { "($_)" }) -join ' | '
}

# Adds a row's filter to the plain set, or, for a row with `features`, to that
# package and feature set's own call (-p <package> --features <features>). A row
# with no filter (the `pwa` one) adds none.
function Add-RowFilter(
    [object]$Row,
    [System.Collections.Generic.List[string]]$Plain,
    [System.Collections.Specialized.OrderedDictionary]$Featured
) {
    if (-not $Row.filter) { return }
    if (-not $Row.features) {
        if (-not $Plain.Contains($Row.filter)) { $Plain.Add($Row.filter) }
        return
    }
    $key = "$($Row.package)|$($Row.features)"
    if (-not $Featured.Contains($key)) {
        $Featured[$key] = [pscustomobject]@{
            Package = $Row.package; Features = $Row.features; Filters = [System.Collections.Generic.List[string]]::new()
        }
    }
    $filters = $Featured[$key].Filters
    if (-not $filters.Contains($Row.filter)) { $filters.Add($Row.filter) }
}

# Maps changed files to one selection: Kind 'full' (a central or unmapped file),
# 'none' (only ignored files) or 'filter' (the matching rows' filters: Filter for
# the plain rows, $null when none, and one FeatureRuns entry per package and
# feature set the rows with `features` name). Pwa is set when a selected row
# carries `pwa`: the phone app's checks run for that selection.
function Resolve-TestSelection([string[]]$Files, [object]$Map) {
    $filters = [System.Collections.Generic.List[string]]::new()
    $featured = [System.Collections.Specialized.OrderedDictionary]::new()
    $pwa = $false
    foreach ($file in $Files) {
        if (Test-GlobMatch $file $Map.central) {
            return [pscustomobject]@{ Kind = 'full'; Reason = "full suite: $file is central" }
        }
        if (Test-GlobMatch $file $Map.ignore) { continue }
        $rows = @($Map.rows | Where-Object { Test-GlobMatch $file $_.paths })
        if ($rows.Count -eq 0) {
            return [pscustomobject]@{ Kind = 'full'; Reason = "full suite: $file is unmapped" }
        }
        foreach ($row in $rows) {
            if ($row.pwa) { $pwa = $true }
            Add-RowFilter -Row $row -Plain $filters -Featured $featured
        }
    }
    if ($filters.Count -eq 0 -and $featured.Count -eq 0 -and -not $pwa) {
        return [pscustomobject]@{ Kind = 'none'; Reason = 'no tests reached' }
    }
    $runs = @($featured.Values | ForEach-Object {
            [pscustomobject]@{ Package = $_.Package; Features = $_.Features; Filter = (Join-Filter $_.Filters) }
        })
    $joined = if ($filters.Count -gt 0) { Join-Filter $filters } else { $null }
    $lines = @()
    if ($joined) { $lines += "reached: $joined" }
    $lines += @($runs | ForEach-Object { "reached (features $($_.Features)): $($_.Filter)" })
    if ($pwa) { $lines += 'reached: phone app checks' }
    return [pscustomobject]@{
        Kind = 'filter'; Reason = ($lines -join "`n"); Filter = $joined; FeatureRuns = $runs; Pwa = $pwa
    }
}

function Invoke-ReachedTest {
    $from = Get-ReachedBase
    $files = Get-ChangedFile $from.Ref
    $selection = Resolve-TestSelection $files (Get-TestMap)
    Write-Host "==> Reached tests against $($from.Ref): $($from.Label) ($($files.Count) changed file(s))" -ForegroundColor Cyan
    Write-Host $selection.Reason
    if ($PrintOnly -or $selection.Kind -eq 'none') { return }
    if ($selection.Kind -eq 'full') { Invoke-FullSuite; return }
    # A reached set may hold only ignored tests (the live specs): not a failure.
    if ($selection.Filter) {
        $nextestArgs = @(
            'cargo', 'nextest', 'run', '--manifest-path', $ManifestPath,
            '--workspace', '--cargo-profile', 'test-release', '--no-tests', 'warn', '-E', $selection.Filter
        )
        if ($Rest) { $nextestArgs += $Rest }
        Invoke-Gated -Slot heavy -Name test-reached -Command $nextestArgs
        Test-CargoExitOk 'cargo nextest run (reached)'
    }
    foreach ($run in $selection.FeatureRuns) {
        $name = 'test-reached-' + ($run.Features -replace '[^A-Za-z0-9_-]', '-')
        Invoke-FeatureTest -Name $name -Package $run.Package -Features $run.Features -Filter $run.Filter -Extra @('--no-tests', 'warn')
        Test-CargoExitOk "cargo nextest run (reached, features $($run.Features))"
    }
    if ($selection.Pwa) {
        if ($Rest) {
            Write-Host 'phone app checks skipped: a test filter was given' -ForegroundColor DarkGray
        } else {
            Invoke-PwaTest
            Test-CargoExitOk 'phone app checks'
        }
    }
}

# Fails when a native source or test file has no row and is not central, when a
# filter names a binary id nextest does not list, or when a row's filter selects
# no test (nextest rejects it, or it matches nothing, ignored tests included).
function Test-TestMap {
    $map = Get-TestMap
    $problems = [System.Collections.Generic.List[string]]::new()
    $native = Join-Path $ScriptDir 'apps/native'
    $sources = @(Get-ChildItem (Join-Path $native 'src') -Filter '*.rs') +
        @(Get-ChildItem (Join-Path $native 'tests') -Filter '*.rs') +
        @(Get-ChildItem (Join-Path $native 'tests/ui') -Filter '*.rs')
    foreach ($item in $sources) {
        $rel = [IO.Path]::GetRelativePath($ScriptDir, $item.FullName) -replace '\\', '/'
        $covered = (Test-GlobMatch $rel $map.central) -or @($map.rows | Where-Object { Test-GlobMatch $rel $_.paths }).Count -gt 0
        if (-not $covered) { $problems.Add("no row and not central: $rel") }
    }
    foreach ($row in $map.rows) {
        if (-not $row.filter -and -not $row.pwa) {
            $problems.Add("no filter and no pwa flag: $($row.paths -join ', ')")
        }
    }
    Test-MapFilterName $map $problems
    if ($problems.Count -gt 0) {
        $problems | ForEach-Object { Write-Host "    $_" -ForegroundColor Red }
        throw "tools/test-map.json has $($problems.Count) problem(s)."
    }
    Write-Host "test map ok: $(@($map.rows).Count) rows; $($sources.Count) native source and test files covered"
}

# nextest's stderr goes to this log; its tail is printed when a listing fails.
function Invoke-NextestList([string]$LogPath, [string[]]$ListArgs) {
    $output = & cargo nextest list --message-format json @ListArgs 2>> $LogPath
    if ($LASTEXITCODE -ne 0) {
        Get-Content -Path $LogPath -Tail 15 | ForEach-Object { Write-Host "    $_" -ForegroundColor DarkGray }
        return $null
    }
    return $output
}

function Test-MapFilterName([object]$Map, [System.Collections.Generic.List[string]]$Problems) {
    $tmp = Join-Path $ScriptDir '.tmp'
    New-Item -ItemType Directory -Force -Path $tmp | Out-Null
    $log = Join-Path $tmp 'test-map-validate.log'
    Set-Content -Path $log -Value '' -NoNewline
    $binariesPath = Join-Path $tmp 'test-map-binaries.json'
    $metadataPath = Join-Path $tmp 'test-map-cargo-metadata.json'
    $listArgs = @('--manifest-path', $ManifestPath, '--workspace', '--cargo-profile', 'test-release', '--list-type', 'binaries-only')
    $binaries = Invoke-NextestList $log $listArgs
    if (-not $binaries) { throw "cargo nextest list failed; see $log" }
    Set-Content -Path $binariesPath -Value $binaries
    & cargo metadata --manifest-path $ManifestPath --format-version 1 --all-features 2>> $log | Set-Content -Path $metadataPath
    Test-CargoExitOk 'cargo metadata'
    $binaryIds = @(($binaries | ConvertFrom-Json -AsHashtable)['rust-binaries'].Keys)
    $text = ($Map.rows | ForEach-Object { $_.filter }) -join "`n"
    foreach ($id in ([regex]::Matches($text, 'binary_id\(([^)]+)\)') | ForEach-Object { $_.Groups[1].Value } | Sort-Object -Unique)) {
        if ($binaryIds -notcontains $id) { $Problems.Add("unknown binary id: $id") }
    }
    $reuse = @('--binaries-metadata', $binariesPath, '--cargo-metadata', $metadataPath, '--run-ignored', 'all')
    foreach ($row in $Map.rows) {
        # A `pwa` row with no filter runs the phone app's checks, not nextest.
        if (-not $row.filter) { continue }
        # A row with `features` lists its package built with them, as its reached call runs it.
        $source = if ($row.features) {
            @('--manifest-path', $ManifestPath, '-p', $row.package, '--cargo-profile', 'test-release',
                '--features', $row.features, '--run-ignored', 'all')
        } else { $reuse }
        $count = Get-RowTestCount $log ($source + @('-E', $row.filter))
        if ($count -lt 1) { $Problems.Add("selects no test ($count): $($row.paths -join ', ') -> $($row.filter)") }
    }
}

# The number of tests a filter selects, or -1 when nextest rejects it.
function Get-RowTestCount([string]$LogPath, [string[]]$ListArgs) {
    $json = Invoke-NextestList $LogPath $ListArgs
    if (-not $json) { return -1 }
    $count = 0
    foreach ($suite in ($json | ConvertFrom-Json -AsHashtable)['rust-suites'].Values) {
        $count += @($suite['testcases'].Values | Where-Object { $_['filter-match']['status'] -eq 'matches' }).Count
    }
    return $count
}

function Invoke-Clippy {
    Test-Tool 'cargo' 'Install Rust via https://rustup.rs.'
    Write-Host '==> agent names stay behind the seam (tools/check-agent-names.ps1)...' -ForegroundColor Cyan
    & pwsh -NoProfile -File (Join-Path $ScriptDir 'tools/check-agent-names.ps1')
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    Write-Host '==> cargo clippy --all-targets --all-features -- -D warnings...' -ForegroundColor Cyan
    $clippyArgs = @('cargo', 'clippy', '--manifest-path', $ManifestPath, '--all-targets', '--all-features')
    if ($Rest) { $clippyArgs += $Rest }
    $clippyArgs += @('--', '-D', 'warnings')
    Invoke-Gated -Slot heavy -Name clippy -Command $clippyArgs
    Test-CargoExitOk 'cargo clippy'
}

function Invoke-Fmt {
    Test-Tool 'cargo' 'Install Rust via https://rustup.rs.'
    Write-Host '==> cargo fmt --all...' -ForegroundColor Cyan
    $fmtArgs = @('cargo', 'fmt', '--manifest-path', $ManifestPath, '--all')
    if ($Rest) { $fmtArgs += $Rest }
    Invoke-Gated -Slot light -Name fmt -Command $fmtArgs
    Test-CargoExitOk 'cargo fmt'
}

function Invoke-Clean {
    Test-Tool 'cargo' 'Install Rust via https://rustup.rs.'
    Write-Host '==> cargo clean...' -ForegroundColor Cyan
    Invoke-Gated -Slot light -Name clean -Command @('cargo', 'clean', '--manifest-path', $ManifestPath)
    Test-CargoExitOk 'cargo clean'
}

# -Features names daemon Cargo features to build with; only native-e2e passes
# any (e2e-loopback-peers), so every other verb builds the shipped daemon.
function Build-DaemonAndTracer([string]$CargoProfile, [string[]]$Features = @()) {
    Assert-Tooling
    $buildArgs = @('build', '--manifest-path', $ManifestPath, '-p', 'daemon', '-p', 'tracer')
    if ($CargoProfile) { $buildArgs += @('--profile', $CargoProfile) }
    elseif ($Release) { $buildArgs += '--release' }
    if ($Features) { $buildArgs += @('--features', (($Features | ForEach-Object { "daemon/$_" }) -join ',')) }
    Write-Host '==> Building daemon + tracer...' -ForegroundColor Cyan
    Invoke-Gated -Slot heavy -Name build-daemon -Command (@('cargo') + $buildArgs)
    Test-CargoExitOk 'cargo build -p daemon -p tracer'
}

function Start-NativeClient {
    [Diagnostics.CodeAnalysis.SuppressMessageAttribute('PSUseShouldProcessForStateChangingFunctions', '',
        Justification = 'Dev script: the calling subcommand is the user gesture.')]
    param()
    # The build goes through the gate; `cargo run` stays up for as long as the
    # user keeps the client open, so it runs directly and holds no slot.
    $buildArgs = @('cargo', 'build', '--manifest-path', $ManifestPath, '-p', 'rustling-tulip-native')
    if ($Release) { $buildArgs += '--release' }
    $modeLabel = if ($Release) { 'release' } else { 'debug' }
    Write-Host "==> Building native client ($modeLabel)..." -ForegroundColor Cyan
    Invoke-Gated -Slot heavy -Name build-native -Command $buildArgs
    Test-CargoExitOk 'cargo build -p rustling-tulip-native'
    $cargoArgs = @('run', '--manifest-path', $ManifestPath, '-p', 'rustling-tulip-native')
    if ($Release) { $cargoArgs += '--release' }
    # Everything after `--` goes to the client, not cargo (the session id).
    if ($Rest) { $cargoArgs += @('--') + $Rest }
    Write-Host "==> Running native client ($modeLabel)..." -ForegroundColor Cyan
    & cargo @cargoArgs
    Test-CargoExitOk 'cargo run -p rustling-tulip-native'
}

function Invoke-Native {
    # The client spawns the daemon when none is running, from the daemon and
    # tracer binaries in the same profile's target dir; build them first.
    Build-DaemonAndTracer
    Start-NativeClient
}

# Runs one of the native client's ignored spec files. The specs start their
# own daemon from the binaries beside the test binary, so the daemon and
# tracer are built first in the same profile (test-release, or release with
# -Release). The specs that start a daemon run one at a time (the serial-live
# test group in .config/nextest.toml): each owns a daemon and, for the smoke specs, a
# client window. The build and the specs run as one gate call, re-entering
# this script under the gate: gated separately, the build and the specs could
# run on different machines, leaving the specs without the daemon binary.
#
# -Features names the native client's Cargo features to build the specs
# with: native-smoke passes driver, so its driven specs can open the client's
# driver endpoint. -Filter is a nextest filterset narrowing the specs, passed
# as `-E`; the re-entry runs the same verb, which passes the same filter.
function Invoke-NativeSpecFile([string]$Verb, [string[]]$TestFiles, [string]$Slot, [string]$Name, [string]$Features, [string]$Filter) {
    Assert-Nextest
    if (-not (Test-UnderGate)) {
        $reentry = @('pwsh', '-NoProfile', '-File', $PSCommandPath, $Verb)
        if ($Release) { $reentry += '-Release' }
        if ($HandsOff) { $reentry += '-HandsOff' }
        Invoke-Gated -Slot $Slot -Name $Name -Command $reentry
        exit $LASTEXITCODE
    }
    $cargoProfile = if ($Release) { 'release' } else { 'test-release' }
    Build-DaemonAndTracer $cargoProfile
    $targets = @($TestFiles | ForEach-Object { '--test'; $_ })
    $names = $TestFiles -join ', '
    Write-Host "==> Running native specs: $names ($cargoProfile)..." -ForegroundColor Cyan
    $specArgs = @(
        'cargo', 'nextest', 'run', '--manifest-path', $ManifestPath,
        '-p', 'rustling-tulip-native', '--cargo-profile', $cargoProfile, '--run-ignored', 'only'
    ) + $targets
    if ($Features) { $specArgs += @('--features', $Features) }
    if ($Filter) { $specArgs += @('-E', $Filter) }
    Invoke-Gated -Slot $Slot -Name $Name -Command $specArgs
    Test-CargoExitOk "cargo nextest run -p rustling-tulip-native ($names)"
}

# The e2e daemon admits loopback peers on its tailnet listener (the
# e2e-loopback-peers feature), so e2e_remote can dial it from this machine.
# That build lands only in target\test-release, which the client's daemon
# lookup never searches; -Release would put it in target\release, which it
# does, so it is refused before anything builds.
#
# Outside a gate, native-e2e is one gate call: it re-enters this script with
# its -Test and -Filter arguments, so the build and the specs run on one
# machine, in the builder's console session (.gate/desktop.toml `session`),
# where the sealed-secret spec finds a Credential Manager. Under a gate it
# builds and runs the specs directly.
function Invoke-NativeE2e {
    if ($Release) {
        throw 'native-e2e builds a test-only daemon (e2e-loopback-peers); it runs in the test-release profile only, so drop -Release.'
    }
    $testFiles = Get-E2eTestFile
    Assert-Nextest
    if (-not (Test-UnderGate)) {
        $reentry = @('pwsh', '-NoProfile', '-File', $PSCommandPath, 'native-e2e')
        if ($Test) { $reentry += @('-Test', ($testFiles -join ',')) }
        if ($Filter) { $reentry += @('-Filter', $Filter) }
        Invoke-Gated -Slot heavy -Name e2e -Command $reentry
        exit $LASTEXITCODE
    }
    Build-DaemonAndTracer 'test-release' -Features @('e2e-loopback-peers')
    $names = $testFiles -join ', '
    Write-Host "==> Running native specs: $names (test-release)..." -ForegroundColor Cyan
    $specArgs = @(
        'cargo', 'nextest', 'run', '--manifest-path', $ManifestPath,
        '-p', 'rustling-tulip-native', '--cargo-profile', 'test-release', '--run-ignored', 'only'
    ) + @($testFiles | ForEach-Object { '--test'; $_ })
    if ($Filter) { $specArgs += @('-E', $Filter) }
    Invoke-Gated -Slot heavy -Name e2e -Command $specArgs
    Test-CargoExitOk "cargo nextest run -p rustling-tulip-native ($names)"
}

# The e2e spec files -Test names (each may hold a comma-separated list, since
# `pwsh -File` passes `a,b` as one string), or all of them; an unknown name
# throws before anything builds.
function Get-E2eTestFile {
    [OutputType([string[]])]
    param()
    $valid = @('e2e_live', 'e2e_recover', 'e2e_remote', 'e2e_ssh', 'e2e_multi_host', 'e2e_update', 'e2e_dispatch')
    if (-not $Test) { return $valid }
    $names = @($Test | ForEach-Object { $_ -split ',' } | ForEach-Object { $_.Trim() } | Where-Object { $_ })
    $unknown = @($names | Where-Object { $_ -notin $valid })
    if ($unknown -or -not $names) {
        throw "native-e2e -Test: unknown spec file '$($unknown -join ', ')'; valid: $($valid -join ', ')."
    }
    return $names
}

function Invoke-NativeSmoke {
    Invoke-NativeSpecFile -Verb native-smoke -TestFiles 'smoke_window', 'ellipsis_real_text' -Slot light -Name smoke -Features driver -Filter 'not test(/live_drive_/)'
}

# The live drive check reads the foreground window and cursor of the desktop
# it runs on, so it is worth something only on a logged-on desktop with real
# input state: .gate/desktop.toml `patterns` routes it to a builder's. Whether
# the gate routes it is known only once the run has started, so the refusal
# sits on this verb's run under the gate: a run on this PC (no GATE_BOX_JOB,
# which only a builder sets) refuses before anything builds, unless -HandsOff.
function Invoke-NativeDriveCheck {
    if ((Test-UnderGate) -and -not $env:GATE_BOX_JOB -and -not $HandsOff) {
        throw 'native-drive-check takes the foreground of this desktop for a few seconds; pass -HandsOff once you have stopped using the mouse and keyboard, or let the gate route it to a builder'
    }
    Invoke-NativeSpecFile -Verb native-drive-check -TestFiles 'smoke_window' -Slot light -Name drive-check -Features driver -Filter 'test(/live_drive_/)'
}

# Writes a PNG of the native client's window showing one view, over a fake
# daemon with fixed content (apps/native/examples/shot.rs). No daemon starts,
# so none is built; the window stays cloaked and never takes focus. The first
# extra argument is the view; the rest go to the example.
function Invoke-NativeShot {
    Assert-Tooling
    $view = if ($Rest) { $Rest[0] } else { 'main' }
    if ($Rest -and $Rest.Count -gt 2) {
        throw "native-shot takes at most two positional arguments (the view and the output PNG), got '$($Rest[2..($Rest.Count - 1)] -join ' ')'; pass the output path with -Out <path>."
    }
    $positional = if ($Rest -and $Rest.Count -gt 1) { $Rest[1] } else { '' }
    $outPath = if ($Out) {
        [IO.Path]::GetFullPath($Out, (Get-Location).Path)
    } elseif ($positional) {
        [IO.Path]::GetFullPath($positional, (Get-Location).Path)
    } else {
        Join-Path -Path $ScriptDir -ChildPath '.tmp' -AdditionalChildPath 'shots', "$view.png"
    }
    $cargoArgs = @(
        'cargo', 'run', '--manifest-path', $ManifestPath,
        '-p', 'rustling-tulip-native', '--example', 'shot'
    )
    if ($Release) { $cargoArgs += '--release' }
    $cargoArgs += @('--', $view, $outPath)
    Write-Host "==> Taking a shot of the native client's '$view' view..." -ForegroundColor Cyan
    Invoke-Gated -Slot heavy -Name "shot-$view-$PID" -Command $cargoArgs
    Test-CargoExitOk 'cargo run -p rustling-tulip-native --example shot'
    Write-Host $outPath
}

# `mac`: one workspace cargo command on the Mac mini builder through the
# gate's pinned run, so the log lands here under .tmp/. The arguments after the
# sub-verb belong to cargo, so they go to tools/rt-mac.ps1, which declares no
# parameters: here PowerShell would bind `--test` to -Test and `-p` to
# -PrintOnly before the body runs.
function Invoke-Mac {
    & pwsh -NoProfile -File (Join-Path $ScriptDir 'tools/rt-mac.ps1') @Rest
    exit $LASTEXITCODE
}

function Show-Help {
    $help = @'
rt.ps1 -- rustling-tulip dev helper

Usage:
  .\rt.ps1 [<command>] [-Release] [-- <extra>]

Commands:
  launch     Build daemon + tracer, then run the native client (default
             if omitted; same as `native`).
  build      Build only: daemon, tracer and native client. Then sweeps
             build output older than 14 days out of target/ (needs
             cargo-sweep; a build without it skips the sweep).
  setup      Install/check Windows build prerequisites via winget (Git,
             Node.js, Rust, C++ Build Tools, cargo-sweep,
             cargo-nextest). Run once after cloning.
  stop       Kill any running daemon and tracers; remove the stale
             handshake.
  restart    Build daemon + tracer, stop the running daemon (sessions
             survive in their tracers), then run the native client (an
             open client is left to reconnect instead).
  test [-Reached [-Base <ref>]] [-PrintOnly] [-Validate]
             `cargo nextest run --cargo-profile test-release` across the
             workspace, then the driver specs with `-p rustling-tulip-native
             --features driver`, then the phone app's checks (`pnpm --dir
             apps/pwa install --frozen-lockfile`, `typecheck` and `test`).
             -Reached: only the tests the change since <ref> reaches
             (tools/test-map.json; a central or unmapped file runs
             everything, and a row flagged `pwa` adds the phone app's
             checks). -PrintOnly: print the selection, run
             nothing. -Validate: check the test map.
  clippy     tools/check-agent-names.ps1, then
             `cargo clippy --all-targets --all-features -- -D warnings`.
  fmt        `cargo fmt --all`.
  clean      `cargo clean`.
  mac check|build|clippy|test [<cargo args>]
             One cargo command on the Mac mini builder (builder@mac-mini,
             SSH on the tailnet) as a heavy gate call, logged at
             .tmp\rt-mac-<sub-verb>.log. check: `cargo check --workspace
             --all-targets`; build: `cargo build --workspace --all-targets`,
             with each --package sent as -p; clippy: tools/check-agent-names.ps1
             here, then `cargo clippy --workspace --all-targets -- -D warnings`
             (never --all-features: `driver` needs Windows); test: `cargo
             nextest run --workspace --cargo-profile test-release`. Extra
             arguments replace the workspace default.
  mac        For an argument that rt.ps1's own parameters would swallow
             (`-p`, `--test`, a bare `--`), call the entry script directly:
             `pwsh -NoProfile -File tools/rt-mac.ps1 check|build|clippy|test
             [<cargo args>]`. RT_MAC_PRINT_ONLY=1 prints the gate command
             line instead of running it.
  native     `cargo build -p daemon -p tracer`, then `cargo run -p
             rustling-tulip-native`. Extra args are passed on (an
             optional session id to focus, or to place in the active tab).
  native-e2e [-Test <file>[,<file>]] [-Filter <filterset>]
             Build daemon (with e2e-loopback-peers) + tracer, then run
             the native client's end-to-end specs (e2e_live, e2e_recover,
             e2e_remote, e2e_ssh, e2e_multi_host, e2e_update, e2e_dispatch)
             against an isolated
             daemon (needs `node`), as one gate call that may run in a builder's
             console session. Test-release only: refuses -Release.
             -Test: only these spec files (default all seven; an unknown
             name fails before anything builds). -Filter: a nextest
             filterset, passed as `-E`.
  native-smoke
             Build daemon + tracer, then run the native client's OS smoke
             specs in a cloaked window that never takes focus; checks it
             connects and that posted keys reach the shell. Leaves out
             the live drive check.
  native-drive-check [-HandsOff]
             Build daemon + tracer, then run only the live drive check: a
             scripted drive of the cloaked client must leave the desktop's
             foreground window and cursor where they were. The gate routes
             it to a builder's logged-on desktop; run on this PC it
             refuses unless -HandsOff says you have stopped using the
             mouse and keyboard.
  native-shot [<view>] [<out.png>] [-Out <path>]
             Write a PNG of the native client's window showing <view>
             (main, main-compact, main-narrow, source-control, diff, settings, settings-claude, spawn, viewer,
             viewer-md, dashboard, dashboard-compact, connections, connections-ssh,
             connections-scan-error, menu, safe-start, panes-accent, panes-accent-chosen, update,
             update-countdown,
             chat, chat-compact, chat-model-picker, summary,
             themes, themes-edit, multi-host, spawn-hosts, settings-hosts, settings-accounts,
             settings-accounts-rows, settings-sounds, settings-toast-position,
             accounts, costs, dispatch, subagents, host-rebind, perf,
             exited, abandoned, empty-main, first-connect, phone-home, phone-sheet, phone-session,
             phone-session-sheet, phone-composer-edit, phone-terminal, phone-linear;
             default main)
             over a fake daemon with fixed content, then print its path.
             <out.png> is the PNG to write; -Out says the same thing.
             Default: .tmp\shots\<view>.png. No daemon starts; the window
             stays cloaked and never takes focus.
  installer [-Unsigned]
             Build the release binaries, sign them with Azure Artifact
             Signing, package them into an NSIS setup exe
             (target\installer\rustling-tulip-<version>-setup.exe), sign
             that too, and print its path. Always release. Needs NSIS 3
             (`winget install NSIS.NSIS`) and, on this PC, SignTool
             (`winget install -e --id Microsoft.WindowsSDK.10.0.26100`), the
             Artifact Signing client tools (`winget install -e --id
             Microsoft.Azure.ArtifactSigningClientTools`), the Azure CLI
             signed in (`az login`) and the signing metadata on G:.
             -Unsigned: build without code signing, for a test build on a
             PC not signed in to Azure.
  help       This message.

`launch` and `native` reuse a running daemon whose protocol matches, even
one from an older build: use `restart` after changing the daemon, tracer
or protocol.

Flags:
  -Release           Use the release profile (build, launch, restart,
                     native, native-smoke, native-shot). native-e2e
                     refuses it: its daemon is a test-only build.
  -Out <path>        The PNG native-shot writes.
  -Reached           test: only the tests the change reaches.
  -Base <ref>        test -Reached: the ref to diff against (default:
                     branch.<name>.base, else main's merge-base).
  -PrintOnly         test: print the selection without running it.
  -Validate          test: check tools/test-map.json.
  -Test <files>      native-e2e: the spec files to run (comma-separated).
  -Filter <set>      native-e2e: a nextest filterset (`-E`).
  -HandsOff          native-drive-check: let it run on this PC.
  -Unsigned          installer: build without code signing.

Examples:
  .\rt.ps1                       # build + run the native client
  .\rt.ps1 build -Release        # release binaries, no launch
  .\rt.ps1 setup                 # install/check build prerequisites
  .\rt.ps1 launch -Release       # build + run the release client
  .\rt.ps1 restart               # rebuild, bounce the daemon, run client
  .\rt.ps1 clippy
  .\rt.ps1 test -Reached         # the tests this branch's change reaches
'@
    Write-Host $help
}

# ---------------------------------------------------------------------------
# Dispatch
# ---------------------------------------------------------------------------

$effective = if ([string]::IsNullOrEmpty($Command)) { 'launch' } else { $Command }

switch ($effective) {
    'build'     { Invoke-Build }
    'launch'    { Invoke-Native }
    'setup'     { Invoke-Setup }
    'stop'      { Invoke-Stop }
    'restart'   { Invoke-Restart }
    'test'      { Invoke-Test }
    'clippy'    { Invoke-Clippy }
    'fmt'       { Invoke-Fmt }
    'clean'     { Invoke-Clean }
    'mac'       { Invoke-Mac }
    'native'    { Invoke-Native }
    'native-e2e'   { Invoke-NativeE2e }
    'native-smoke' { Invoke-NativeSmoke }
    'native-drive-check' { Invoke-NativeDriveCheck }
    'native-shot'  { Invoke-NativeShot }
    'installer'    { Invoke-Installer }
    'help'      { Show-Help }
    default     { throw "Unknown command: $effective" }
}
