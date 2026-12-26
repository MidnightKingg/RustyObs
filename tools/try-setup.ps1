# Installs Umbercast for this user, starts it, and removes it again. For a computer that has none: it is made for GitHub's.
param([Parameter(Mandatory)][string]$Setup)
$ErrorActionPreference = 'Stop'
$folder = "$env:LOCALAPPDATA\Programs\Umbercast"
$menu = "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\Umbercast.lnk"
$entry = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Umbercast'
if (Test-Path $folder) { throw "Umbercast is already installed in $folder" }

function Expect([bool]$what, [string]$name) {
    if (-not $what) { throw "Not so: $name" }
    "ok  $name"
}
function Run([string]$file) {
    (Start-Process $file -ArgumentList '--quiet' -PassThru -Wait).ExitCode
    # The uninstaller goes on in a copy of itself.
    Wait-Process umbercast-uninstall -Timeout 30 -ErrorAction SilentlyContinue
}

$env:UMBERCAST_HOME = Join-Path ([IO.Path]::GetTempPath()) "umbercast-try-$PID"
Expect ((Run $Setup) -eq 0) 'the setup installs'
Expect ((Test-Path "$folder\umbercast.exe") -and (Test-Path "$folder\umbercast_camera.dll") -and (Test-Path $menu) -and (Test-Path $entry)) 'everything is there'

# Its first window is a helper that nobody sees, so it is looked for by its title.
Add-Type -Namespace Try -Name User -MemberDefinition @'
[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindowW(string kind, string title);
[DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr window);
[DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr window, uint what, IntPtr w, IntPtr l);
'@
$program = Start-Process "$folder\umbercast.exe" -PassThru
foreach ($i in 1..60) {
    Start-Sleep -Milliseconds 500
    $window = [Try.User]::FindWindowW([NullString]::Value, 'Umbercast')
    if ($program.HasExited -or [Try.User]::IsWindowVisible($window)) { break }
}
if ($program.HasExited) { 'it ended with 0x{0:X8}' -f $program.ExitCode }
Expect (-not $program.HasExited -and [Try.User]::IsWindowVisible($window)) 'the program shows its window'
Expect ((Run $Setup) -ne 0) 'an open program is not replaced'
Expect ((Run "$folder\uninstall.exe") -eq 0 -and (Test-Path "$folder\umbercast.exe")) 'nor removed'
$WM_CLOSE = 0x10
$null = [Try.User]::PostMessageW($window, $WM_CLOSE, 0, 0)
Expect ($program.WaitForExit(20000) -and $program.ExitCode -eq 0) 'it ends when its window is closed'

Expect ((Run $Setup) -eq 0) 'the setup installs over it'
$null = Run "$folder\uninstall.exe"
Expect (-not (Test-Path $folder) -and -not (Test-Path $menu) -and -not (Test-Path $entry)) 'nothing is left when it is removed'
Remove-Item -Recurse -Force $env:UMBERCAST_HOME -ErrorAction SilentlyContinue
