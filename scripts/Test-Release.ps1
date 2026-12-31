#requires -Version 7.0
# Read-only preflight for the Windows distribution directory. Never launch the payload.
param([Parameter(Mandatory)][string]$Manifest)
$ErrorActionPreference = 'Stop'
$sum = Get-Item -LiteralPath $Manifest
if ($sum.Name -cnotmatch '^EasyCatty-(\d+\.\d+\.\d+)-x64-v\d+\.sha256$') {
    throw '请选择 EasyCatty-x.y.z-x64-vN.sha256 清单。'
}
$setup = "EasyCatty-Setup-$($Matches[1])-x64.exe"
$portable = "$($sum.BaseName).zip"
$apps = @('desktop.exe', 'session-host.exe')
$dir = $sum.DirectoryName
$lines = @(Get-Content -LiteralPath $sum.FullName)
if ($lines.Count -ne 4) { throw '发布清单应包含两个主程序、安装包和便携包。' }

$hash = @{}
$signers = @()
$failures = @()
foreach ($name in ($apps + $setup + $portable)) {
    $file = Join-Path $dir $name
    $hash[$name] = (Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash
    if ("$($hash[$name])  $name" -notin $lines) { throw "清单与文件不一致：$name" }
    if ($name -eq $portable) { continue }
    $sig = Get-AuthenticodeSignature -LiteralPath $file
    if ($sig.Status -ne 'Valid' -or $sig.SignatureType -ne 'Authenticode') {
        $failures += "$name 签名未通过：$($sig.Status)"
    } else {
        $signers += $sig.SignerCertificate.Thumbprint
    }
}
if (@($signers | Sort-Object -Unique).Count -gt 1) { $failures += '三个程序的签名证书不一致。' }
# Hold the original v20 payload even if copied into a differently named release.
if ($hash['desktop.exe'] -eq '4fac488109a62dc8e9bc9cffc522077db7d6738e1f4791a2e047d8d21a8c632e') {
    $failures += '命中待复核的 v20 desktop.exe（360 SilverFox.ZAX 告警）。'
}

$archive = [IO.Compression.ZipFile]::OpenRead((Join-Path $dir $portable))
try {
    if ($archive.Entries.Count -ne $apps.Count) { throw '便携包包含多余或缺失的条目。' }
    foreach ($name in $apps) {
        $entry = $archive.GetEntry($name)
        if (!$entry -or $entry.Length -ne (Get-Item -LiteralPath (Join-Path $dir $name)).Length) {
            throw "便携包缺少文件或长度异常：$name"
        }
        $stream = $entry.Open()
        try { $inside = (Get-FileHash -InputStream $stream -Algorithm SHA256).Hash }
        finally { $stream.Dispose() }
        if ($inside -ne $hash[$name]) { throw "便携包内文件不一致：$name" }
    }
} finally { $archive.Dispose() }

if ($failures) { throw ("禁止分发：`n" + ($failures -join "`n")) }
Write-Output "文件、便携包和签名检查通过。仍须核对发布者证书指纹 $($signers[0])、安装包内容和安全复核结果。"
