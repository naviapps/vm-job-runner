#Requires -Version 7.4

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true

if (!$IsWindows -or [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture -ne 'Arm64') {
    throw 'The source helper must be built and tested on Windows ARM64'
}

Push-Location -LiteralPath "$PSScriptRoot/.."
try {
    $target = 'aarch64-pc-windows-msvc'
    $pin = (Get-Content -LiteralPath rust-toolchain -Raw).Trim()
    if ($pin -cnotmatch '^[0-9]+\.[0-9]+\.[0-9]+$') {
        throw 'Expected a pinned Rust version in rust-toolchain'
    }
    $toolchain = "$pin-$target"
    rustup toolchain install $toolchain --profile minimal

    $build = @(
        '--locked', '--release', '--target', $target, '--target-dir', 'target',
        '--features', 'windows-source-pack', '--bin', 'vm-job-runner-source-pack'
    )
    cargo "+$toolchain" test @build
    cargo "+$toolchain" build @build

    $helper = (Resolve-Path -LiteralPath "target/$target/release/vm-job-runner-source-pack.exe").Path
    $protocol = & $helper --source-pack-protocol
    if ($protocol -isnot [string] -or $protocol -cne '13') {
        throw 'Expected Windows helper protocol 13'
    }
    (Get-FileHash -Algorithm SHA256 -LiteralPath $helper).Hash.ToLowerInvariant()
}
finally {
    Pop-Location
}
