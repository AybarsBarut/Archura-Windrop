# SPDX-License-Identifier: GPL-2.0-only
# Called only by the elevated installer and the built-in modules operation.
param([Parameter(Mandatory)][ValidateSet('Install','Remove')][string]$Action)
$ErrorActionPreference = 'Stop'
if ($PSVersionTable.PSEdition -eq 'Desktop') {
    $env:PSModulePath = @(
        (Join-Path ([Environment]::GetFolderPath('MyDocuments')) 'WindowsPowerShell\Modules'),
        (Join-Path $env:ProgramFiles 'WindowsPowerShell\Modules'),
        (Join-Path $PSHOME 'Modules')
    ) -join ';'
}
$thumbprint = '611E5B662C593A08FF58D14AE22452D198DF6C60'
$sha256 = 'B0B1730ECBC7FF4505142C49F1295E6EDA6BCAED7E2C68C5BE91B5A11001F024'
$marker = Join-Path $PSScriptRoot 'appleid-plus-owned-root.txt'
$physical = "HKLM:\SOFTWARE\Microsoft\SystemCertificates\ROOT\Certificates\$thumbprint"
$owns = (Test-Path -LiteralPath $marker -PathType Leaf) -and
    ([IO.File]::ReadAllText($marker) -ceq $sha256)
if ($Action -eq 'Remove' -and !$owns) { return }
$store = New-Object Security.Cryptography.X509Certificates.X509Store('Root', 'LocalMachine')
$store.Open([Security.Cryptography.X509Certificates.OpenFlags]::ReadWrite)
try {
    $existing = @($store.Certificates | Where-Object Thumbprint -EQ $thumbprint)
    if ($Action -eq 'Remove') {
        # Don't remove policy-managed roots. The marker alone is not enough.
        if (Test-Path -LiteralPath $physical) {
            foreach ($cert in $existing) { $store.Remove($cert) }
        }
        Remove-Item -LiteralPath $marker -Force
        return
    }
    $file = Join-Path $PSScriptRoot 'appleid-plus\apple_root_ca.der'
    $bytes = [IO.File]::ReadAllBytes($file)
    $sha = [Security.Cryptography.SHA256]::Create()
    try { $actual = ([BitConverter]::ToString($sha.ComputeHash($bytes))).Replace('-', '') }
    finally { $sha.Dispose() }
    if ($actual -cne $sha256) {
        throw 'The bundled Apple Root CA does not match its expected fingerprint.'
    }
    if ($existing.Count -gt 0) { return } # never claim a pre-existing root
    $cert = New-Object Security.Cryptography.X509Certificates.X509Certificate2(,$bytes)
    if ($cert.Thumbprint -cne $thumbprint) { throw 'Unexpected Apple Root CA thumbprint.' }
    $store.Add($cert)
    try { [IO.File]::WriteAllText($marker, $sha256) }
    catch { $store.Remove($cert); throw }
} finally {
    $store.Close()
}
