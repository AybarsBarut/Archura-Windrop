# Isolated Apple ID Plus test. Never imports or overwrites the core identity.
[CmdletBinding()]
param(
    [string]$Helper,
    [string]$Config
)
$ErrorActionPreference = 'Stop'

$stopAtCode = $false
$email = $null
$password = $null

if ($Config) {
    $configPath = (Resolve-Path -LiteralPath $Config).Path
    $cfg = Get-Content -LiteralPath $configPath -Raw -Encoding UTF8 | ConvertFrom-Json
    $names = @($cfg.PSObject.Properties.Name)
    if (($names -contains 'armed') -and (-not [bool]$cfg.armed)) {
        throw "Set `"armed`": true in $configPath after filling email and password."
    }
    if ((-not $Helper) -and ($names -contains 'helper')) { $Helper = [string]$cfg.helper }
    if ($names -contains 'email') { $email = [string]$cfg.email }
    if ($names -contains 'password') { $password = [string]$cfg.password }
    if ($names -contains 'stop_at_code') { $stopAtCode = [bool]$cfg.stop_at_code } else { $stopAtCode = $true }
    if (-not $email -or -not $password) { throw "Fill email and password locally in $configPath." }
}

if (-not $Helper) { throw 'Provide -Helper or put "helper" in the config file.' }
$helperPath = (Resolve-Path -LiteralPath $Helper).Path
if ([IO.Path]::GetFileName($helperPath) -ne 'appleid-plus.exe') {
    throw 'Select the isolated appleid-plus.exe, not the production appleid.exe.'
}
$anisettePath = Join-Path ([IO.Path]::GetDirectoryName($helperPath)) 'appleid-anisette.exe'
if (-not (Test-Path -LiteralPath $anisettePath -PathType Leaf)) {
    throw "Missing $anisettePath. Build the 32-bit appleid-anisette crate and copy appleid-anisette.exe next to appleid-plus.exe."
}
if (-not $env:LOCALAPPDATA) { throw 'LOCALAPPDATA is unavailable.' }
$testRoot = Join-Path $env:LOCALAPPDATA ('Windrop\AppleIdPlusTests\' + [Guid]::NewGuid().ToString('N'))
Write-Host 'Isolated Apple ID Plus test; the installed account is untouched.'
Write-Host 'Keep security keys enabled. If you temporarily disable ADP, restore it after testing.'
Write-Host 'First use may download Apple components for anisette.'
Write-Host "Isolated output: $testRoot"
if (-not $Config) {
    if ((Read-Host 'Proceed with Apple sign-in? Type YES') -cne 'YES') { return }
    $email = Read-Host 'Apple Account email'
    if ([string]::IsNullOrWhiteSpace($email)) { throw 'No email entered.' }
    $secure = Read-Host 'Password (local input only)' -AsSecureString
    $pointer = [Runtime.InteropServices.Marshal]::SecureStringToBSTR($secure)
    $password = [Runtime.InteropServices.Marshal]::PtrToStringBSTR($pointer)
    [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($pointer)
    $pointer = [IntPtr]::Zero
    $secure.Dispose()
    $secure = $null
}

$proc = $null
$inputWriter = $null
$pointer = [IntPtr]::Zero
$plain = $null
$json = $null
$terminal = $false
$reachedCode = $false
$stoppedAtCode = $false
try {
    $start = New-Object System.Diagnostics.ProcessStartInfo
    $start.FileName = $helperPath
    $start.Arguments = '--json'
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardInput = $true
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $start.StandardOutputEncoding = [Text.UTF8Encoding]::new($false)
    $start.StandardErrorEncoding = [Text.UTF8Encoding]::new($false)
    # Prevent inherited diagnostics/configuration from leaking or changing this run.
    foreach ($key in @('APPLEID_LOG', 'APPLEID_SEPARATE_USER', 'APPLEID_CLIENT_INFO', 'APPLEID_USER_AGENT', 'APPLEID_FORCE', 'APPLEID_LANG')) {
        $start.EnvironmentVariables.Remove($key)
    }
    $start.EnvironmentVariables['APPLEID_OUT'] = $testRoot
    $proc = New-Object System.Diagnostics.Process
    $proc.StartInfo = $start
    if (-not $proc.Start()) { throw 'Could not start the helper.' }
    $stderr = $proc.StandardError.ReadToEndAsync()
    $inputWriter = [IO.StreamWriter]::new($proc.StandardInput.BaseStream, [Text.UTF8Encoding]::new($false))
    $json = @{ email = $email.Trim(); password = $password; model = 'MacPro7,1' } | ConvertTo-Json -Compress
    $inputWriter.WriteLine($json)
    $inputWriter.Flush()
    $password = $null
    $plain = $null
    $json = $null
    while ($null -ne ($line = $proc.StandardOutput.ReadLine())) {
        try { $event = $line | ConvertFrom-Json } catch { Write-Host 'Ignored non-JSON helper output.'; continue }
        switch ($event.ev) {
            'status' { Write-Host $event.msg }
            'progress' { Write-Host 'Downloading Apple components...' }
            'done' { $terminal = $true; Write-Host 'Helper reports identity created. Not imported; live AirDrop remains to be tested.' }
            'later' { $terminal = $true; Write-Host 'Session created but AirDrop identity is pending. This is not full success.' }
            'error' { $terminal = $true; Write-Host "Failed: $($event.msg)" }
            'need_code' {
                $reachedCode = $true
                $sent = [bool]$event.sent
                Write-Host "Reached verification-code stage (device push sent: $sent)."
                if ($stopAtCode) {
                    $stoppedAtCode = $true
                    Write-Host 'PASS: reached verification-code stage; no code was submitted and nothing was imported.'
                    break
                }
                $secureCode = Read-Host 'Verification code (local input only)' -AsSecureString
                $pointer = [Runtime.InteropServices.Marshal]::SecureStringToBSTR($secureCode)
                $plain = [Runtime.InteropServices.Marshal]::PtrToStringBSTR($pointer)
                [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($pointer)
                $pointer = [IntPtr]::Zero
                $secureCode.Dispose()
                $secureCode = $null
                $json = @{ code = $plain } | ConvertTo-Json -Compress
                $inputWriter.WriteLine($json)
                $inputWriter.Flush()
                $plain = $null
                $json = $null
            }
            default { Write-Host "Helper event: $($event.ev)" }
        }
        if ($stoppedAtCode) { break }
    }
    if ($stoppedAtCode) {
        Write-Host "Test files remain locally at: $testRoot"
        Write-Host 'Restore ADP if you temporarily disabled it.'
        return
    }
    $inputWriter.Dispose()
    $inputWriter = $null
    $proc.WaitForExit()
    # Do not dump arbitrary stderr: it may contain third-party diagnostic material.
    if (-not [string]::IsNullOrWhiteSpace($stderr.GetAwaiter().GetResult())) {
        Write-Warning 'Helper also emitted stderr; omitted to avoid disclosing diagnostic secrets.'
    }
    if ($proc.ExitCode -ne 0) { throw "Helper exited with code $($proc.ExitCode)." }
    if (-not $terminal) { throw 'Helper exited without a terminal result.' }
    Write-Host "Test files remain locally at: $testRoot"
    Write-Host 'Do not share this directory. Restore ADP if you temporarily disabled it.'
} finally {
    if ($pointer -ne [IntPtr]::Zero) { [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($pointer) }
    $plain = $null
    $json = $null
    $password = $null
    $email = $null
    if ($null -ne $inputWriter) {
        try { $inputWriter.Dispose() } catch { }
    }
    if ($null -ne $proc) {
        try { if (-not $proc.HasExited) { $proc.Kill(); $proc.WaitForExit() } } finally { $proc.Dispose() }
    }
}
