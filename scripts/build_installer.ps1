# Plume Office 全中文 Windows 安装包一键打包脚本
# 产出：
#   1. dist/PlumeOffice-Setup-0.1.0-x64.exe  （单文件全中文图形安装与卸载程序）
#   2. dist/PlumeOffice-0.1.0-win64-portable.zip（绿色免安装便携压缩包）

param(
    [switch]$SkipAppBuild,
    [string]$Version = "0.1.0"
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
Set-Location $RepoRoot

Write-Host "=== [1/4] 检查 GPUI D3D11 着色器缓存 ===" -ForegroundColor Cyan
$ShaderDir = Join-Path $RepoRoot "target\gpui-shaders"
if (-not (Test-Path $ShaderDir) -or (Get-ChildItem $ShaderDir -Filter "*.cso" -ErrorAction SilentlyContinue).Count -lt 16) {
    pwsh -ExecutionPolicy Bypass -File (Join-Path $RepoRoot "scripts\compile_gpui_shaders.ps1")
}

if (-not $SkipAppBuild) {
    Write-Host "=== [2/4] 编译 Plume Office Release 主程序 ===" -ForegroundColor Cyan
    cargo build --release -p plume-app
    if ($LASTEXITCODE -ne 0) { throw "plume-app Release 编译失败" }
}

$AppExe = Join-Path $RepoRoot "target\release\plume-app.exe"
$IconFile = Join-Path $RepoRoot "assets\brand\plume-office.ico"
$SheetIconFile = Join-Path $RepoRoot "assets\brand\plume-sheet-doc.ico"
$WordIconFile = Join-Path $RepoRoot "assets\brand\plume-word-doc.ico"
if (-not (Test-Path $AppExe)) { throw "未找到主程序产物: $AppExe" }

Write-Host "=== [3/4] 压缩安装载荷与绿色便携包 ===" -ForegroundColor Cyan
$StageDir = Join-Path $RepoRoot "target\installer-stage"
$PayloadDir = Join-Path $RepoRoot "target\installer-payload"
$DistDir = Join-Path $RepoRoot "dist"

Remove-Item -Recurse -Force $StageDir -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path $StageDir, $PayloadDir, $DistDir | Out-Null

Copy-Item $AppExe (Join-Path $StageDir "PlumeOffice.exe")
Copy-Item $IconFile (Join-Path $StageDir "plume-office.ico")
Copy-Item $SheetIconFile (Join-Path $StageDir "plume-sheet-doc.ico")
Copy-Item $WordIconFile (Join-Path $StageDir "plume-word-doc.ico")

$ReadmeText = @"
Plume Office $Version (Windows x64 原生高性能办公套件)
======================================================

核心特性：
1. 纯 Rust 原生构建，无 Electron / WebView 运行时，采用 mimalloc 全局分配器与 GPUI Direct3D 11 渲染。
2. 单窗口多标签同时编辑电子表格（.xlsx / .xls / .ods）与文字文档（.docx）。
3. 表格支持 IronCalc 公式计算、4 象限冻结窗格、合并居中、筛选排序、条件格式、智能填充柄、格式刷与 CF_HTML 剪贴板。
4. 文字支持 rdocx 无损透传、中文标点避头尾、多页 A4 懒分页、嵌入式表格与查找替换。

命令行说明：
- 直接双击 PlumeOffice.exe 启动。
- 静默安装：PlumeOffice-Setup-$Version-x64.exe /S /D="C:\Path\To\Plume Office"
- 卸载程序：通过 Windows「设置 -> 应用」或运行安装目录内的 uninstall.exe --uninstall
"@
[System.IO.File]::WriteAllText((Join-Path $StageDir "使用说明.txt"), $ReadmeText, [System.Text.UTF8Encoding]::new($true))

$PayloadZip = Join-Path $PayloadDir "plume-office.zip"
$PortableZip = Join-Path $DistDir "PlumeOffice-$Version-win64-portable.zip"
Remove-Item -Force $PayloadZip, $PortableZip -ErrorAction SilentlyContinue

Compress-Archive -Path (Join-Path $StageDir "*") -DestinationPath $PayloadZip -CompressionLevel Optimal
Copy-Item $PayloadZip $PortableZip -Force

Write-Host "=== [4/4] 编译全中文单文件 Windows 安装程序 ===" -ForegroundColor Cyan
$env:PLUME_PAYLOAD_ZIP = $PayloadZip
cargo build --release --manifest-path (Join-Path $RepoRoot "installer\plume-setup\Cargo.toml")
if ($LASTEXITCODE -ne 0) { throw "plume-setup 编译失败" }

$SetupBuilt = Join-Path $RepoRoot "installer\plume-setup\target\release\plume-setup.exe"
$SetupOut = Join-Path $DistDir "PlumeOffice-Setup-$Version-x64.exe"
Copy-Item $SetupBuilt $SetupOut -Force

$SetupItem = Get-Item $SetupOut
$PortableItem = Get-Item $PortableZip
$AppItem = Get-Item $AppExe
$SetupHash = (Get-FileHash $SetupOut -Algorithm SHA256).Hash

Write-Host ""
Write-Host "打包完成！" -ForegroundColor Green
Write-Host ("  主程序 EXE   : {0:N2} MB  ({1})" -f ($AppItem.Length / 1MB), $AppExe)
Write-Host ("  中文安装包   : {0:N2} MB  ({1})" -f ($SetupItem.Length / 1MB), $SetupOut)
Write-Host ("  便携压缩包   : {0:N2} MB  ({1})" -f ($PortableItem.Length / 1MB), $PortableZip)
Write-Host ("  安装包 SHA256: {0}" -f $SetupHash)

