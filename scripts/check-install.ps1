# Shows what is installed for this user. Changes nothing.
$dir = Join-Path $env:LOCALAPPDATA 'Programs\Tidepull'
"folder: $dir"
Get-ChildItem $dir -Recurse -File | ForEach-Object { '{0,10}  {1}' -f $_.Length, $_.FullName.Substring($dir.Length + 1) }
foreach ($k in 'Google\Chrome', 'Microsoft\Edge', 'BraveSoftware\Brave-Browser', 'Chromium') {
    $p = "HKCU:\Software\$k\NativeMessagingHosts\com.tidepull.host"
    $v = if (Test-Path $p) { (Get-Item $p).GetValue('') } else { 'not registered' }
    "$k -> $v"
}
$h = Get-Content (Join-Path $dir 'com.tidepull.host.json') -Raw | ConvertFrom-Json
"host: $($h.path) exists: $(Test-Path $h.path) allowed: $($h.allowed_origins)"
Get-ChildItem 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall' | Where-Object { $_.GetValue('DisplayName') -like 'Tidepull*' } |
    ForEach-Object { "uninstall entry: $($_.GetValue('DisplayName')) $($_.GetValue('DisplayVersion')) $($_.GetValue('UninstallString'))" }
$run = (Get-Item 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run').GetValue('Tidepull')
"start with Windows: $(if ($run) { $run } else { 'off' })"
$shell = New-Object -ComObject WScript.Shell
foreach ($d in [Environment]::GetFolderPath('Desktop'), [Environment]::GetFolderPath('Programs')) {
    Get-ChildItem $d -Filter 'Tidepull*.lnk' -Recurse | ForEach-Object { "shortcut: $($_.FullName) -> $($shell.CreateShortcut($_.FullName).TargetPath)" }
}
Get-Process Tidepull -ErrorAction SilentlyContinue | ForEach-Object { "running: $($_.Id) $($_.Path) window: '$($_.MainWindowTitle)' responding: $($_.Responding)" }
'end of check'
