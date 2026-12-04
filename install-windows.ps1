# One-time Windows setup for the WakaTime plugin for OpenIDEA. It puts wakatime-cli on
# your PATH, so OpenIDEA finds it when you allow the plugin's process:wakatime-cli permission.
# Run it: right-click this file > Run with PowerShell. Then restart OpenIDEA.
# (winget doesn't do this: without admin rights or Developer Mode it puts the program on
# PATH only as wakatime-cli-windows-amd64, a name OpenIDEA doesn't look for.)
$ErrorActionPreference = 'Stop'
[Net.ServicePointManager]::SecurityProtocol = 'Tls12' # Windows PowerShell 5.1 on older builds
try {
    $w = Join-Path $env:USERPROFILE '.wakatime'
    # shortcut: x64 only, add wakatime-cli-windows-arm64 when someone needs Windows on ARM.
    $cli = Join-Path $w 'wakatime-cli-windows-amd64.exe'
    # A copy that only this script updates: other editors' WakaTime plugins replace the original,
    # and OpenIDEA refuses an approved program once its file changes.
    $bin = Join-Path $w 'openidea'
    New-Item -ItemType Directory -Force $w, $bin | Out-Null

    if (-not (Test-Path $cli)) {
        $zip = Join-Path $env:TEMP 'wakatime-cli-windows-amd64.zip'
        Write-Host '1. Downloading wakatime-cli...'
        Invoke-WebRequest 'https://github.com/wakatime/wakatime-cli/releases/latest/download/wakatime-cli-windows-amd64.zip' -OutFile $zip -UseBasicParsing
        Write-Host "   zip size: $((Get-Item $zip).Length) bytes"
        Write-Host '2. Unzipping...'
        Expand-Archive $zip $w -Force
        Remove-Item $zip
    }
    Write-Host "3. Files in ${w}:"
    Get-ChildItem $w | Format-Table Name, Length | Out-String | Write-Host
    if (-not (Test-Path $cli)) {
        throw 'wakatime-cli-windows-amd64.exe is missing after unzip. Antivirus may have removed it: check Windows Security > Protection history.'
    }

    $target = Join-Path $bin 'wakatime-cli.exe'
    Write-Host "4. Copying to $target and adding $bin to your PATH..."
    Copy-Item $cli $target -Force
    $parts = @(([Environment]::GetEnvironmentVariable('Path', 'User') -split ';') | Where-Object { $_ })
    if ($parts -notcontains $bin) {
        [Environment]::SetEnvironmentVariable('Path', (($parts + $bin) -join ';'), 'User')
    }
    Write-Host "5. wakatime-cli version: $(& $target --version)"

    Write-Host ''
    Write-Host 'DONE. Now close OpenIDEA fully and open it again.' -ForegroundColor Green
    Write-Host 'Then in Settings > Plugins > Installed > WakaTime > Permissions: if process:wakatime-cli was allowed before, clear it, then allow it again.'
} catch {
    Write-Host ''
    Write-Host "FAILED: $_" -ForegroundColor Red
    Write-Host 'Send this whole window (a screenshot is fine) to whoever sent you this file.'
} finally {
    Read-Host 'Press Enter to close' | Out-Null # keeps the window open when started with Run with PowerShell
}
