param(
    [ValidateSet('all', 'windows', 'linux')]
    [string]$Platform = 'all'
)

# Keep helper functions and preferences local even when dot-sourced.
& {
    function initializeLinuxTools($targetDirectory) {
        if (!(Get-Command python -CommandType Application -ErrorAction SilentlyContinue)) {
            throw 'Linux packaging requires Python 3.9+ on PATH.'
        }
        if ((Get-Command cargo-zigbuild -CommandType Application -ErrorAction SilentlyContinue) -and
            (Get-Command zig -CommandType Application -ErrorAction SilentlyContinue)) {
            return
        }

        $zigVersion = '0.14.1'
        $zigbuildVersion = '0.25.0'
        $tools = Join-Path $targetDirectory "buildTools/zig-$zigVersion-zigbuild-$zigbuildVersion"
        $bin = Join-Path $tools 'bin'
        $zig = Join-Path $tools 'ziglang'
        $suffix = if ([IO.Path]::DirectorySeparatorChar -eq '\') { '.exe' } else { '' }
        if (!(Test-Path -LiteralPath "$bin/cargo-zigbuild$suffix") -or
            !(Test-Path -LiteralPath "$zig/zig$suffix")) {
            Write-Host "Installing Linux build tools into $tools"
            python -m pip install --disable-pip-version-check --only-binary=:all: --no-deps --upgrade --target $tools "ziglang==$zigVersion" "cargo-zigbuild==$zigbuildVersion"
            if ($LASTEXITCODE -ne 0) {
                throw 'Could not install Linux tools. Check python -m pip and network access, or use -Platform windows.'
            }
        }
        $env:PATH = $bin, $zig, $env:PATH -join [IO.Path]::PathSeparator
    }

    $ErrorActionPreference = 'Stop'
    $originalPath = $env:PATH
    Push-Location $PSScriptRoot
    try {
        $metadata = cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json
        if ($LASTEXITCODE -ne 0) { throw 'cargo metadata failed' }
        $package = $metadata.packages | Where-Object name -eq 'sqlitilite'
        $dist = Join-Path $metadata.target_directory "dist/$($package.version)"
        New-Item -ItemType Directory -Force -Path $dist | Out-Null
        $prefix = Join-Path $dist "sqlitilite-v$($package.version)"

        function buildReleaseBinary($platformName, $target, $binaryName) {
            if ($platformName -eq 'linux') {
                cargo zigbuild --release --locked --target "$target.2.28" --bin sqlitilite
            } else {
                cargo build --release --locked --target $target --bin sqlitilite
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
            buildReleaseBinary windows x86_64-pc-windows-msvc sqlitilite.exe
        }
        if ($Platform -in 'all', 'linux') {
            initializeLinuxTools $metadata.target_directory
            buildReleaseBinary linux x86_64-unknown-linux-gnu sqlitilite
        }
    } finally {
        $env:PATH = $originalPath
        Pop-Location
    }
}
