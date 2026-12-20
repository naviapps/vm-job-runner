#Requires -Version 7.4

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true

if (!$IsWindows -or [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture -ne 'Arm64') {
    throw 'The source helper must be built and tested on Windows ARM64'
}

Push-Location -LiteralPath "$PSScriptRoot/.."
try {
    $target = 'aarch64-pc-windows-msvc'
    $pin = @(Select-String -LiteralPath mise.toml -Pattern '^rust = \{ version = "([0-9]+\.[0-9]+\.[0-9]+)"')
    if ($pin.Count -ne 1) {
        throw 'Expected one pinned Rust toolchain in mise.toml'
    }
    $toolchain = "$($pin[0].Matches[0].Groups[1].Value)-$target"
    rustup toolchain install $toolchain --profile minimal

    $build = @(
        '--locked', '--release', '--target', $target, '--target-dir', 'target',
        '--features', 'windows-source-pack', '--bin', 'vm-runner-source-pack'
    )
    cargo "+$toolchain" test @build
    cargo "+$toolchain" build @build

    $helper = (Resolve-Path -LiteralPath "target/$target/release/vm-runner-source-pack.exe").Path
    $protocol = & $helper --source-pack-protocol
    if ($protocol -isnot [string] -or $protocol -cne '12') {
        throw 'Expected Windows helper protocol 12'
    }
    (Get-FileHash -Algorithm SHA256 -LiteralPath $helper).Hash.ToLowerInvariant()
}
finally {
    Pop-Location
}
