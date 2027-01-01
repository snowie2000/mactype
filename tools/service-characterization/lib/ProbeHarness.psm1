Set-StrictMode -Version Latest

$script:Utf8WithoutBom = [System.Text.UTF8Encoding]::new($false)

function Get-SelectedArchitectures {
    param(
        [Parameter(Mandatory)] [string] $Requested,
        [Parameter(Mandatory)] [string] $CaseDefault
    )

    $selection = if ($Requested -eq 'Auto') { $CaseDefault } else { $Requested }
    if ($selection -eq 'Both') {
        return @('x86', 'x64')
    }
    return @($selection)
}

function Resolve-ProbeExecutable {
    param(
        [Parameter(Mandatory)] [string] $Root,
        [Parameter(Mandatory)] [string] $Kind,
        [Parameter(Mandatory)] [string] $TargetArchitecture
    )

    $suffix = if ($TargetArchitecture -eq 'x64') { '64' } else { '32' }
    $fileName = "probe-$Kind$suffix.exe"
    $candidates = @(
        (Join-Path (Join-Path $Root $TargetArchitecture) $fileName),
        (Join-Path $Root $fileName),
        (Join-Path (Join-Path $Root 'Release') $fileName)
    )
    foreach ($candidate in $candidates) {
        if (Test-Path -LiteralPath $candidate -PathType Leaf) {
            return (Resolve-Path -LiteralPath $candidate).Path
        }
    }
    $recursive = Get-ChildItem -LiteralPath $Root -Filter $fileName -File -Recurse `
        -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($null -eq $recursive) {
        throw "Could not find $fileName under $Root"
    }
    return $recursive.FullName
}

function ConvertTo-NativeArgument {
    param([Parameter(Mandatory)] [AllowEmptyString()] [string] $Value)

    if ($Value -notmatch '[\s"]') {
        return $Value
    }
    return '"' + ($Value -replace '(\\*)"', '$1$1\"' -replace '(\\+)$', '$1$1') + '"'
}

function Get-ProbeSignature {
    param(
        [Parameter(Mandatory)] $Result,
        [Parameter(Mandatory)] [string] $ResultPath
    )

    if ($Result.probeKind -eq 'spawn-tree') {
        $parts = [System.Collections.Generic.List[string]]::new()
        foreach ($node in $Result.nodes | Sort-Object level) {
            if (-not $node.present -or
                -not (Test-Path -LiteralPath $node.artifact -PathType Leaf)) {
                throw "Missing spawn-tree node artifact: $($node.role)"
            }
            $nodeResult = Get-Content -LiteralPath $node.artifact -Raw | ConvertFrom-Json
            $parts.Add(
                "$($node.role):$($nodeResult.architecture):" +
                "$($nodeResult.mactypeModuleLoaded):$($nodeResult.mactypeVersion):" +
                "$($nodeResult.renderFingerprint)"
            )
        }
        return $parts -join '|'
    }
    if ($Result.schemaVersion -ne 1 -or
        $Result.renderFingerprint -notmatch '^sha256:[0-9a-f]{64}$') {
        throw "Invalid probe result contract: $ResultPath"
    }
    $moduleName = if ($Result.mactypeModulePath) {
        Split-Path -Leaf $Result.mactypeModulePath
    } else {
        ''
    }
    return "$($Result.architecture)|$($Result.mactypeModuleLoaded)|" +
        "$moduleName|$($Result.mactypeVersion)|$($Result.renderFingerprint)"
}

function Get-ProbeDeadlineMilliseconds {
    param(
        [Parameter(Mandatory)] [string] $ProbeKind,
        [Parameter(Mandatory)] [int] $Wait
    )

    $deadline = if ($ProbeKind -eq 'spawn-tree') {
        [int64] $Wait * 5 + 20000
    } else {
        [int64] $Wait + 10000
    }
    return [int] [Math]::Min($deadline, [int]::MaxValue)
}

function Stop-TimedOutProbeTree {
    param([Parameter(Mandatory)] [System.Diagnostics.Process] $Process)

    $cleanupError = $null
    try {
        $Process.Kill($true)
    } catch {
        try {
            if (-not $Process.HasExited) {
                $cleanupError = $_.Exception.Message
            }
        } catch {
            $cleanupError = $_.Exception.Message
        }
    }
    try {
        if (-not $Process.WaitForExit(5000)) {
            $cleanupError = 'process tree did not exit within the cleanup deadline'
        }
    } catch {
        $cleanupError = $_.Exception.Message
    }
    return $cleanupError
}

function Get-ServiceQueryCapture {
    param(
        [Parameter(Mandatory)] [string] $Name,
        [Parameter(Mandatory)] [string] $Path
    )

    $output = & "$env:SystemRoot\System32\sc.exe" queryex $Name 2>&1 | Out-String
    $exitCode = if ($null -eq $LASTEXITCODE) { 1 } else { [int] $LASTEXITCODE }
    [System.IO.File]::WriteAllText($Path, $output, $script:Utf8WithoutBom)
    return $exitCode
}

function Invoke-ProbeTrial {
    param(
        [Parameter(Mandatory)] [string] $Executable,
        [Parameter(Mandatory)] [string] $ProbeKind,
        [Parameter(Mandatory)] [string] $TargetArchitecture,
        [Parameter(Mandatory)] [string] $OutputPath,
        [Parameter(Mandatory)] [string] $TrialDirectory,
        [Parameter(Mandatory)] [int] $Wait,
        [string] $OppositeTreeExecutable
    )

    $arguments = @('--out', $OutputPath, '--wait-ms', $Wait.ToString())
    if ($ProbeKind -eq 'spawn-tree' -and $OppositeTreeExecutable) {
        $arguments += @(
            '--child-exe', $OppositeTreeExecutable,
            '--grandchild-exe', $Executable
        )
    }
    $stdout = Join-Path $TrialDirectory 'stdout.txt'
    $stderr = Join-Path $TrialDirectory 'stderr.txt'
    $argumentLine = ($arguments | ForEach-Object { ConvertTo-NativeArgument $_ }) -join ' '
    $process = Start-Process -FilePath $Executable -ArgumentList $argumentLine `
        -PassThru -RedirectStandardOutput $stdout -RedirectStandardError $stderr
    $deadline = Get-ProbeDeadlineMilliseconds -ProbeKind $ProbeKind -Wait $Wait
    $valid = $false
    $signature = $null
    $parseError = $null
    $exitCode = 1460
    if (-not $process.WaitForExit($deadline)) {
        $cleanupError = Stop-TimedOutProbeTree -Process $process
        $parseError = "Probe timed out after $deadline ms"
        if ($cleanupError) {
            $parseError += "; cleanup uncertain: $cleanupError"
        }
    } else {
        $exitCode = $process.ExitCode
    }
    if ($exitCode -eq 0 -and
        (Test-Path -LiteralPath $OutputPath -PathType Leaf)) {
        try {
            $result = Get-Content -LiteralPath $OutputPath -Raw | ConvertFrom-Json
            $signature = Get-ProbeSignature -Result $result -ResultPath $OutputPath
            $valid = $true
        } catch {
            $parseError = $_.Exception.Message
        }
    }
    return [pscustomobject] [ordered]@{
        architecture = $TargetArchitecture
        probeKind = $ProbeKind
        executable = $Executable
        result = [System.IO.Path]::GetRelativePath(
            (Split-Path -Parent $TrialDirectory),
            $OutputPath
        )
        stdout = [System.IO.Path]::GetRelativePath(
            (Split-Path -Parent $TrialDirectory),
            $stdout
        )
        stderr = [System.IO.Path]::GetRelativePath(
            (Split-Path -Parent $TrialDirectory),
            $stderr
        )
        exitCode = $exitCode
        valid = $valid
        signature = $signature
        parseError = $parseError
    }
}

Export-ModuleMember -Function @(
    'Get-SelectedArchitectures',
    'Resolve-ProbeExecutable',
    'Get-ServiceQueryCapture',
    'Invoke-ProbeTrial'
)
