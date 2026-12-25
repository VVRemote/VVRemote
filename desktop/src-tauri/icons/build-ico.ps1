# Rebuild desktop and Android resources from a single vector source.
# Run with PowerShell 7 on Windows after installing ui-workspace dependencies.
param([switch]$AndroidOnly)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path "$PSScriptRoot/../../..").Path
$ui = Join-Path $root 'desktop/ui-workspace'
$android = Join-Path $root 'mobile/moonlight-android/app/src/main'
$source = Join-Path $ui 'public/vv-remote.svg'
$cli = Join-Path $ui 'node_modules/@tauri-apps/cli/tauri.js'
$cache = Join-Path $root 'build/vv-icons'
$null = New-Item -ItemType Directory -Force -Path "$cache/base", "$cache/dpi"
$svg = [xml](Get-Content -LiteralPath $source -Raw)
if ($svg.svg.viewBox -ne '80 80 352 352') { throw 'Unexpected icon viewport' }
# The workbench and the system tray display the mark without a tile. OS
# launcher assets reuse both strokes on a white tile, with wider margins.
$launcher = Join-Path $cache 'launcher.svg'
$svg.svg.SetAttribute('viewBox', '0 0 512 512')
$tile = $svg.CreateElement('rect', $svg.svg.NamespaceURI)
$tile.SetAttribute('width','512')
$tile.SetAttribute('height','512')
$tile.SetAttribute('rx','118')
$tile.SetAttribute('fill','#ffffff')
$null = $svg.svg.InsertBefore($tile, $svg.svg.g)
$svg.Save($launcher)

function Write-TabletAssets {
    # iPadOS applies the mask itself. Supply an opaque, square launcher tile.
    $assets = Join-Path $root 'mobile/apple/Assets.xcassets'
    $tablet = Join-Path $cache 'ipad'
    $canvas = $svg.Clone()
    $canvas.svg.rect.RemoveAttribute('rx')
    $canvas.Save("$cache/ipad.svg")
    & node.exe $cli icon "$cache/ipad.svg" -o $tablet -p 1024
    if ($LASTEXITCODE) { throw 'Unable to compile the iPad launcher' }
    Copy-Item -LiteralPath "$tablet/1024x1024.png" -Destination "$assets/AppIcon.appiconset/AppIcon.png" -Force
    Copy-Item -LiteralPath "$PSScriptRoot/interface.png" -Destination "$assets/VVMark.imageset/VVMark.png" -Force
}

function Write-WindowsIcon([string]$folder, [string]$filename, [int[]]$sizes) {
    $icon = [IO.MemoryStream]::new()
    $writer = [IO.BinaryWriter]::new($icon)
    try {
        $writer.Write([uint16]0)
        $writer.Write([uint16]1)
        $writer.Write([uint16]$sizes.Count)
        $offset = 6 + $sizes.Count * 16
        $payloads = [Collections.Generic.List[byte[]]]::new()
        foreach ($size in $sizes) {
            $bytes = [IO.File]::ReadAllBytes("$folder/$($size)x$size.png")
            $payloads.Add($bytes)
            $writer.Write([byte]($size % 256))
            $writer.Write([byte]($size % 256))
            $writer.Write([uint16]0)
            $writer.Write([uint16]1)
            $writer.Write([uint16]32)
            $writer.Write([uint32]$bytes.Length)
            $writer.Write([uint32]$offset)
            $offset += $bytes.Length
        }
        foreach ($bytes in $payloads) { $writer.Write($bytes) }
        $writer.Flush()
        [IO.File]::WriteAllBytes("$PSScriptRoot/$filename", $icon.ToArray())
    } finally {
        $writer.Dispose()
        $icon.Dispose()
    }
}

if (!$AndroidOnly) {
    # Keep both logical shell sizes for every 25% step through 400%.
    $sizes = @(16,20,24,28,32,36,40,44,48,52,56,60,64,72,80,88,96,104,112,120,128,144,160,192,256)
    $pngArgs = foreach ($px in $sizes) { '-p'; "$px" }
    & node.exe $cli icon $launcher -o "$cache/base"
    if ($LASTEXITCODE) { throw 'Unable to compile the product icon' }
    & node.exe $cli icon $launcher -o "$cache/dpi" @pngArgs
    if ($LASTEXITCODE) { throw 'Unable to compile the DPI variants' }
    foreach ($name in 'icon.png','icon.icns','32x32.png','64x64.png','128x128.png','128x128@2x.png') {
        Copy-Item -LiteralPath "$cache/base/$name" -Destination "$PSScriptRoot/$name" -Force
    }
    Write-WindowsIcon "$cache/dpi" "icon.ico" $sizes
    & node.exe $cli icon $source -o "$cache/interface" @pngArgs
    if ($LASTEXITCODE) { throw 'Unable to compile transparent interface icons' }
    Write-WindowsIcon "$cache/interface" "interface.ico" $sizes
    Copy-Item -LiteralPath "$cache/interface/128x128.png" -Destination "$PSScriptRoot/interface.png" -Force
    Write-TabletAssets
}

# One source for the Android launcher, channel badge, TV banner and legacy bitmaps.
$mark = $svg.svg
$androidBackground = $mark.rect.GetAttribute('fill')
$thickness = $mark.g.GetAttribute('stroke-width')
$densities = @{mdpi=48; hdpi=72; xhdpi=96; xxhdpi=144; xxxhdpi=192}
$androidCache = Join-Path $cache 'android-white'
$null = New-Item -ItemType Directory -Force -Path $androidCache
$androidArgs = foreach ($px in (@($densities.Values) + @(128,512))) { '-p'; "$px" }
& node.exe $cli icon $launcher -o "$androidCache/png" @androidArgs
if ($LASTEXITCODE) { throw 'Unable to compile the Android launcher variants' }
foreach ($density in $densities.Keys) {
    $size = $densities[$density]
    Copy-Item -LiteralPath "$androidCache/png/$($size)x$size.png" -Destination "$android/res/mipmap-$density/ic_launcher.png" -Force
}
Copy-Item -LiteralPath "$androidCache/png/512x512.png" -Destination "$android/ic_launcher-web.png" -Force

# Gradient strokes are supported by platform VectorDrawable from API 24.
# Use the middle hue for each stroke on older systems.
function Write-AndroidMark([string]$folder, [bool]$shaded) {
    $output = Join-Path "$android/res" $folder
    $null = New-Item -ItemType Directory -Force -Path $output
    $lines = @(
        '<vector xmlns:android="http://schemas.android.com/apk/res/android"'
        '    xmlns:aapt="http://schemas.android.com/aapt"'
        '    android:width="48dp" android:height="48dp"'
        '    android:viewportWidth="512" android:viewportHeight="512">'
    )
    foreach ($stroke in $mark.g.path) {
        if ($stroke.stroke -notmatch '^url\(#([a-z]+)\)$') { throw 'Unknown Android stroke' }
        $name = $Matches[1]
        $gradient = $mark.defs.linearGradient | Where-Object { $_.id -eq $name }
        $lines += '    <path android:pathData="{0}" android:strokeLineCap="round"' -f $stroke.d
        if ($shaded) {
            $lines += '        android:strokeWidth="{0}">' -f $thickness
            $lines += '        <aapt:attr name="android:strokeColor">'
            $lines += '            <gradient android:type="linear" android:startX="{0}" android:startY="{1}"' -f $gradient.x1,$gradient.y1
            $lines += '                android:endX="{0}" android:endY="{1}">' -f $gradient.x2,$gradient.y2
            foreach ($stop in $gradient.stop) {
                $lines += '                <item android:offset="{0}" android:color="{1}" />' -f $stop.offset,$stop.GetAttribute('stop-color')
            }
            $lines += '            </gradient>'
            $lines += '        </aapt:attr>'
            $lines += '    </path>'
        } else {
            $lines += '        android:strokeWidth="{0}" android:strokeColor="{1}" />' -f $thickness,$gradient.stop[1].GetAttribute('stop-color')
        }
    }
    $lines += '</vector>'
    $lines | Set-Content -LiteralPath "$output/ic_vv_mark.xml" -Encoding utf8NoBOM
}
Write-AndroidMark 'drawable' $false
Write-AndroidMark 'drawable-v24' $true
@"
<?xml version="1.0" encoding="utf-8"?>
<resources>
    <color name="ic_launcher_background">$androidBackground</color>
</resources>
"@ | Set-Content "$android/res/values/ic_launcher_background.xml" -Encoding utf8NoBOM

# The TV launcher shows a 16:9 banner instead of an icon and a separate label.
Add-Type -AssemblyName System.Drawing
function Write-TvBanner([string]$folder, [string]$label, [string]$family) {
    $dest = Join-Path "$android/res" $folder
    $null = New-Item -ItemType Directory -Force -Path $dest
    $canvas = [Drawing.Bitmap]::new(320, 180)
    $graphics = [Drawing.Graphics]::FromImage($canvas)
    $mark = [Drawing.Image]::FromFile("$androidCache/png/128x128.png")
    $font = [Drawing.Font]::new($family, 28, [Drawing.FontStyle]::Bold, [Drawing.GraphicsUnit]::Pixel)
    $alignment = [Drawing.StringFormat]::new()
    try {
        $alignment.LineAlignment = [Drawing.StringAlignment]::Center
        $alignment.Alignment = [Drawing.StringAlignment]::Center
        $graphics.TextRenderingHint = [Drawing.Text.TextRenderingHint]::AntiAliasGridFit
        $graphics.Clear([Drawing.ColorTranslator]::FromHtml($androidBackground))
        $graphics.DrawImageUnscaled($mark, 0, 26)
        $graphics.DrawString($label, $font, [Drawing.Brushes]::MidnightBlue, [Drawing.RectangleF]::new(102,0,190,180), $alignment)
        $canvas.Save("$dest/atv_banner.png", [Drawing.Imaging.ImageFormat]::Png)
    } finally {
        $alignment.Dispose()
        $font.Dispose()
        $mark.Dispose()
        $graphics.Dispose()
        $canvas.Dispose()
    }
}
Write-TvBanner 'drawable-xhdpi' 'VV Remote' 'Segoe UI'
Write-TvBanner 'drawable-zh-xhdpi' 'VV远程' 'Microsoft YaHei UI'
