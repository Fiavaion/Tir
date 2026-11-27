# Builds packaging/windows/tir.ico from packaging/macos/Tir-icon-1024.png: one PNG-compressed image per size
# (16, 24, 32, 48, 64, 128, 256), resized with high-quality bicubic sampling. The .ico is committed; run this again
# only when the 1024 icon changes. Usage (PowerShell 7 on Windows): pwsh packaging/windows/make-icon.ps1
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$Root = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
$src = Join-Path $Root 'packaging\macos\Tir-icon-1024.png'
$out = Join-Path $PSScriptRoot 'tir.ico'
$sizes = 16, 24, 32, 48, 64, 128, 256

$img = [System.Drawing.Image]::FromFile($src)
$pngs = foreach ($s in $sizes) {
    $bmp = New-Object System.Drawing.Bitmap $s, $s, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
    $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
    $g.CompositingQuality = [System.Drawing.Drawing2D.CompositingQuality]::HighQuality
    $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::HighQuality
    $g.DrawImage($img, 0, 0, $s, $s)
    $g.Dispose()
    $ms = New-Object System.IO.MemoryStream
    $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
    $bmp.Dispose()
    , $ms.ToArray()
}
$img.Dispose()

# ICONDIR (6 bytes), one ICONDIRENTRY (16 bytes) per image, then the PNG data.
$fs = [System.IO.File]::Create($out)
$w = New-Object System.IO.BinaryWriter $fs
$w.Write([uint16]0); $w.Write([uint16]1); $w.Write([uint16]$sizes.Count)
$offset = 6 + 16 * $sizes.Count
for ($i = 0; $i -lt $sizes.Count; $i++) {
    $s = $sizes[$i]; $d = $pngs[$i]
    $w.Write([byte]($s % 256)); $w.Write([byte]($s % 256)) # 256 is written as 0
    $w.Write([byte]0); $w.Write([byte]0)                    # no palette, reserved
    $w.Write([uint16]1); $w.Write([uint16]32)               # planes, bits per pixel
    $w.Write([uint32]$d.Length); $w.Write([uint32]$offset)
    $offset += $d.Length
}
foreach ($d in $pngs) { $w.Write($d) }
$w.Dispose()
Write-Host "wrote $out ($((Get-Item $out).Length) bytes, sizes $($sizes -join ', '))"
