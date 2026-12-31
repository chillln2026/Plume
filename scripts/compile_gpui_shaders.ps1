# Compiles GPUI D3D11 HLSL shaders using Windows' built-in D3DCompiler_47.dll
# so builds work cleanly even without the full Windows SDK (fxc.exe).
param(
    [string]$OutDir = "$PSScriptRoot\..\target\gpui-shaders",
    [switch]$Release
)

$ErrorActionPreference = "Stop"

# Locate gpui_renderer_d3d11's shaders.hlsl in Cargo registry cache
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE ".cargo" }
$hlslCandidates = Get-ChildItem -Path (Join-Path $cargoHome "registry\src") -Recurse -Filter "shaders.hlsl" -ErrorAction SilentlyContinue |
    Where-Object { $_.FullName -match "gpui_renderer_d3d11-0\.3\.0" }

if (-not $hlslCandidates) {
    throw "Could not find gpui_renderer_d3d11-0.3.0/src/shaders.hlsl in $cargoHome. Run 'cargo fetch' first."
}
$shaderPath = $hlslCandidates[0].FullName

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

$csCode = @"
using System;
using System.IO;
using System.Runtime.InteropServices;

public static class D3DShaderCompiler {
    [DllImport("D3DCompiler_47.dll", CharSet = CharSet.Unicode, CallingConvention = CallingConvention.StdCall)]
    private static extern int D3DCompileFromFile(
        string pFileName,
        IntPtr pDefines,
        IntPtr pInclude,
        [MarshalAs(UnmanagedType.LPStr)] string pEntrypoint,
        [MarshalAs(UnmanagedType.LPStr)] string pTarget,
        uint Flags1,
        uint Flags2,
        out IntPtr ppCode,
        out IntPtr ppErrorMsgs
    );

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate IntPtr GetBufferPointerDelegate(IntPtr self);
    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate UIntPtr GetBufferSizeDelegate(IntPtr self);
    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate uint ReleaseDelegate(IntPtr self);

    private static byte[] ReadBlobAndRelease(IntPtr blob) {
        if (blob == IntPtr.Zero) return new byte[0];
        try {
            IntPtr vtbl = Marshal.ReadIntPtr(blob);
            var getPtr = Marshal.GetDelegateForFunctionPointer<GetBufferPointerDelegate>(Marshal.ReadIntPtr(vtbl, 3 * IntPtr.Size));
            var getSize = Marshal.GetDelegateForFunctionPointer<GetBufferSizeDelegate>(Marshal.ReadIntPtr(vtbl, 4 * IntPtr.Size));
            IntPtr dataPtr = getPtr(blob);
            int size = checked((int)getSize(blob).ToUInt64());
            byte[] buf = new byte[size];
            Marshal.Copy(dataPtr, buf, 0, size);
            return buf;
        } finally {
            IntPtr vtbl = Marshal.ReadIntPtr(blob);
            var release = Marshal.GetDelegateForFunctionPointer<ReleaseDelegate>(Marshal.ReadIntPtr(vtbl, 2 * IntPtr.Size));
            release(blob);
        }
    }

    public static void Compile(string hlslPath, string entryPoint, string profile, string outPath, bool release) {
        // D3DCOMPILE_OPTIMIZATION_LEVEL3 = (1 << 15), D3DCOMPILE_DEBUG = (1 << 0), D3DCOMPILE_SKIP_OPTIMIZATION = (1 << 2)
        uint flags = release ? (1u << 15) : ((1u << 0) | (1u << 2));
        IntPtr code, errors;
        int hr = D3DCompileFromFile(hlslPath, IntPtr.Zero, new IntPtr(1), entryPoint, profile, flags, 0, out code, out errors);
        if (hr < 0) {
            byte[] errBytes = ReadBlobAndRelease(errors);
            string errMsg = System.Text.Encoding.UTF8.GetString(errBytes);
            throw new Exception("D3DCompileFromFile failed for " + entryPoint + " (hr=0x" + hr.ToString("X8") + "): " + errMsg);
        }
        if (errors != IntPtr.Zero) { ReadBlobAndRelease(errors); }
        byte[] bytecode = ReadBlobAndRelease(code);
        File.WriteAllBytes(outPath, bytecode);
    }
}
"@

Add-Type -TypeDefinition $csCode -Language CSharp

$modules = @(
    "quad",
    "opaque_quad",
    "shadow",
    "path_tile",
    "underline",
    "monochrome_sprite",
    "subpixel_sprite",
    "polychrome_sprite"
)

$stages = @(
    @("vertex", "vs"),
    @("fragment", "ps")
)

foreach ($mod in $modules) {
    foreach ($st in $stages) {
        $entry = "${mod}_$($st[0])"
        $profile = "$($st[1])_4_1"
        $outFile = Join-Path $OutDir "${mod}_$($st[1]).cso"
        [D3DShaderCompiler]::Compile($shaderPath, $entry, $profile, $outFile, $Release.IsPresent)
    }
}

Write-Host "Successfully compiled 16 GPUI D3D11 shaders to $OutDir"
