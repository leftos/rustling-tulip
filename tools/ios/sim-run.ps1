#-------------------------------------------------------------------------------
# tools/ios/sim-run.ps1 -- build the phone app, run it in the iPhone Simulator on
# the Mac mini builder and bring back a screenshot of its first screen.
#
# On this PC (no switch) it runs itself with -OnMac as one heavy gate run pinned
# to the Mac (log .tmp/ios-sim-run.log); the gate brings .tmp/ios/*.png back on
# a pass and .tmp/ios/* on a failure. On the Mac (-OnMac) it builds the
# simulator bundle (tools/ios/build.ps1), boots the simulator -Device names on
# iOS 27.0 unless it is already booted, installs and launches the app with
# --keychain-selftest, --share-inbox-selftest and --release-feed-selftest,
# waits for its "phone app started" log line with the background-wake method's
# line before it, then for the Keychain self-test's "phone: keychain self-test
# passed" line, the share inbox self-test's "phone: share inbox self-test
# passed" line and then the release feed self-test's "phone: release feed
# self-test passed (<version>)" line, which names the newest release read over
# the platform TLS verifier (each failing on its "failed" line or after 60 s),
# checks that pluginkit lists the
# share extension (dev.leftos.rustling-tulip.phone.share), takes
# .tmp/ios/sim-first.png, then stops the app and shuts the simulator down again
# if this run booted it.
#
#   pwsh -NoProfile -File tools/ios/sim-run.ps1 [-Device <name>]
#
# -Device is the simulator's name, matched with -like against the available
# devices on the iOS 27.0 runtime, the first match winning (default
# 'iPhone 17'; 'iPad*' picks the first iPad).
#
# Prints the screenshot path on success.
#-------------------------------------------------------------------------------
[CmdletBinding()]
param(
    [switch] $OnMac,
    [string] $Device = 'iPhone 17'
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot '../..')).Path
$MacBuilder = 'builder@mac-mini'
$BundleId = 'dev.leftos.rustling-tulip.phone'
$RuntimeMark = 'iOS-27-0'
$ReadyLine = 'phone app started'
# The two lines together prove the pre-launch call added the background-push
# method: the wake line, and no warning that the class was not registered yet.
$WakeLine = 'phone: background wake method added'
$WakeLateLine = 'phone: the app delegate class is not registered yet'
# The app's Keychain round trip through the device token store pairing uses.
$KeychainArg = '--keychain-selftest'
$KeychainPassLine = 'phone: keychain self-test passed'
$KeychainFailLine = 'phone: keychain self-test failed'
# The app's write and read of one item in the App Group container's share inbox.
$ShareInboxArg = '--share-inbox-selftest'
$ShareInboxPassLine = 'phone: share inbox self-test passed'
$ShareInboxFailLine = 'phone: share inbox self-test failed'
# The app's read of the newest release from the release feed over the platform TLS verifier.
$ReleaseFeedArg = '--release-feed-selftest'
$ReleaseFeedPassLine = 'phone: release feed self-test passed'
$ReleaseFeedFailLine = 'phone: release feed self-test failed'
# The share extension the installed bundle must register with the system.
$ShareId = 'dev.leftos.rustling-tulip.phone.share'
$OutDir = Join-Path $RepoRoot '.tmp/ios'
$Shot = Join-Path $OutDir 'sim-first.png'

function Assert-LastExit([string] $Command) {
    if ($LASTEXITCODE -ne 0) { throw "$Command failed (exit $LASTEXITCODE)" }
}

function Invoke-FromPc {
    # A nested gate call would queue behind the slot this run already holds.
    if ($env:GATE_SLOT_HELD -or $env:GATE_BOX_JOB) {
        throw 'tools/ios/sim-run.ps1: run it from this PC, not inside a gate job'
    }
    New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
    # A screenshot left from an earlier run must not pass for this one.
    if (Test-Path $Shot) { Remove-Item -LiteralPath $Shot }
    $gate = Join-Path $RepoRoot 'tools/gate.ps1'
    $log = Join-Path $RepoRoot '.tmp/ios-sim-run.log'
    & pwsh -NoProfile -File $gate run --builder $MacBuilder --cd $RepoRoot --log $log --timeout 3600 --slot heavy -- `
        pwsh -NoProfile -File tools/ios/sim-run.ps1 -OnMac -Device $Device
    $code = $LASTEXITCODE
    if ($code -ne 0) { exit $code }
    if (-not (Test-Path $Shot)) { throw "the gate passed but brought back no screenshot at $Shot" }
    Write-Output $Shot
}

function Find-Device {
    $json = & xcrun simctl list devices available -j
    Assert-LastExit 'xcrun simctl list devices available -j'
    $runtimes = ($json -join "`n" | ConvertFrom-Json).devices
    $seen = @()
    foreach ($runtime in $runtimes.PSObject.Properties) {
        # Not `$device`: PowerShell names ignore case, so it would be $Device.
        foreach ($candidate in $runtime.Value) {
            $seen += "$($candidate.name) ($($runtime.Name))"
            if ($candidate.name -like $Device -and $runtime.Name -like "*$RuntimeMark") { return $candidate }
        }
    }
    throw "no available device like '$Device' on an iOS 27.0 runtime; found: $($seen -join ', ')"
}

function Start-Simulator([string] $Udid) {
    # Its output goes to the console, never into this function's result.
    & xcrun simctl boot $Udid | Out-Host
    Assert-LastExit "xcrun simctl boot $Udid"
}

function Wait-ForBoot([string] $Udid) {
    & xcrun simctl bootstatus $Udid -b | Out-Host
    Assert-LastExit "xcrun simctl bootstatus $Udid -b"
}

# Leaves nothing from an earlier run in the work folder for this run's
# outputs to bring back.
function Clear-RunFiles {
    New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
    foreach ($name in @('sim-first.png', 'app.log', 'app-err.log')) {
        $path = Join-Path $OutDir $name
        if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path }
    }
}

function Wait-ForReadyLine([string[]] $Logs, [Diagnostics.Process] $Launch) {
    for ($second = 0; $second -lt 60; $second++) {
        # Sampled before the logs are read, so a line written just before the exit counts.
        $ended = $Launch.HasExited
        foreach ($log in $Logs) {
            if ((Test-Path $log) -and (Select-String -LiteralPath $log -SimpleMatch $ReadyLine -Quiet)) { return }
        }
        if ($ended) { break }
        Start-Sleep -Seconds 1
    }
    $tail = foreach ($log in $Logs) { if (Test-Path $log) { Get-Content -LiteralPath $log -Tail 30 } }
    $why = if ($ended) { "the app ended before its '$ReadyLine' line" } else { "no '$ReadyLine' line from the app within 60 s" }
    throw "$why; log tail:`n$($tail -join "`n")"
}

function Assert-WakeLineBeforeReady([string[]] $Logs) {
    foreach ($log in $Logs) {
        if (-not (Test-Path $log)) { continue }
        if (Select-String -LiteralPath $log -SimpleMatch $WakeLateLine -Quiet) {
            throw ("the app delegate class was not registered before launch ('$WakeLateLine' in the app log); " +
                'the background-push method was added late')
        }
    }
    foreach ($log in $Logs) {
        if (-not (Test-Path $log)) { continue }
        $wake = Select-String -LiteralPath $log -SimpleMatch $WakeLine | Select-Object -First 1
        $ready = Select-String -LiteralPath $log -SimpleMatch $ReadyLine | Select-Object -First 1
        if ($wake -and $ready -and $wake.LineNumber -lt $ready.LineNumber) { return }
    }
    throw "no '$WakeLine' line before '$ReadyLine'; the background-push method was not added before launch"
}

# The log lines holding $Line, from every log that exists.
function Get-LogLine([string[]] $Logs, [string] $Line) {
    foreach ($log in $Logs) {
        if (Test-Path $log) { Select-String -LiteralPath $log -SimpleMatch $Line | ForEach-Object { $_.Line } }
    }
}

# Waits up to 60 s for a self-test's pass line; its fail line, or none in time, throws.
function Wait-ForSelfTest([string[]] $Logs, [Diagnostics.Process] $Launch, [string] $Name, [string] $PassLine,
    [string] $FailLine) {
    for ($second = 0; $second -lt 60; $second++) {
        # Sampled before the logs are read: the reads after the loop then see all an exited app wrote.
        $ended = $Launch.HasExited
        $failed = @(Get-LogLine $Logs $FailLine)
        if ($failed.Count -gt 0) { throw "the app's $Name self-test failed:`n$($failed -join "`n")" }
        $passed = @(Get-LogLine $Logs $PassLine)
        if ($passed.Count -gt 0) { $passed | Out-Host; return }
        if ($ended) { break }
        Start-Sleep -Seconds 1
    }
    $failed = @(Get-LogLine $Logs $FailLine)
    if ($failed.Count -gt 0) { throw "the app's $Name self-test failed:`n$($failed -join "`n")" }
    $passed = @(Get-LogLine $Logs $PassLine)
    if ($passed.Count -gt 0) { $passed | Out-Host; return }
    $tail = foreach ($log in $Logs) { if (Test-Path $log) { Get-Content -LiteralPath $log -Tail 30 } }
    $why = if ($ended) { "the app ended before its '$PassLine' line" } else { "no '$PassLine' line from the app within 60 s" }
    throw "$why; log tail:`n$($tail -join "`n")"
}

# The system's plug-in list for the share extension must name it; its line is printed.
function Test-ShareExtension([string] $Udid) {
    $out = @(& xcrun simctl spawn $Udid pluginkit -m -i $ShareId 2>&1 | ForEach-Object { "$_" })
    $code = $LASTEXITCODE
    $out | Out-Host
    if ($code -ne 0) { throw "pluginkit -m -i $ShareId failed (exit $code): $($out -join "`n")" }
    if (-not ($out -match [regex]::Escape($ShareId))) {
        throw "pluginkit does not list the share extension $ShareId; the installed bundle did not register it"
    }
}

function Stop-Run([string] $Udid, [Diagnostics.Process] $Launch, [bool] $Booted) {
    & xcrun simctl terminate $Udid $BundleId
    if ($LASTEXITCODE -ne 0) { Write-Warning "xcrun simctl terminate failed (exit $LASTEXITCODE)" }
    try {
        if ($Launch -and -not $Launch.HasExited) { Stop-Process -Id $Launch.Id -Force }
    }
    catch { Write-Warning "stopping the launch process failed: $_" }
    if ($Booted) {
        & xcrun simctl shutdown $Udid
        if ($LASTEXITCODE -ne 0) { Write-Warning "xcrun simctl shutdown failed (exit $LASTEXITCODE)" }
    }
}

function Invoke-OnMac {
    Clear-RunFiles
    & pwsh -NoProfile -File (Join-Path $PSScriptRoot 'build.ps1') -Target sim
    Assert-LastExit 'tools/ios/build.ps1 -Target sim'
    $app = Join-Path $RepoRoot 'target/ios/aarch64-apple-ios-sim/RustlingTulip.app'
    $sim = Find-Device
    $udid = $sim.udid
    $booted = $false
    $launch = $null
    try {
        if ($sim.state -ne 'Booted') {
            Start-Simulator $udid
            # Set before the wait, so a failed wait still shuts it down.
            $booted = $true
            Wait-ForBoot $udid
        }
        & xcrun simctl install $udid $app
        Assert-LastExit "xcrun simctl install $udid"
        $logs = @((Join-Path $OutDir 'app.log'), (Join-Path $OutDir 'app-err.log'))
        $launch = Start-Process -FilePath 'xcrun' -PassThru -RedirectStandardOutput $logs[0] -RedirectStandardError $logs[1] `
            -ArgumentList @('simctl', 'launch', '--console-pty', '--terminate-running-process', $udid, $BundleId, $KeychainArg,
            $ShareInboxArg, $ReleaseFeedArg)
        Wait-ForReadyLine $logs $launch
        Assert-WakeLineBeforeReady $logs
        Wait-ForSelfTest $logs $launch 'Keychain' $KeychainPassLine $KeychainFailLine
        Wait-ForSelfTest $logs $launch 'share inbox' $ShareInboxPassLine $ShareInboxFailLine
        Wait-ForSelfTest $logs $launch 'release feed' $ReleaseFeedPassLine $ReleaseFeedFailLine
        Test-ShareExtension $udid
        & xcrun simctl io $udid screenshot $Shot
        Assert-LastExit "xcrun simctl io $udid screenshot"
    }
    finally {
        Stop-Run $udid $launch $booted
    }
    Write-Output $Shot
}

if ($OnMac) {
    if (-not $IsMacOS) { throw 'tools/ios/sim-run.ps1 -OnMac runs on the Mac' }
    Invoke-OnMac
}
else {
    Invoke-FromPc
}
