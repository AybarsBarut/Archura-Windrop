# Embedded by recovery.rs. Only driver-exposed settings for this exact PnP instance.
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$adapter = @(Get-NetAdapter -IncludeHidden | Where-Object {
    $_.PnPDeviceID -eq $env:ND_PNP -and $_.Status -ne 'Not Present'
})
if ($adapter.Count -ne 1) { throw 'No unique adapter for recorded instance' }
$name = [System.Management.Automation.WildcardPattern]::Escape($adapter[0].Name)
$props = @(Get-NetAdapterAdvancedProperty -Name $name -AllProperties -IncludeHidden |
    Where-Object {
        ($_.DisplayName -or $_.RegistryKeyword -eq 'NetworkAddress') -and
        $_.RegistryKeyword -and $_.RegistryValue -and $_.Name -eq $adapter[0].Name
    })
if (!$env:ND_RESTORE) {
    $values = @($props | ForEach-Object {
        [pscustomobject]@{ Key = $_.RegistryKeyword; Value = [string[]]$_.RegistryValue }
    })
    ConvertTo-Json -InputObject $values -Compress -Depth 4
    return
}
$values = Get-Content -LiteralPath $env:ND_PROPERTIES -Encoding UTF8 -Raw | ConvertFrom-Json
$failures = 0
foreach ($row in $values) {
    $match = @($props | Where-Object { $_.RegistryKeyword -eq $row.Key })
    if ($match.Count -ne 1) { continue }
    $old = [string[]]$row.Value
    if (($old -join [char]0) -ceq ($match[0].RegistryValue -join [char]0)) { continue }
    try {
        # Bind to the existing CIM object, never create an arbitrary registry value.
        Set-NetAdapterAdvancedProperty -InputObject $match[0] -RegistryValue $old -NoRestart
    } catch { $failures++ }
}
if ($failures) { throw 'Some advanced properties could not be restored' }
