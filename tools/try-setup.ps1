# Installs RustyObs for this user, starts it, and removes it again. For a computer that has none: it is made for GitHub's.
param([Parameter(Mandatory)][string]$Setup)
$ErrorActionPreference = 'Stop'
$folder = "$env:LOCALAPPDATA\Programs\RustyObs"
$menu = "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\RustyObs.lnk"
$entry = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\RustyObs'
if (Test-Path $folder) { throw "RustyObs is already installed in $folder" }

function Expect([bool]$what, [string]$name) {
    if (-not $what) { throw "Not so: $name" }
    "ok  $name"
}
function Run([string]$file) {
    (Start-Process $file -ArgumentList '--quiet' -PassThru -Wait).ExitCode
    # The uninstaller goes on in a copy of itself.
    Wait-Process rustyobs-uninstall -Timeout 30 -ErrorAction SilentlyContinue
}

$env:RUSTYOBS_HOME = Join-Path ([IO.Path]::GetTempPath()) "rustyobs-try-$PID"
Expect ((Run $Setup) -eq 0) 'the setup installs'
Expect ((Test-Path "$folder\rustyobs.exe") -and (Test-Path "$folder\rustyobs_camera.dll") -and (Test-Path $menu) -and (Test-Path $entry)) 'everything is there'

$program = Start-Process "$folder\rustyobs.exe" -PassThru
foreach ($i in 1..60) {
    Start-Sleep -Milliseconds 500
    $program.Refresh()
    if ($program.HasExited -or $program.MainWindowHandle -ne 0) { break }
}
if ($program.HasExited) { 'it ended with 0x{0:X8}' -f $program.ExitCode } else { "its window is '$($program.MainWindowTitle)'" }
Expect (-not $program.HasExited -and $program.MainWindowTitle -eq 'RustyObs') 'the program shows its window'
Expect ((Run $Setup) -ne 0) 'an open program is not replaced'
Expect ((Run "$folder\uninstall.exe") -eq 0 -and (Test-Path "$folder\rustyobs.exe")) 'nor removed'
$null = $program.CloseMainWindow()
Expect ($program.WaitForExit(20000) -and $program.ExitCode -eq 0) 'it ends when its window is closed'

Expect ((Run $Setup) -eq 0) 'the setup installs over it'
$null = Run "$folder\uninstall.exe"
Expect (-not (Test-Path $folder) -and -not (Test-Path $menu) -and -not (Test-Path $entry)) 'nothing is left when it is removed'
Remove-Item -Recurse -Force $env:RUSTYOBS_HOME -ErrorAction SilentlyContinue
