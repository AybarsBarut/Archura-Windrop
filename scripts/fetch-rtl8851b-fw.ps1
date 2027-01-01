# Materializes the RTL8851B NICCE C arrays used by the experimental Kestrel
# USB bring-up. The vendor tree is pinned by commit; the generator keeps only
# the normal-role images and writes into the ignored devourer dependency.
$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
$ref = Join-Path $repo 'third_party\rtl8851bu-ref'
$commit = 'de6d926fecd74a49a772eac90bb737e87af8e917'
$vendorPath = 'phl/hal_g6/mac/fw_ax/rtl8851b/hal8851b_fw.c'
$vendorFile = Join-Path $ref 'hal8851b_fw_vendor.c'
$devourerRoot = Join-Path $repo 'third_party\winawdl\upstream\devourer'
$out = Join-Path $devourerRoot 'hal'

if (-not (Test-Path (Join-Path $ref '.git'))) {
  New-Item -ItemType Directory -Force (Split-Path $ref -Parent) | Out-Null
  git clone --quiet --filter=blob:none --no-checkout https://github.com/miftahfaridhh/rtl8851bu.git $ref
  if ($LASTEXITCODE -ne 0) { throw 'RTL8851BU vendor reference clone failed' }
}
# Resolve the pinned commit and blob through git's promisor without checking
# out the full kernel-style vendor tree.
$exists = & git -C $ref cat-file -e "$commit`:$vendorPath" 2>$null
if ($LASTEXITCODE -ne 0) {
  & git -C $ref fetch --quiet --depth 1 origin $commit
  if ($LASTEXITCODE -ne 0) { throw "RTL8851BU vendor commit $commit not fetched" }
}
$lines = & git -C $ref show "$commit`:$vendorPath"
if ($LASTEXITCODE -ne 0 -or -not $lines) { throw 'RTL8851BU vendor firmware source unavailable' }
[IO.File]::WriteAllLines($vendorFile, $lines, [Text.Encoding]::ASCII)
& python -I (Join-Path $PSScriptRoot 'extract_rtl8851b_fw.py') $vendorFile $out
if ($LASTEXITCODE -ne 0) { throw 'RTL8851B firmware extraction failed' }

# Materialize the two per-die vendor HAL directories and copy them into the
# ignored devourer tree. Fresh copies keep patch-radio-8851bu.py reproducible.
$vendorRoot = Join-Path $ref 'phl\hal_g6\phy'
$maps = @(
  @('bb\halbb_8851b', 'hal\halbb\g6\vendor\halbb_8851b'),
  @('rf\halrf_8851b', 'hal\halrf\g6\vendor\halrf_8851b')
)
foreach ($map in $maps) {
  $srcRel = $map[0] -replace '\\', '/'
  $src = Join-Path $vendorRoot $map[0]
  $dst = Join-Path $devourerRoot $map[1]
  New-Item -ItemType Directory -Force $src, $dst | Out-Null
  $relPaths = & git -C $ref ls-tree -r --name-only $commit -- "phl/hal_g6/phy/$srcRel"
  if ($LASTEXITCODE -ne 0 -or -not $relPaths) { throw "RTL8851B vendor tree missing: $srcRel" }
  foreach ($rel in $relPaths) {
    $local = Join-Path $ref ($rel -replace '/', '\')
    if (-not (Test-Path -LiteralPath $local)) {
      $ok = $false
      for ($try = 0; $try -lt 4 -and -not $ok; $try++) {
        $lines = & git -C $ref show "$commit`:$rel"
        if ($LASTEXITCODE -eq 0 -and $lines) {
          New-Item -ItemType Directory -Force (Split-Path $local -Parent) | Out-Null
          [IO.File]::WriteAllLines($local, $lines, [Text.UTF8Encoding]::new($false))
          $ok = $true
        }
      }
      if (-not $ok) { throw "could not materialize $rel" }
    }
    Copy-Item -LiteralPath $local -Destination (Join-Path $dst (Split-Path $rel -Leaf)) -Force
  }
}
'RTL8851B firmware and BB/RF vendor sources ready'
