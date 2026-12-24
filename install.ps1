# Installs koli for the current user on Windows x64. No administrator rights.
#   irm https://raw.githubusercontent.com/tempestrimuru0/koli/main/install.ps1 | iex
# KOLI_DIR changes the folder; KOLI_NO_PATH=1 leaves PATH alone.
& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    $dir = $env:KOLI_DIR
    if (-not $dir) { $dir = Join-Path $env:LOCALAPPDATA 'Programs\koli' }
    # A relative folder in PATH would depend on the current one.
    $dir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($dir)
    $url = 'https://github.com/tempestrimuru0/koli/releases/latest/download/koli-windows-x64.zip'
    $zip = Join-Path ([IO.Path]::GetTempPath()) ('koli-' + [guid]::NewGuid() + '.zip')

    Write-Host "Downloading koli..."
    try {
        Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $zip
        New-Item -ItemType Directory -Force -Path $dir | Out-Null
        Expand-Archive -LiteralPath $zip -DestinationPath $dir -Force
    } finally {
        if (Test-Path -LiteralPath $zip) { Remove-Item -LiteralPath $zip }
    }

    if ($env:KOLI_NO_PATH -ne '1') {
        # Read PATH without expanding it, so entries such as %USERPROFILE% stay as they are.
        $key = Get-Item 'HKCU:\Environment'
        $path = [string]$key.GetValue('Path', '', 'DoNotExpandEnvironmentNames')
        if (($path -split ';') -notcontains $dir) {
            $new = (@($path.TrimEnd(';'), $dir) | Where-Object { $_ }) -join ';'
            Set-ItemProperty 'HKCU:\Environment' -Name Path -Value $new -Type ExpandString
        }
        # Also tells the other programs that the environment changed.
        [Environment]::SetEnvironmentVariable('KOLI_HOME', $dir, 'User')
        if (($env:Path -split ';') -notcontains $dir) { $env:Path += ";$dir" }
    }

    Write-Host "koli is installed in $dir"
    Write-Host "Try it: koli run `"$dir\examples\sudoku.koli`""
    Write-Host "Guide to give to your AI: $dir\AI-GUIDE.md"
}
