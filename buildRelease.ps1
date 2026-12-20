param(
    [ValidateSet('all', 'windows', 'linux')]
    [string]$Platform = 'all'
)

$ErrorActionPreference = 'Stop'
Push-Location $PSScriptRoot
try {
    $metadata = cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw 'cargo metadata failed' }
    $package = $metadata.packages | Where-Object name -eq 'sblitilite'
    $dist = Join-Path $metadata.target_directory "dist/$($package.version)"
    New-Item -ItemType Directory -Force -Path $dist | Out-Null
    $prefix = Join-Path $dist "sqlitilite-v$($package.version)"

    function buildReleaseBinary($platformName, $target, $binaryName) {
        if ($platformName -eq 'linux') {
            cargo zigbuild --release --locked --target "$target.2.28" --bin sblitilite
        } else {
            cargo build --release --locked --target $target --bin sblitilite
        }
        if ($LASTEXITCODE -ne 0) { throw "Build failed for $target" }

        $source = Join-Path $metadata.target_directory "$target/release/$binaryName"
        if ($platformName -eq 'linux') {
            $output = "$prefix-linux-x64.tar.gz"
            python ./packageLinux.py $source $output
            if ($LASTEXITCODE -ne 0) { throw "Packaging failed for $target" }
        } else {
            $output = "$prefix-windows-x64.exe"
            Copy-Item -LiteralPath $source -Destination $output -Force
            if ((Get-FileHash -LiteralPath $output).Hash -ne (Get-FileHash -LiteralPath $source).Hash) {
                throw "Copy verification failed for $output"
            }
        }
        Write-Output "$output  $((Get-FileHash -LiteralPath $output).Hash)"
    }

    if ($Platform -in 'all', 'windows') {
        buildReleaseBinary windows x86_64-pc-windows-msvc sblitilite.exe
    }
    if ($Platform -in 'all', 'linux') {
        buildReleaseBinary linux x86_64-unknown-linux-gnu sblitilite
    }
} finally {
    Pop-Location
}
