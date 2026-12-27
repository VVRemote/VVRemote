# Offline checks with small ZIP fixtures. No compiler or network is needed.
$ErrorActionPreference = "Stop"
$expand = "$PSScriptRoot/expand_verified_sdk.ps1"
$temp = [IO.Directory]::CreateTempSubdirectory("vv-sdk-test-")
$root = $temp.FullName
try {
  $payload = "$root/sdk.h"
  Set-Content -LiteralPath $payload -Value "verified"
  Compress-Archive -LiteralPath $payload -DestinationPath "$root/good.zip"
  Set-Content -LiteralPath $payload -Value "invalid"
  Compress-Archive -LiteralPath $payload -DestinationPath "$root/bad.zip"
  $params = @{
    Uri = "https://example.invalid/sdk.zip"
    Sha256 = (Get-FileHash -LiteralPath "$root/good.zip" -Algorithm SHA256).Hash.ToLowerInvariant()
    Cache = "$root/cache"
  }
  $mock = @{ downloads = 0; file = "$root/good.zip" }
  function Invoke-WebRequest([uri]$Uri, [string]$OutFile) {
    if ($Uri -ne $params.Uri) { throw "Unexpected SDK URL" }
    $mock.downloads++
    Copy-Item -LiteralPath $mock.file -Destination $OutFile
  }

  $cold = & $expand @params -Destination "$root/cold"
  $warm = & $expand @params -Destination "$root/warm"
  if ($mock.downloads -ne 1) { throw "Verified cache entry was not reused" }

  Copy-Item -LiteralPath "$root/bad.zip" -Destination "$root/cache/sdk.zip" -Force
  $repaired = & $expand @params -Destination "$root/repaired"
  if ($mock.downloads -ne 2) { throw "Corrupt cache entry was not replaced" }
  foreach ($source in $cold, $warm, $repaired) {
    if ($source.Uri -cne $params.Uri -or $source.Sha256 -cne $params.Sha256) {
      throw "Incorrect SDK provenance"
    }
  }
  foreach ($case in "cold", "warm", "repaired") {
    if ((Get-Content -LiteralPath "$root/$case/sdk.h") -ne "verified") { throw "Invalid data in $case" }
  }

  $mock.file = "$root/bad.zip"
  $params.Cache = "$root/empty"
  try {
    & $expand @params -Destination "$root/rejected"
    throw "Accepted an invalid download"
  } catch {
    if ($_.Exception.Message -ne "SHA-256 mismatch for sdk.zip") { throw }
  }
  if ((Test-Path -LiteralPath "$root/rejected/sdk.h") -or (Test-Path -LiteralPath "$root/empty/sdk.zip")) {
    throw "Unverified data was extracted or cached"
  }
} finally {
  if ($temp.Parent.FullName -eq [IO.Path]::TrimEndingDirectorySeparator([IO.Path]::GetTempPath()) -and
      $temp.Name.StartsWith("vv-sdk-test-")) {
    Remove-Item -LiteralPath $root -Recurse -Force
  }
}
