<#
.SYNOPSIS
    Checks how the iOS simulator scripts in tools/ios wait for the app's log lines.

.DESCRIPTION
    Each case takes a wait function out of its script's syntax tree, so the script itself never
    runs and nothing reaches the Mac mini. Start-Sleep is mocked, so no case waits on a clock.

    Run it with: pwsh -NoProfile -Command "Invoke-Pester -Path tools/ios/sim-notify.tests.ps1 -Output Detailed"
#>

BeforeAll {
    # A script block that defines one function of a script in tools/ios; dot-source it.
    function Get-WaitFunction {
        param([string] $Script, [string] $Name)
        $path = Join-Path $PSScriptRoot $Script
        $errors = $null
        $ast = [System.Management.Automation.Language.Parser]::ParseFile($path, [ref] $null, [ref] $errors)
        if ($errors.Count -gt 0) { throw "$Script does not parse: $($errors -join '; ')" }
        $found = $ast.Find({
                param($node)
                $node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -eq $Name
            }, $true)
        if (-not $found) { throw "$Script has no function $Name" }
        return [scriptblock]::Create($found.Extent.Text)
    }

    function Start-ExitedProcess {
        $process = Start-Process pwsh -ArgumentList '-NoProfile', '-Command', 'exit 0' -PassThru -NoNewWindow
        $process.WaitForExit()
        return $process
    }
}

Describe 'tools/ios/sim-notify.ps1 Wait-ForLine' {
    BeforeEach {
        . (Get-WaitFunction 'sim-notify.ps1' 'Wait-ForLine')
        $log = Join-Path $TestDrive 'app.log'
        Set-Content -LiteralPath $log -Value 'nothing yet'
        Mock Start-Sleep {}
    }

    It 'takes an answer written at the 360th poll while the app runs' {
        $script:polls = 0
        Mock Start-Sleep {
            $script:polls++
            if ($script:polls -eq 360) { Add-Content -LiteralPath $log -Value 'the answer' }
        }
        { Wait-ForLine @($log) (Get-Process -Id $PID) @('the answer') } | Should -Not -Throw
    }

    It 'says the app ended when the launch process has exited' {
        $launch = Start-ExitedProcess
        { Wait-ForLine @($log) $launch @('the answer') } | Should -Throw '*the app ended*'
    }

    It 'takes a line in the log of an exited process' {
        Add-Content -LiteralPath $log -Value 'the answer'
        $launch = Start-ExitedProcess
        { Wait-ForLine @($log) $launch @('the answer') } | Should -Not -Throw
    }

    It 'says it hung after 600 polls with no answer' {
        { Wait-ForLine @($log) (Get-Process -Id $PID) @('the answer') } | Should -Throw '*hung*'
        Should -Invoke Start-Sleep -Times 600 -Exactly
    }
}

Describe 'tools/ios/sim-notify.ps1 refused permission' {
    BeforeEach {
        . (Get-WaitFunction 'sim-notify.ps1' 'Assert-NotRefused')
        . (Get-WaitFunction 'sim-notify.ps1' 'Assert-PushHook')
        . (Get-WaitFunction 'sim-notify.ps1' 'Wait-ForLine')
        $GrantedLine = 'phone: provisional push permission granted'
        $RefusedLine = 'phone: provisional push permission refused'
        $HookLines = @('phone: the app delegate received a device token')
        $ZombieMark = 'message sent to deallocated instance'
        $log = Join-Path $TestDrive 'app.log'
        Set-Content -LiteralPath $log -Value 'nothing yet'
        Mock Start-Sleep {}
    }

    It 'says iOS refused when the log holds the refused line' {
        Add-Content -LiteralPath $log -Value $RefusedLine
        { Assert-NotRefused @($log) } | Should -Throw '*refused*nothing yet*'
    }

    It 'passes a log with the granted line' {
        Add-Content -LiteralPath $log -Value $GrantedLine
        { Assert-NotRefused @($log) } | Should -Not -Throw
    }

    It 'passes a log with neither line' {
        { Assert-NotRefused @($log) } | Should -Not -Throw
    }

    It 'ends the wait for the granted line at once on the refused line' {
        Add-Content -LiteralPath $log -Value $RefusedLine
        { Assert-PushHook @($log) (Get-Process -Id $PID) } | Should -Throw "iOS refused the app's provisional push permission*"
        Should -Invoke Start-Sleep -Times 0 -Exactly
    }
}

Describe 'tools/ios/<Script> <Name>' -ForEach @(
    @{ Script = 'sim-open.ps1'; Name = 'Wait-ForLine' }
    @{ Script = 'sim-share.ps1'; Name = 'Wait-ForLine' }
    @{ Script = 'sim-run.ps1'; Name = 'Wait-ForReadyLine' }
) {
    BeforeEach {
        . (Get-WaitFunction $Script $Name)
        $log = Join-Path $TestDrive 'app.log'
        Set-Content -LiteralPath $log -Value 'nothing yet'
        # sim-run.ps1's function reads the line from its script's variable; the others take it.
        $ReadyLine = 'the answer'
        $rest = if ($Name -eq 'Wait-ForLine') { , @($ReadyLine) } else { @() }
        Mock Start-Sleep {}
    }

    It 'says the app ended when the launch process has exited' {
        $launch = Start-ExitedProcess
        { & $Name @($log) $launch @rest } | Should -Throw '*the app ended*'
    }

    It 'gives up within 60 s while the app runs and stays silent' {
        { & $Name @($log) (Get-Process -Id $PID) @rest } | Should -Throw '*within 60 s*'
    }
}
