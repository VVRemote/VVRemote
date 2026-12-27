param(
  [Parameter(Mandatory)][uri]$Uri,
  [Parameter(Mandatory)][ValidatePattern('^[0-9a-f]{64}$')][string]$Sha256,
  [Parameter(Mandatory)][string]$Cache,
  [Parameter(Mandatory)][string]$Destination
)
$ErrorActionPreference = "Stop"
if ($Uri.Scheme -ne "https") { throw "Expected an HTTPS SDK URL" }
$name = [IO.Path]::GetFileName($Uri.AbsolutePath)
$archive = Join-Path $Cache $name
New-Item -ItemType Directory -Force -Path $Cache | Out-Null
# Never merge with a previously extracted SDK, even if its headers look valid.
New-Item -ItemType Directory -Path $Destination | Out-Null

if (-not (Test-Path -LiteralPath $archive -PathType Leaf) -or
    (Get-FileHash -Algorithm SHA256 -LiteralPath $archive).Hash -ne $Sha256) {
  $download = Join-Path $Destination $name
  Invoke-WebRequest -Uri $Uri -OutFile $download
  if ((Get-FileHash -Algorithm SHA256 -LiteralPath $download).Hash -ne $Sha256) {
    throw "SHA-256 mismatch for $name"
  }
  [IO.File]::Move($download, $archive, $true)
}
Expand-Archive -LiteralPath $archive -DestinationPath $Destination
[pscustomobject]@{ Uri = $Uri.AbsoluteUri; Sha256 = $Sha256.ToLowerInvariant() }
