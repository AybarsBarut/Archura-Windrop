# Set up the dedicated TAP-Windows bridge for Concurrent mode.
param([string]$TapSetup = (Join-Path $PSScriptRoot 'tap-windows.exe'), [switch]$Uninstall, [switch]$SelfTest)
$ErrorActionPreference = 'Stop'
$aliases = 'windrop', 'windrop-tap', 'windrop-tap-backup'
$creatable = 'windrop', 'windrop-tap'

# Match the radio's ComponentId check. A custom virtual NIC can have the same
# connection name, and other programs can own their own tap0901 interfaces.
function Get-TapGuids {
  $class = 'HKLM:\SYSTEM\CurrentControlSet\Control\Class\{4d36e972-e325-11ce-bfc1-08002be10318}'
  $root = Get-Item -LiteralPath $class
  try {
    foreach ($sub in $root.GetSubKeyNames() -match '^[0-9]{4}$') {
      # PnP can remove a numbered entry between enumeration and lookup.
      $key = $root.OpenSubKey($sub)
      if (-not $key) { continue }
      try {
        $id = [guid]::Empty
        if ($key.GetValue('ComponentId') -eq 'tap0901' -and
            [guid]::TryParse([string]$key.GetValue('NetCfgInstanceId'), [ref]$id)) { $id }
      } finally { $key.Dispose() }
    }
  } finally { $root.Dispose() }
}

function Test-Tap($adapter, $tapGuids) {
  $id = [guid]::Empty
  [guid]::TryParse([string]$adapter.InterfaceGuid, [ref]$id) -and $tapGuids -contains $id
}

function Select-Tap($adapters, $tapGuids) {
  foreach ($alias in $aliases) {
    foreach ($a in $adapters) {
      if ($a.Name -eq $alias -and $a.Status -ne 'Not Present' -and (Test-Tap $a $tapGuids)) { return $a }
    }
  }
}

function Get-TapSelection([bool]$upgrading) {
  for ($attempt = 0; ; $attempt++) {
    $known = @(Get-TapGuids)
    $adapters = @(Get-NetAdapter -IncludeHidden)
    $tap = Select-Tap $adapters $known
    # During upgrades, PnP can expose the old alias and the driver identity at
    # different times. Let the existing TAP settle before creating a fallback.
    $occupied = $adapters.Name | Where-Object { $_ -in $aliases } | Select-Object -First 1
    if ($tap -or $attempt -eq 10 -or (-not $upgrading -and -not $occupied)) {
      return [pscustomobject]@{ Adapter = $tap; Adapters = $adapters }
    }
    Start-Sleep -Milliseconds 500
  }
}

function New-TapName($adapters) {
  foreach ($alias in $creatable) {
    if ($adapters.Name -notcontains $alias) { return $alias }
  }
  throw "Cannot create a dedicated TAP: '$($creatable -join "' and '")' are occupied. No existing adapter was changed."
}

function Get-TapForRemoval($adapters, $tapGuids, $createdGuid) {
  foreach ($a in $adapters) {
    # Names can change. Use the recorded GUID even after a rename, and
    # only fall back to the old canonical alias for pre-marker installs.
    if (-not $a.PnPDeviceID -or -not (Test-Tap $a $tapGuids)) { continue }
    if ($createdGuid) {
      if ($createdGuid -eq [string]([guid]$a.InterfaceGuid)) { $a }
    } elseif ($a.Name -eq 'windrop') { $a }
  }
}

if ($SelfTest) {
  function Adapter($name, $id, $status = 'Disconnected') {
    [pscustomobject]@{ Name = $name; InterfaceGuid = [guid]$id; Status = $status; PnPDeviceID = 'test' }
  }
  $vnic = Adapter 'windrop' '00000000-0000-0000-0000-000000000001'
  $backup = Adapter 'windrop-tap-backup' '00000000-0000-0000-0000-000000000002'
  $vpn = Adapter 'VPN' '00000000-0000-0000-0000-000000000003'
  $alt = Adapter 'windrop-tap' '00000000-0000-0000-0000-000000000004' 'Disabled'
  $canonical = Adapter 'windrop' '00000000-0000-0000-0000-000000000005'
  $supported = $vpn.InterfaceGuid, $backup.InterfaceGuid, $alt.InterfaceGuid, $canonical.InterfaceGuid
  if ((Select-Tap @($vnic,$vpn,$backup) $supported) -ne $backup) { throw 'did not select the existing backup TAP' }
  if ((Select-Tap @($backup,$vnic,$alt) $supported) -ne $alt) { throw 'did not prefer the dedicated alternate TAP' }
  if ((Select-Tap @($backup,$alt,$canonical) $supported) -ne $canonical) { throw 'did not prefer the canonical TAP' }
  $canonical.Status = 'Not Present'
  if ((Select-Tap @($canonical,$backup) $supported) -ne $backup) { throw 'selected a phantom' }
  if ((Select-Tap @($vnic,$vpn) $supported) -or (New-TapName @($vnic,$vpn)) -ne 'windrop-tap' -or
      (New-TapName @($vpn)) -ne 'windrop') { throw 'conflicting or unrelated adapter selected' }
  $blocked = $false
  try { New-TapName @($vnic,$alt) | Out-Null } catch { $blocked = $true }
  if (-not $blocked) { throw 'accepted two occupied creation names' }
  $all = @($vnic,$vpn,$backup,$alt,$canonical)
  $owned = @(Get-TapForRemoval $all $supported ([string]$alt.InterfaceGuid))
  if ($owned.Count -ne 1 -or $owned[0] -ne $alt) { throw 'wrong owned TAPs' }
  $renamed = Adapter 'Renamed by Windows' ([string]$alt.InterfaceGuid)
  $owned = @(Get-TapForRemoval @($vpn,$canonical,$renamed) $supported ([string]$alt.InterfaceGuid))
  if ($owned.Count -ne 1 -or $owned[0] -ne $renamed) { throw 'renamed adapter lost its owner' }
  $legacy = @(Get-TapForRemoval $all $supported '')
  if ($legacy.Count -ne 1 -or $legacy[0] -ne $canonical) { throw 'selected a reused or backup TAP for removal' }

  & {
    $canonical.Status = 'Disconnected'
    $probe = @{ DriverReady = $false }
    function Get-TapGuids { if ($probe.DriverReady) { $supported } }
    function Get-NetAdapter { param([switch]$IncludeHidden) $canonical }
    function Start-Sleep {
      param([int]$Milliseconds)
      if ($probe.DriverReady -or $Milliseconds -ne 500) { throw 'unexpected TAP retry' }
      $probe.DriverReady = $true
    }
    if ((Get-TapSelection $true).Adapter -ne $canonical -or -not $probe.DriverReady) {
      throw 'created a fallback before the existing TAP driver was enumerated'
    }
  }
  'dedicated TAP selection, upgrade retry and uninstall ownership self-test passed'
  return
}

if (-not ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
    [Security.Principal.WindowsBuiltInRole]::Administrator)) { throw 'TAP setup requires an administrator PowerShell.' }

$stateDir = Join-Path $env:ProgramData 'windrop'
$marker = Join-Path $stateDir 'installer-created-tap.guid'
if ($Uninstall) {
  $tapGuids = @(Get-TapGuids)
  $adapters = @(Get-NetAdapter -IncludeHidden)
  $createdGuid = if (Test-Path -LiteralPath $marker -PathType Leaf) { ([string](Get-Content -Raw -LiteralPath $marker)).Trim() }
  foreach ($a in @(Get-TapForRemoval $adapters $tapGuids $createdGuid)) {
    & pnputil.exe /remove-device $a.PnPDeviceID | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "pnputil /remove-device exited $LASTEXITCODE" }
  }
  return
}

$selection = Get-TapSelection ([bool](Get-Service -Name WinDropService -ErrorAction SilentlyContinue))
$tap = $selection.Adapter
$adapters = $selection.Adapters
if (-not $tap) {
  $name = New-TapName $adapters
  $tapinstall = Join-Path $env:ProgramFiles 'TAP-Windows\bin\tapinstall.exe'
  $tapinf = Join-Path $env:ProgramFiles 'TAP-Windows\driver\OemVista.inf'
  $before = @($adapters | ForEach-Object InterfaceGuid)
  function Find-NewTap {
    $known = @(Get-TapGuids)
    $new = @(Get-NetAdapter -IncludeHidden | Where-Object {
      $_.Status -ne 'Not Present' -and $before -notcontains $_.InterfaceGuid -and (Test-Tap $_ $known)
    })
    if ($new.Count -gt 1) { throw 'Several new TAP adapters appeared; cannot identify the installer-created one.' }
    if ($new.Count) { $new[0] }
  }
  if (-not ((Test-Path $tapinstall) -and (Test-Path $tapinf))) {
    if (-not (Test-Path $TapSetup)) { throw "TAP-Windows installer not found: $TapSetup" }
    $p = Start-Process $TapSetup -ArgumentList '/S', '/SELECT_UTILITIES=1' -Wait -PassThru -WindowStyle Hidden
    if ($p.ExitCode -ne 0) { throw "TAP-Windows setup failed ($($p.ExitCode))" }
    Start-Sleep 2
    $tap = Find-NewTap
  }
  if (-not $tap) {
    if (-not (Test-Path $tapinstall)) { throw 'tapinstall.exe is missing after TAP-Windows setup' }
    & $tapinstall install $tapinf tap0901 | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "tapinstall exited $LASTEXITCODE" }
    Start-Sleep 3
    $tap = Find-NewTap
  }
  if (-not $tap) { throw 'no new TAP adapter appeared' }
  New-Item -ItemType Directory -Force $stateDir | Out-Null
  Set-Content -LiteralPath $marker -Value ([string]([guid]$tap.InterfaceGuid)) -Encoding ASCII
  Rename-NetAdapter -InputObject $tap -NewName $name
  "created TAP adapter '$name' ($($tap.InterfaceDescription))"
} else {
  $name = $tap.Name
}

# Refresh the selected instance after rename/enable before configuring IPv4.
$id = [guid]$tap.InterfaceGuid
$deadline = (Get-Date).AddSeconds(30)
$enableRequested = $false
do {
  $tap = Get-NetAdapter -Name $name -IncludeHidden -ErrorAction SilentlyContinue |
         Where-Object { [guid]$_.InterfaceGuid -eq $id -and $_.Status -ne 'Not Present' } | Select-Object -First 1
  if ($tap -and $tap.Status -eq 'Disabled') {
    if (-not $enableRequested) { Enable-NetAdapter -InputObject $tap -Confirm:$false; $enableRequested = $true }
  } elseif ($tap -and $tap.ifIndex -gt 0 -and
            (Get-NetIPInterface -InterfaceIndex $tap.ifIndex -AddressFamily IPv4 -ErrorAction SilentlyContinue)) { break }
  if ((Get-Date) -gt $deadline) { throw "The selected TAP '$name' has no IPv4 interface after 30 s." }
  Start-Sleep -Milliseconds 500
} while ($true)
$index = $tap.ifIndex
Set-NetIPInterface -InterfaceIndex $index -AddressFamily IPv4 -Dhcp Enabled
Get-NetIPAddress -InterfaceIndex $index -AddressFamily IPv4 -PrefixOrigin Manual -ErrorAction SilentlyContinue |
  Remove-NetIPAddress -Confirm:$false -ErrorAction SilentlyContinue
Get-NetRoute -InterfaceIndex $index -DestinationPrefix '0.0.0.0/0' -ErrorAction SilentlyContinue |
  Where-Object Protocol -eq 'NetMgmt' | Remove-NetRoute -Confirm:$false -ErrorAction SilentlyContinue
Set-DnsClientServerAddress -InterfaceIndex $index -ResetServerAddresses
Set-NetIPInterface -InterfaceIndex $index -InterfaceMetric 500 -ErrorAction SilentlyContinue
Get-NetIPInterface -InterfaceIndex $index -AddressFamily IPv4 | Select-Object InterfaceAlias, Dhcp, ConnectionState
