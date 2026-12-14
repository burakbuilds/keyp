# Installs or updates keyp from the latest release. KEYP_INSTALL_DIR changes where it goes.
& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    $releases = 'https://github.com/burakbuilds/keyp/releases/latest/download'
    $archive = 'keyp-x86_64-pc-windows-msvc.zip'
    $dir = if ($env:KEYP_INSTALL_DIR) { $env:KEYP_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'Programs\keyp' }

    $tmp = Join-Path ([IO.Path]::GetTempPath()) ([IO.Path]::GetRandomFileName())
    New-Item -ItemType Directory $tmp | Out-Null
    try {
        Invoke-WebRequest "$releases/$archive" -OutFile "$tmp\$archive" -UseBasicParsing
        Invoke-WebRequest "$releases/SHA256SUMS" -OutFile "$tmp\SHA256SUMS" -UseBasicParsing
        $line = Get-Content "$tmp\SHA256SUMS" | Where-Object { $_.EndsWith("  $archive") }
        if (-not $line -or ($line -split ' ')[0] -ne (Get-FileHash "$tmp\$archive" -Algorithm SHA256).Hash) {
            throw 'keyp: checksum mismatch; nothing was installed'
        }
        Expand-Archive "$tmp\$archive" -DestinationPath $tmp
        New-Item -ItemType Directory $dir -Force | Out-Null
        Move-Item "$tmp\keyp.exe" "$dir\keyp.exe" -Force
    } finally {
        Remove-Item $tmp -Recurse -Force
    }

    $path = [Environment]::GetEnvironmentVariable('Path', 'User')
    if (($path -split ';') -notcontains $dir) {
        $updated = (@($path, $dir) | Where-Object { $_ }) -join ';'
        [Environment]::SetEnvironmentVariable('Path', $updated, 'User')
        $env:Path = "$env:Path;$dir"
        Write-Host "Added $dir to your PATH."
    }
    Write-Host "Installed $(& "$dir\keyp.exe" --version) in $dir"
}
