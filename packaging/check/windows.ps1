# The platform checklist on a Windows runner, against published installers:
#   windows.ps1 -New <installer> -Prev <installer> -Speech <wav> -Out <dir>
# Installers are .msi or -setup.exe. Every check is recorded in
# <Out>\results.md and the script goes on, so one failure doesn't hide the
# next. Changes the machine (drivers, firewall): for throwaway runners only.
param([string]$New, [string]$Prev, [string]$Speech, [string]$Out)
if ($env:GITHUB_ACTIONS -ne 'true') { throw 'only for a CI runner' }

$msi = $New.EndsWith('.msi')
$dir = if ($msi) { "$env:ProgramFiles\ears" } else { "$env:LOCALAPPDATA\ears" }
$exe = "$dir\ears.exe"
$data = "$env:APPDATA\dev.dvjn.ears"
$settings = "$data\settings.json"
$historyFile = "$data\history.json"
New-Item -ItemType Directory -Force $Out | Out-Null
$results = "$Out\results.md"
"| check | result | detail |`n|---|---|---|" | Set-Content $results

function Record($name, $result, $detail = '') {
    $detail = ("$detail" -replace '[\r\n|]+', ' / ')
    if ($detail.Length -gt 400) { $detail = $detail.Substring(0, 400) }
    Write-Host "== ${name}: $result $detail"
    "| $name | $result | $detail |" | Add-Content $results
}
function Check($name, [scriptblock]$test) {
    try { $got = & $test; $ok = [bool]$got } catch { $got = $_; $ok = $false }
    Record $name $(if ($ok) { 'ok' } else { 'FAIL' }) ($got -join '; ')
}
function Wait-For($seconds, [scriptblock]$test) {
    $end = (Get-Date).AddSeconds($seconds)
    while (-not (& $test)) {
        if ((Get-Date) -gt $end) { return $false }
        Start-Sleep -Milliseconds 500
    }
    $true
}

Add-Type -AssemblyName System.Windows.Forms, System.Drawing, UIAutomationClient, UIAutomationTypes
Add-Type @'
using System; using System.Collections.Generic; using System.Runtime.InteropServices; using System.Text;
public static class Win {
  delegate bool Proc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumWindows(Proc p, IntPtr l);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
  struct RECT { public int L, T, R, B; }
  public static List<string> Of(uint pid) {
    var found = new List<string>();
    EnumWindows((h, l) => {
      uint p; GetWindowThreadProcessId(h, out p);
      if (p == pid && IsWindowVisible(h)) {
        var s = new StringBuilder(256); GetWindowText(h, s, 256);
        RECT r; GetWindowRect(h, out r);
        if (r.R > r.L && r.B > r.T) found.Add((r.R - r.L) + "x" + (r.B - r.T) + " at " + r.L + "," + r.T + " '" + s + "'");
      }
      return true;
    }, IntPtr.Zero);
    return found;
  }
}
'@
function Shot($name) {
    $b = [System.Windows.Forms.SystemInformation]::VirtualScreen
    $bmp = [System.Drawing.Bitmap]::new($b.Width, $b.Height)
    try {
        [System.Drawing.Graphics]::FromImage($bmp).CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size)
        $bmp.Save("$Out\$name.png")
    } catch { Write-Host "screenshot ${name}: $_" }
}
function Ears { Get-Process ears -ErrorAction SilentlyContinue }
function Windows { $p = Ears | Select-Object -First 1; if ($p) { [Win]::Of($p.Id) } }
function Install($file) {
    $p = if ($file.EndsWith('.msi')) {
        Start-Process msiexec -ArgumentList "/i `"$file`" /qn /norestart /l*v `"$Out\msi.log`"" -Wait -PassThru
    } else { Start-Process $file -ArgumentList '/S' -Wait -PassThru }
    $p.ExitCode
}
function Launch {
    $script:n++
    Start-Process $exe -RedirectStandardError "$Out\ears-$n.log"
    Wait-For 15 { Ears } | Out-Null
    Start-Sleep 5
}
function Log { Get-Content "$Out\ears-$n.log" -Tail 6 -ErrorAction SilentlyContinue }
function Quit { Ears | Stop-Process -Force; Wait-For 10 { -not (Ears) } | Out-Null }
function Set-Settings([scriptblock]$change) {
    $s = Get-Content $settings -Raw | ConvertFrom-Json
    & $change $s.settings
    $s | ConvertTo-Json -Depth 9 | Set-Content $settings
}
function Past { if (Test-Path $historyFile) { @(Get-Content $historyFile -Raw | ConvertFrom-Json) } else { @() } }
function Play { Start-Process pwsh -ArgumentList '-NoProfile', '-Command', "(New-Object System.Media.SoundPlayer '$Speech').PlaySync()" -WindowStyle Hidden -PassThru }
# Dictate the clip: toggle, play it, and let the silence stop end it.
function Dictate($name) {
    $before = @(Past).Count
    Start-Process $exe toggle -Wait
    Start-Sleep 2
    $player = Play
    Start-Sleep 6
    Shot "$name-recording"
    Check "${name}: overlay while recording" { Windows | Select-String 'ears - live' }
    $player.WaitForExit()
    if (Wait-For 40 { @(Past).Count -gt $before }) { Record "${name}: text" 'ok' (@(Past)[0]) }
    else { Record "${name}: text" 'FAIL' (Log) }
    Start-Sleep 1
    Shot "$name-done"
}

$n = 0
Record 'system' 'info' "$((Get-CimInstance Win32_OperatingSystem).Caption), explorer: $([bool](Get-Process explorer -ErrorAction SilentlyContinue))"

# --- The previous release, then its settings; upgrade while it runs ---
Record 'previous release installs' 'info' "exit code $(Install $Prev)"
Check 'installed where the README says' { Test-Path $exe }
Launch
Check 'previous release runs' { Ears | ForEach-Object Id }
Quit
Set-Settings {
    param($s)
    $s.silence_stop_secs = 4; $s.history_limit = 7
    $s.stt_servers[0].name = 'Mine'; $s.stt_servers[0].api_key = 'k-123'
}
'["an older dictation"]' | Set-Content $historyFile
Launch
$old = (Get-FileHash $exe).Hash
Record 'new release installs over a running ears' 'info' "exit code $(Install $New)"
Record 'after the upgrade' 'info' "ears $(if (Ears) { 'still runs' } else { 'was closed' })"
Check 'upgrade replaced the program' { (Get-FileHash $exe).Hash -ne $old }
Quit
if ((Get-FileHash $exe).Hash -eq $old) {
    Record 'installs again with ears closed' 'info' "exit code $(Install $New)"
    Check 'that replaced the program' { (Get-FileHash $exe).Hash -ne $old }
}
Check 'one entry in the installed apps' {
    $e = Get-ItemProperty HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*, HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\* -ErrorAction SilentlyContinue | Where-Object DisplayName -eq 'ears'
    if (@($e).Count -eq 1) { "$($e.DisplayName) $($e.DisplayVersion)" }
}
Check 'start menu shortcut' {
    Get-ChildItem "$env:APPDATA\Microsoft\Windows\Start Menu", "$env:ProgramData\Microsoft\Windows\Start Menu" -Recurse -Filter 'ears*.lnk' | ForEach-Object FullName
}

# --- Start ---
Launch
Check 'starts' { Ears | ForEach-Object Id }
Start-Sleep 20
Check 'stays running' { Ears | ForEach-Object { "$($_.Id) since $($_.StartTime)" } }
Shot 'started'
Check 'tray icon' {
    Get-ChildItem 'HKCU:\Control Panel\NotifyIconSettings' -ErrorAction SilentlyContinue | Get-ItemProperty |
        Where-Object ExecutablePath -like '*ears.exe' | ForEach-Object { "$($_.ExecutablePath): $($_.InitialTooltip)" }
}
Check 'settings kept' {
    $s = (Get-Content $settings -Raw | ConvertFrom-Json).settings
    if ($s.silence_stop_secs -eq 4 -and $s.history_limit -eq 7 -and $s.stt_servers[0].name -eq 'Mine' -and $s.stt_servers[0].api_key -eq 'k-123') { 'all four values' }
}
Check 'history kept' { @(Past)[0] -eq 'an older dictation' }

# --- Second launches ---
$first = (Ears).Id
Start-Process $exe -Wait
Start-Sleep 3
Check 'second launch opens the window' { Windows }
Check 'still one instance' { (Ears).Id -eq $first }
Shot 'main-window'
Quit

# --- A new user: no settings, no microphone ---
Move-Item $data "$env:TEMP\old-data"
Launch
Check 'settings file created' { (Get-Item $settings).Length }
Start-Process $exe toggle -Wait
Start-Sleep 5
Record 'toggle with no microphone' 'info' "$(Log) / windows: $(Windows)"
Shot 'no-microphone'
Quit

# --- Unreadable files are kept aside ---
foreach ($broken in '{"settings": {"stt_servers": [{"api_key": "one"},]}}', '{"settings": "two"}') {
    Set-Content $settings $broken
    Set-Content $historyFile '["a","b'
    Launch; Quit
}
Check 'broken settings: first copy' { Select-String -Path "$settings.bad" -Pattern 'one' }
Check 'broken settings: second copy' { Select-String -Path "$settings.bad.2" -Pattern 'two' }
Check 'broken history: first copy' { Select-String -Path "$historyFile.bad" -Pattern '"a","b' -SimpleMatch }
Check 'broken history: second copy' { Select-String -Path "$historyFile.bad.2" -Pattern '"a","b' -SimpleMatch }
Check 'broken settings: defaults written' { (Get-Content $settings -Raw | ConvertFrom-Json).settings.stt_servers[0].url }

# --- One instance ---
# Start-Process takes longer than a launch needs to find the pipe missing, so
# threads start them together. A killed ears leaves no pipe behind.
Add-Type @'
using System; using System.Collections.Concurrent; using System.Diagnostics; using System.Linq; using System.Threading;
public static class Burst {
  public static ConcurrentQueue<string> Log = new ConcurrentQueue<string>();
  // Returns the milliseconds between the first and the last start.
  public static double Start(string exe, int many) {
    Log.Clear();
    var all = new Process[many]; var gate = new Barrier(many);
    var threads = Enumerable.Range(0, many).Select(i => new Thread(() => {
      var p = all[i] = new Process { StartInfo = new ProcessStartInfo(exe) { UseShellExecute = false, RedirectStandardError = true } };
      p.ErrorDataReceived += (_, e) => { if (e.Data != null) Log.Enqueue(p.Id + ": " + e.Data); };
      gate.SignalAndWait(); p.Start(); p.BeginErrorReadLine();
    })).ToArray();
    foreach (var t in threads) t.Start();
    foreach (var t in threads) t.Join();
    var starts = all.Select(p => p.StartTime).ToArray();
    return (starts.Max() - starts.Min()).TotalMilliseconds;
  }
}
'@
function Burst($many, $rounds) {
    $counts = @(); $apart = @(); $bad = 0
    foreach ($round in 1..$rounds) {
        $apart += [Math]::Round([Burst]::Start($exe, $many))
        Start-Sleep 7
        $left = @(Ears)
        $counts += $left.Count
        if ($left.Count -ne 1) {
            $bad++
            Write-Host "round ${round}: $($left.Count) left"
            $left | ForEach-Object { Write-Host "$($_.Id) started $($_.StartTime.ToString('HH:mm:ss.fff'))" }
            [Burst]::Log | Out-Host
        }
        Quit
    }
    Record "$many launches at once: left per round" 'info' "$counts"
    Record "$many launches at once: milliseconds from first to last" 'info' "$apart"
    Record "$many launches at once: one left" $(if ($bad) { 'FAIL' } else { 'ok' }) "$bad of $rounds rounds failed"
}
Burst 2 20
Burst 6 10
Start-Process $exe -RedirectStandardError "$Out\starting.log"; Start-Sleep -Milliseconds 100
Start-Process $exe toggle -Wait
Start-Sleep 6
Check 'toggle while starting: one instance' { @(Ears).Count -eq 1 }
Check 'toggle while starting: records' { Select-String -Path "$Out\starting.log" -Pattern 'microphone' }
# A burst at an ears that already runs.
1..8 | ForEach-Object { Start-Process $exe }
Start-Sleep 5
Check 'eight launches at a running ears leave one' { if (@(Ears).Count -eq 1) { 'one' } else { throw "$(@(Ears).Count) left" } }
Quit

# --- Dictation through a virtual microphone ---
$cable = "$env:TEMP\vbcable"
Invoke-WebRequest https://download.vb-audio.com/Download_CABLE/VBCABLE_Driver_Pack45.zip -OutFile "$cable.zip"
if ((Get-FileHash "$cable.zip").Hash -ne 'B950E39F01AF1D04EA623C8F6D8EB9B6EA5C477C637295FABF20631C85116BFB') { throw 'not the expected VB-CABLE' }
Expand-Archive "$cable.zip" $cable
Get-ChildItem $cable -Filter *.cat | ForEach-Object {
    $cert = (Get-AuthenticodeSignature $_.FullName).SignerCertificate
    if ($cert) {
        $store = [System.Security.Cryptography.X509Certificates.X509Store]::new('TrustedPublisher', 'LocalMachine')
        $store.Open('ReadWrite'); $store.Add($cert); $store.Close()
    }
}
# Server editions deny the microphone to desktop apps until someone allows it.
foreach ($key in 'HKLM:', 'HKCU:') {
    foreach ($sub in '', '\NonPackaged') {
        $path = "$key\Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone$sub"
        if (-not (Test-Path $path)) { New-Item -Force $path | Out-Null }
        Record "microphone permission $key$sub" 'info' (Get-ItemProperty $path).Value
        Set-ItemProperty $path Value Allow
    }
}
Start-Service AudioEndpointBuilder, Audiosrv -ErrorAction SilentlyContinue
$setup = Start-Process "$cable\VBCABLE_Setup_x64.exe" -ArgumentList '-i', '-h' -PassThru
if (-not $setup.WaitForExit(90000)) { Shot 'cable-stuck'; $setup.Kill() }
Start-Sleep 5
Record 'audio devices' 'info' ((Get-PnpDevice -Class AudioEndpoint -ErrorAction SilentlyContinue | ForEach-Object { "$($_.FriendlyName): $($_.Status)" }) -join '; ')

$server = Start-Process python -ArgumentList "$PSScriptRoot\fake_stt.py", 18080, "$Out\server.log", '"Hello from the fake server."' -PassThru -WindowStyle Hidden
Set-Settings {
    param($s)
    $srv = $s.stt_servers[0]
    $srv.url = 'http://127.0.0.1:18080/v1'; $srv.api_key = 'k'; $srv.model = 'fake-stt'; $srv.kind = 'openai'
}
Launch
Dictate 'server'
Record 'server: requests' 'info' (Get-Content "$Out\server.log" -ErrorAction SilentlyContinue)
Check 'server: copied' { (Get-Clipboard) -eq 'Hello from the fake server.' }
Check 'no temporary files left' { -not (Get-ChildItem $data -Filter *.tmp) }
# Another program has the history open, sharing it the way most do.
foreach ($share in 'ReadWrite', 'ReadWrite, Delete') {
    $before = @(Past).Count
    $held = [IO.File]::Open($historyFile, 'Open', 'Read', $share)
    Start-Process $exe toggle -Wait; Start-Sleep 2; (Play).WaitForExit(); Start-Sleep 9
    $held.Close()
    Record "dictation with history.json open elsewhere ($share)" 'info' "$before -> $(@(Past).Count) on disk; temp files: $(@(Get-ChildItem $data -Filter *.tmp).Count)"
}
Quit

# --- https servers: a good certificate is accepted, a bad one refused ---
foreach ($url in 'https://huggingface.co', 'https://self-signed.badssl.com') {
    Set-Settings { param($s) $s.stt_servers[0].url = "$url/v1" }
    Launch; Start-Process $exe toggle -Wait; Start-Sleep 1; (Play).WaitForExit(); Start-Sleep 12
    Record "https: $url" 'info' (Log)
    Quit
}
Set-Settings { param($s) $s.stt_servers[0].url = 'http://127.0.0.1:18080/v1' }

# --- Typing into another app ---
Set-Settings { param($s) $s.auto_type = $true }
Launch
$typed = "$Out\typed.txt"
@"
Add-Type -AssemblyName System.Windows.Forms
`$f = [System.Windows.Forms.Form]@{ Text = 'typing target'; TopMost = `$true }
`$t = [System.Windows.Forms.TextBox]@{ Multiline = `$true; Dock = 'Fill' }
`$t.add_TextChanged({ Set-Content '$typed' `$t.Text })
`$f.Controls.Add(`$t); `$f.add_Shown({ `$f.Activate(); `$t.Focus() })
[System.Windows.Forms.Application]::Run(`$f)
"@ | Set-Content "$env:TEMP\target.ps1"
$target = Start-Process pwsh -ArgumentList '-NoProfile', '-STA', '-File', "$env:TEMP\target.ps1" -PassThru
Start-Sleep 5
Dictate 'typing'
Check 'typing: reached the other app' { (Get-Content $typed) -eq 'Hello from the fake server.' }
$target | Stop-Process
Quit
$server | Stop-Process

# --- This device ---
if (Select-String -Path $exe -Pattern 'tinyasr-models' -SimpleMatch -Quiet) {
    Set-Settings { param($s) $s.stt_selected = 'device'; $s.auto_type = $false }
    Launch
    Wait-For 120 { Test-Path "$data\tinyasr-models\silero_vad.onnx" } | Out-Null
    Start-Sleep 5
    Check 'device: model downloaded' { Get-ChildItem "$data\tinyasr-models" | ForEach-Object { "$($_.Name) $($_.Length)" } }
    Dictate 'device'
    Start-Process $exe -Wait; Start-Sleep 2; Shot 'device-window'
    Quit
    New-NetFirewallRule -DisplayName 'ears offline' -Direction Outbound -Program $exe -Action Block | Out-Null
    Launch
    Dictate 'offline'

    # The microphone goes away while recording.
    $before = @(Past).Count
    Start-Process $exe toggle -Wait
    Start-Sleep 2
    Play | Out-Null
    Start-Sleep 4
    Get-PnpDevice -Class AudioEndpoint, MEDIA | Where-Object FriendlyName -like '*VB-Audio*' |
        ForEach-Object { pnputil /disable-device $_.InstanceId /force } | Out-Host
    Start-Sleep 20
    Shot 'unplugged'
    Record 'microphone unplugged mid-dictation' 'info' "$((Get-PnpDevice -Class AudioEndpoint | Where-Object FriendlyName -like 'CABLE Output*').Status); history $before -> $(@(Past).Count): $(@(Past)[0]); $(Log)"
    Check 'unplugged: still running' { Ears | ForEach-Object Id }
    Quit
} else { Record 'this device' 'info' 'not in this release' }

# --- Uninstall: the data stays ---
$p = if ($msi) { Start-Process msiexec -ArgumentList "/x `"$New`" /qn /norestart" -Wait -PassThru }
else { Start-Process "$dir\uninstall.exe" -ArgumentList '/S' -Wait -PassThru }
Start-Sleep 5
Check 'uninstalled' { -not (Test-Path $exe) }
Record 'after the uninstall' 'info' "exit code $($p.ExitCode); data kept: $(Test-Path $settings)"
Check 'no crashes' {
    $c = Get-WinEvent -FilterHashtable @{ LogName = 'Application'; ProviderName = 'Application Error' } -ErrorAction SilentlyContinue | Where-Object Message -like '*ears.exe*'
    if ($c) { throw $c[0].Message } else { 'none' }
}
Get-Content $results | Add-Content ($env:GITHUB_STEP_SUMMARY)
# Otherwise the last program's exit code becomes the step's.
exit 0
