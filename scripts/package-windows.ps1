# Builds the Windows release: target\package\Tir-<version>-x64.msi and Tir-<version>-x64.zip with the same files.
# Usage (PowerShell 7): pwsh scripts/package-windows.ps1 [-SourcePlugin]
#
# 1. cargo build --release of tir-app and tir (the icon and version resource come from their build.rs).
# 2. THIRD-PARTY-NOTICES.txt from the binaries' dependency tree (cargo-about, packaging/windows/about.toml and
#    notices.hbs). A crate under a licence not accepted there stops the package.
# 3. The TirBridge Unreal plugin, prebuilt for Win64 with RunUAT BuildPlugin (UE 5.8: TIR_UE_EXE, or UE_5.8 under
#    D:\ or C:\Program Files\Epic Games). Without Unreal, or with -SourcePlugin, the plugin ships as source (Unreal
#    then compiles it the first time a C++ project opens with it). Unreal's build tools keep their own logs and caches
#    in %APPDATA%\Unreal Engine and %LOCALAPPDATA%\UnrealBuildTool; everything else stays in target\package.
# 4. Stages tir-app.exe, tir.exe, LICENSE-MIT, LICENSE-APACHE, THIRD-PARTY-NOTICES.txt, README.md and TirBridge\.
# 5. Optional signing: with TIR_SIGN_CERT (a .pfx path) and TIR_SIGN_PASSWORD set, signtool signs both exes and the
#    msi with an RFC 3161 timestamp (TIR_SIGN_TIMESTAMP, default DigiCert's). Otherwise it says "unsigned".
# 6. wix build (WiX 5, packaging/windows/tir.wxs): per-user install under %LOCALAPPDATA%\Programs\Tir, a "Tír"
#    Start-menu shortcut, the install folder on the user's PATH (so `tir` runs in a new terminal).
# Needs: Visual Studio Build Tools, WiX 5 (`dotnet tool install --global wix --version 5.0.2`),
# cargo-about (`cargo install cargo-about --locked --features cli`), the Windows SDK's signtool only when signing.
param([switch]$SourcePlugin)
$ErrorActionPreference = 'Stop'
$Root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$Pack = Join-Path $Root 'packaging\windows'
$Out = Join-Path $Root 'target\package'

function Invoke-Native([string]$What, [scriptblock]$Cmd) {
    & $Cmd
    if ($LASTEXITCODE -ne 0) { throw "$What failed (exit $LASTEXITCODE)" }
}
foreach ($tool in 'cargo', 'wix') {
    if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) { throw "$tool is not on PATH (see the header of this script)" }
}
if (-not (Get-Command cargo-about -ErrorAction SilentlyContinue)) { throw 'cargo-about is missing: cargo install cargo-about --locked --features cli' }

$meta = cargo metadata --no-deps --format-version 1 --manifest-path (Join-Path $Root 'Cargo.toml') | ConvertFrom-Json
$Version = ($meta.packages | Where-Object name -EQ 'tir-app').version
$Name = "Tir-$Version-x64"
$Stage = Join-Path $Out $Name
$Work = Join-Path $Out 'work'
$Msi = Join-Path $Out "$Name.msi"
$Zip = Join-Path $Out "$Name.zip"
Write-Host "packaging Tír $Version into $Out"
foreach ($p in $Stage, $Work, $Msi, $Zip) { if (Test-Path $p) { Remove-Item -Recurse -Force $p } }
New-Item -ItemType Directory -Force $Stage, $Work | Out-Null

# 1. Release binaries.
Invoke-Native 'cargo build' { cargo build --release --locked -p tir-app -p tir-cli --manifest-path (Join-Path $Root 'Cargo.toml') }
$bin = Join-Path $Root 'target\release'
Copy-Item (Join-Path $bin 'tir-app.exe'), (Join-Path $bin 'tir.exe') $Stage

# 2. Third-party notices.
Push-Location $Root
try {
    Invoke-Native 'cargo about (a licence that is not accepted, or one that could not be read)' {
        cargo about generate --workspace --fail --locked -c (Join-Path $Pack 'about.toml') `
            -o (Join-Path $Stage 'THIRD-PARTY-NOTICES.txt') (Join-Path $Pack 'notices.hbs')
    }
} finally { Pop-Location }

# 3. The Unreal plugin.
$plugin = Join-Path $Stage 'TirBridge'
$ue = if ($env:TIR_UE_EXE) { $env:TIR_UE_EXE } else {
    @('D:\Program Files\Epic Games\UE_5.8', 'C:\Program Files\Epic Games\UE_5.8') |
        ForEach-Object { Join-Path $_ 'Engine\Binaries\Win64\UnrealEditor-Cmd.exe' } |
        Where-Object { Test-Path $_ } | Select-Object -First 1
}
if (-not $SourcePlugin -and $ue -and (Test-Path $ue)) {
    # ...\Engine\Binaries\Win64\UnrealEditor-Cmd.exe -> ...\Engine\Build\BatchFiles\RunUAT.bat
    $uat = Join-Path (Split-Path (Split-Path (Split-Path $ue))) 'Build\BatchFiles\RunUAT.bat'
    $built = Join-Path $Work 'TirBridgePkg'
    $log = Join-Path $Work 'plugin-build.log'
    # Same .NET Framework SDK stand-in as ue-plugin-test.ps1 (UnrealBuildTool reads SwarmInterface.Build.cs, which
    # wants mscoree.h, although nothing of it is built into the plugin).
    $netfx = (Test-Path 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Microsoft SDKs\NETFXSDK') -or (Test-Path 'HKLM:\SOFTWARE\Microsoft\Microsoft SDKs\NETFXSDK')
    $standIn = $false
    if (-not $netfx -and -not $env:UE_SDKS_ROOT) {
        $stand = Join-Path $Work 'autosdk'
        $inc = Join-Path $stand 'HostWin64\Win64\Windows Kits\NETFXSDK\4.6.2\Include\um'
        New-Item -ItemType Directory -Force $inc, (Join-Path $stand 'HostWin64\Win64\Windows Kits\NETFXSDK\4.6.2\lib\um\x64') | Out-Null
        Set-Content (Join-Path $inc 'mscoree.h') '// Stand-in so UnrealBuildTool can read SwarmInterface.Build.cs; nothing includes it.'
        $env:UE_SDKS_ROOT = $stand
        $standIn = $true
    }
    Write-Host "building the TirBridge plugin for Win64 (log: $log)"
    & $uat BuildPlugin "-Plugin=$Root\unreal\TirBridge\TirBridge.uplugin" "-Package=$built" -TargetPlatforms=Win64 *> $log
    $code = $LASTEXITCODE
    if ($standIn) { Remove-Item Env:UE_SDKS_ROOT }
    if ($code -ne 0) {
        Select-String -Path $log -Pattern 'error' | Select-Object -First 20 | ForEach-Object { Write-Host $_.Line }
        throw "the TirBridge plugin did not build (log: $log); -SourcePlugin ships it as source instead"
    }
    if (-not (Test-Path (Join-Path $built 'Binaries\Win64\UnrealEditor-TirBridge.dll'))) { throw "BuildPlugin made no Win64 DLL (log: $log)" }
    # Intermediate and the debug symbols are build leftovers, not needed to load the plugin.
    New-Item -ItemType Directory -Force $plugin | Out-Null
    Get-ChildItem $built -Exclude 'Intermediate' | Copy-Item -Destination $plugin -Recurse
    Get-ChildItem $plugin -Recurse -Filter '*.pdb' | Remove-Item -Force
    Write-Host 'plugin: prebuilt for Win64 (Unreal 5.8)'
} else {
    New-Item -ItemType Directory -Force $plugin | Out-Null
    Get-ChildItem (Join-Path $Root 'unreal\TirBridge') -Exclude 'Binaries', 'Intermediate' | Copy-Item -Destination $plugin -Recurse
    Write-Host 'plugin: SOURCE only (no prebuilt binaries; Unreal 5.8 not found or -SourcePlugin given)'
}

# 4. Licences and README.
Copy-Item (Join-Path $Root 'LICENSE-MIT'), (Join-Path $Root 'LICENSE-APACHE'), (Join-Path $Root 'README.md') $Stage

# 5. Signing, when a certificate is given.
$signed = $env:TIR_SIGN_CERT -and $env:TIR_SIGN_PASSWORD
$signtool = $null
if ($signed) {
    if (-not (Test-Path $env:TIR_SIGN_CERT)) { throw "TIR_SIGN_CERT does not exist: $($env:TIR_SIGN_CERT)" }
    $signtool = (Get-Command signtool -ErrorAction SilentlyContinue).Source
    if (-not $signtool) {
        $signtool = Get-ChildItem 'C:\Program Files (x86)\Windows Kits\10\bin\*\x64\signtool.exe' -ErrorAction SilentlyContinue |
            Sort-Object FullName | Select-Object -Last 1 -ExpandProperty FullName
    }
    if (-not $signtool) { throw 'signtool.exe not found (Windows SDK)' }
}
$timestamp = if ($env:TIR_SIGN_TIMESTAMP) { $env:TIR_SIGN_TIMESTAMP } else { 'http://timestamp.digicert.com' }
function Invoke-Sign([string[]]$Files) {
    foreach ($f in $Files) {
        # The password goes to signtool only; nothing here echoes the command line.
        & $signtool sign /f $env:TIR_SIGN_CERT /p $env:TIR_SIGN_PASSWORD /fd SHA256 /tr $timestamp /td SHA256 $f | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "signtool failed on $(Split-Path -Leaf $f) (exit $LASTEXITCODE)" }
        Write-Host "signed $(Split-Path -Leaf $f)"
    }
}
if ($signed) { Invoke-Sign @((Join-Path $Stage 'tir-app.exe'), (Join-Path $Stage 'tir.exe')) }

# 6. The msi and the zip.
# The staged files as WiX components, one per folder. Files in the user's profile must be keyed on an HKCU value,
# not on the file (ICE38), and every folder needs a RemoveFolder so uninstall leaves none behind (ICE64). Ids and
# component GUIDs come from the path inside the package, so they stay the same from build to build.
function Get-Hash([string]$Text) {
    $md5 = [System.Security.Cryptography.MD5]::Create()
    try { -join ($md5.ComputeHash([System.Text.Encoding]::UTF8.GetBytes($Text)) | ForEach-Object { $_.ToString('x2') }) }
    finally { $md5.Dispose() }
}
function Get-StableGuid([string]$Text) {
    $h = Get-Hash "tir-msi-component:$Text"
    '{0}-{1}-4{2}-8{3}-{4}' -f $h.Substring(0, 8), $h.Substring(8, 4), $h.Substring(13, 3), $h.Substring(17, 3), $h.Substring(20, 12)
}
function ConvertTo-XmlText([string]$Text) { [System.Security.SecurityElement]::Escape($Text) }
$dirXml = [System.Text.StringBuilder]::new()
$compXml = [System.Text.StringBuilder]::new()
function Add-Folder([string]$Path, [string]$Rel, [string]$DirId, [string]$Indent) {
    $files = @(Get-ChildItem -LiteralPath $Path -File | Sort-Object Name)
    $key = if ($Rel) { $Rel } else { '.' }
    $c = 'c_' + (Get-Hash "dir:$key").Substring(0, 16)
    [void]$compXml.AppendLine("      <Component Id=`"$c`" Directory=`"$DirId`" Guid=`"$(Get-StableGuid $key)`">")
    foreach ($f in $files) {
        $relFile = if ($Rel) { "$Rel\$($f.Name)" } else { $f.Name }
        $fid = 'f_' + (Get-Hash "file:$relFile").Substring(0, 16)
        [void]$compXml.AppendLine("        <File Id=`"$fid`" Source=`"$(ConvertTo-XmlText $f.FullName)`" />")
    }
    [void]$compXml.AppendLine("        <RegistryValue Root=`"HKCU`" Key=`"Software\Tir\Components`" Name=`"$c`" Type=`"integer`" Value=`"1`" KeyPath=`"yes`" />")
    [void]$compXml.AppendLine("        <RemoveFolder Id=`"r_$($c.Substring(2))`" On=`"uninstall`" />")
    [void]$compXml.AppendLine('      </Component>')
    foreach ($d in (Get-ChildItem -LiteralPath $Path -Directory | Sort-Object Name)) {
        $relDir = if ($Rel) { "$Rel\$($d.Name)" } else { $d.Name }
        $id = 'd_' + (Get-Hash "dir:$relDir").Substring(0, 16)
        [void]$dirXml.AppendLine("$Indent<Directory Id=`"$id`" Name=`"$(ConvertTo-XmlText $d.Name)`">")
        Add-Folder $d.FullName $relDir $id "$Indent  "
        [void]$dirXml.AppendLine("$Indent</Directory>")
    }
}
Add-Folder $Stage '' 'INSTALLFOLDER' '      '
$fragment = Join-Path $Work 'files.wxs'
@"
<?xml version="1.0" encoding="utf-8"?>
<!-- Generated by scripts/package-windows.ps1 from the staged files. -->
<Wix xmlns="http://wixtoolset.org/schemas/v4/wxs">
  <Fragment>
    <DirectoryRef Id="INSTALLFOLDER">
$($dirXml.ToString().TrimEnd())
    </DirectoryRef>
    <ComponentGroup Id="StagedFiles">
$($compXml.ToString().TrimEnd())
    </ComponentGroup>
  </Fragment>
</Wix>
"@ | Set-Content -LiteralPath $fragment -Encoding utf8
Invoke-Native 'wix build' {
    wix build (Join-Path $Pack 'tir.wxs') $fragment -arch x64 -d "Version=$Version" `
        -d "IconPath=$(Join-Path $Pack 'tir.ico')" -intermediatefolder (Join-Path $Work 'wix') -o $Msi
}
# wix build does not run the installer's own rules (ICE): check them, and stop on any error.
Invoke-Native 'wix msi validate' { wix msi validate -pdb (Join-Path $Out "$Name.wixpdb") $Msi }
Write-Host 'msi: ICE validation passed'
Remove-Item -Force (Join-Path $Out "$Name.wixpdb") -ErrorAction SilentlyContinue
if ($signed) { Invoke-Sign @($Msi) }
Compress-Archive -Path $Stage -DestinationPath $Zip -CompressionLevel Optimal

Remove-Item -Recurse -Force $Work
Write-Host ''
foreach ($f in $Msi, $Zip) { Write-Host ('{0}  {1:N1} MB' -f $f, ((Get-Item $f).Length / 1MB)) }
Write-Host $(if ($signed) { 'signed' } else { 'unsigned (set TIR_SIGN_CERT and TIR_SIGN_PASSWORD to sign)' })
