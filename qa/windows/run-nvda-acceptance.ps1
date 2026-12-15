<#
RustPy Windows GUI and NVDA screen-reader acceptance.

Run on a normal (non-admin) Windows 10/11 desktop, or double-click
run-nvda-acceptance.bat next to this file:

    powershell -NoProfile -ExecutionPolicy Bypass -File .\run-nvda-acceptance.ps1

What it does (about five minutes; do not touch the keyboard or mouse while the
RustPy window is being driven):

  Part A  GUI acceptance. Starts RustPy on a throw-away fixture project with a
          fresh configuration folder, waits for the window through UI
          Automation, replays a short tour with RustPy's own --input-script
          (Find Action, Settings, Go to File, typing, completion, menus, tool
          windows, terminal), takes a screenshot at each mark, and checks that
          the IDE exits by itself with code 0 and leaves no child process.
  Part B  Accessibility. Starts a private, portable NVDA (downloaded from NV
          Access, SHA-256 pinned, speech set to "silence" and logged to a
          file), starts RustPy again and moves keyboard focus through a fixed
          route with real key presses (editor, Project tree, File menu, Find
          Action, Settings controls, a notification, Go to Line). For every
          stop it records what NVDA spoke and what UI Automation reports as
          focused, and dumps the UI Automation tree of the main window and of
          the dialogs, flagging controls without a name.
  Timings  Time to the main window, every UI freeze RustPy logged (with the
          step that was running; a freeze fails), the input frame times, the
          slowest background tasks and, for every stop, the time from the key
          press to NVDA's speech (a slow stop is a warning).

Nothing is installed and no administrator rights are needed. An NVDA that is
already running is never touched: the script refuses to start (use -SkipNvda
to run the checks without speech). Your own RustPy settings, projects and NVDA
settings are not read or changed. Work files live in one folder under
C:\Users\Public (so that screenshots and logs do not show your user name) and
are deleted at the end, together with the portable NVDA (unless -KeepNvda).

Result: one zip file (default: on your Desktop) holding results.json,
summary.txt, nvda.log, the UI Automation dumps, screenshots and RustPy's logs.
Your user name and computer name are replaced in the text files. nvda.log keeps
only NVDA's start-up lines and what NVDA said, the keys pressed and its
warnings while RustPy or NVDA was in the foreground; the rest (other programs,
this console window) is removed, and so are Windows notifications of other
programs. Screenshots are taken only while RustPy is in front. Send the zip
back. Exit code: 0 all checks passed, 1 some check failed, 2 the run could not
be set up, 3 refused because NVDA is already running.

Options:
  -RustPy <path>       portable zip, folder or rustpy.exe to test (default: the
                       latest GitHub release's portable zip for this machine,
                       verified against the release's SHA256SUMS)
  -OutputDir <dir>     where the result folder and zip go (default: Desktop,
                       else next to this script)
  -SkipNvda            no NVDA: run Part A and the UI Automation checks only
  -KeepNvda            keep the portable NVDA folder (its path is printed)
  -Audible             let the private NVDA speak with its default voice
                       instead of the silent synthesizer
  -NvdaInstaller <exe> use an already downloaded nvda_<version>.exe (its
                       SHA-256 must match the pinned one)
  -NoOpenGl2           this machine has no OpenGL 2.0 driver (a virtual machine,
                       a hosted CI runner without Mesa): also check that RustPy
                       found OpenGL missing and drew with Direct3D 12 instead
  -SpeechLatencyWarnMs <ms>
                       warn when NVDA takes longer to answer a key press
                       (default by renderer: 500 with a graphics driver, 1000
                       with software OpenGL, 5000 when drawing on the CPU)
#>
[CmdletBinding()]
param(
    [string]$RustPy = '',
    [string]$OutputDir = '',
    [switch]$SkipNvda,
    [switch]$KeepNvda,
    [switch]$Audible,
    [string]$NvdaInstaller = '',
    [switch]$NoOpenGl2,
    [int]$SpeechLatencyWarnMs = 0
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
try { [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12 } catch {}

$ScriptVersion = 2
$Repository = 'themuddfamily/rustpy'
# The NVDA release this script was verified with (SHA-256 from NV Access's release notes).
$NvdaVersion = '2026.3.2'
$NvdaSha256 = 'daf2abfe6f94ba4cb842d39f1a65224a6c6954ad1cb965332d554b70169bd13e'
$NvdaUrls = @(
    "https://github.com/nvaccess/nvda/releases/download/release-$NvdaVersion/nvda_$NvdaVersion.exe",
    "https://download.nvaccess.org/releases/$NvdaVersion/nvda_$NvdaVersion.exe"
)
$StepTimeout = 12
$TabTimeout = 2

$Stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
$Here = Split-Path -Parent $MyInvocation.MyCommand.Path
$Checks = New-Object System.Collections.Generic.List[object]
$Stops = New-Object System.Collections.Generic.List[object]
$Summary = New-Object System.Collections.Generic.List[string]
$Unnamed = New-Object System.Collections.Generic.List[object]
$Results = [ordered]@{ schema = 1; script_version = $ScriptVersion; started = (Get-Date).ToString('s') }
$script:Fails = 0
$script:NvdaProcess = $null
$script:IdeProcess = $null
$script:SeenDescendants = @{}

# Get-FileHash is a script function of Windows PowerShell 5.1 and is missing when this
# script is started from PowerShell 7, whose module path the child process inherits.
function Get-Sha256([string]$Path) {
    $Stream = [System.IO.File]::OpenRead($Path)
    try {
        $Sha = [System.Security.Cryptography.SHA256]::Create()
        try { return ([System.BitConverter]::ToString($Sha.ComputeHash($Stream)) -replace '-', '').ToLowerInvariant() }
        finally { $Sha.Dispose() }
    } finally { $Stream.Dispose() }
}

function Say([string]$Line) { $Summary.Add($Line); Write-Host $Line }
function Add-Check([string]$Part, [string]$Name, [string]$Status, [string]$Detail = '') {
    $Checks.Add([ordered]@{ part = $Part; name = $Name; status = $Status; detail = (Clean-Text $Detail) })
    if ($Status -eq 'fail') { $script:Fails++ }
    # 'warn': a departure from Windows conventions that does not block NVDA users; reported, not failed.
    $Tag = $Status.ToUpperInvariant().PadRight(5)
    if ($Detail) { Say "$Tag $Name ($Detail)" } else { Say "$Tag $Name" }
}
function Check([string]$Part, [bool]$Ok, [string]$Name, [string]$Detail = '') {
    if ($Ok) { Add-Check $Part $Name 'pass' $Detail } else { Add-Check $Part $Name 'fail' $Detail }
}

# Removes what identifies the person or machine from text that goes into the bundle.
$PrivateValues = @()
foreach ($Value in @($env:USERPROFILE, $env:USERNAME, $env:COMPUTERNAME, $env:USERDOMAIN)) {
    if ($Value -and $Value.Length -ge 3) { $PrivateValues += $Value }
}
$PrivateValues = @($PrivateValues | Sort-Object Length -Descending)
function Clean-Text([string]$Text) {
    if (-not $Text) { return $Text }
    foreach ($Value in $PrivateValues) {
        $Replacement = if ($Value -eq $env:USERPROFILE) { '%USERPROFILE%' } elseif ($Value -eq $env:COMPUTERNAME) { '<computer>' } else { '<user>' }
        $Text = [regex]::Replace($Text, [regex]::Escape($Value), $Replacement, 'IgnoreCase')
        # The same path as JSON writes it (backslashes doubled).
        if ($Value.Contains('\')) { $Text = [regex]::Replace($Text, [regex]::Escape($Value.Replace('\', '\\')), $Replacement, 'IgnoreCase') }
    }
    return $Text
}
function Write-Utf8([string]$Path, [string]$Text) {
    [IO.File]::WriteAllText($Path, (Clean-Text $Text), (New-Object Text.UTF8Encoding($false)))
}

# ---------------------------------------------------------------------------------------------
# Timings and log filtering. Text in, objects out: no window, process or file access, so that
# qa/test_windows_acceptance.py can run these functions on synthetic logs.
# BEGIN pure helpers
$UnixEpoch = New-Object DateTime 1970, 1, 1, 0, 0, 0, ([DateTimeKind]::Utc)
$Invariant = [Globalization.CultureInfo]::InvariantCulture
function ConvertFrom-UnixMs([double]$Ms) { return $UnixEpoch.AddMilliseconds($Ms) }
function ConvertFrom-RoundTrip([string]$Text) {
    if (-not $Text) { return $null }
    return [DateTime]::Parse($Text, $Invariant, [Globalization.DateTimeStyles]::RoundtripKind)
}
function Format-Utc($Time) { if ($null -eq $Time) { return '' }; return $Time.ToUniversalTime().ToString('HH:mm:ss', $Invariant) + 'Z' }

# A freeze warning written in the second $At (the log's resolution) about a frame running for $Ms:
# the frame began between $At - $Ms and one second later.
function New-Freeze([datetime]$At, [int]$Ms, [string]$Action, [bool]$Ended) {
    return [ordered]@{ at = $At; ms = $Ms; action = $Action; ended = $Ended; earliest = $At.AddMilliseconds(-$Ms); latest = $At.AddMilliseconds(1000 - $Ms) }
}

# RustPy's log ("[2026-12-15T09:59:04Z WARN  rustpy_ui::freeze] ..."): UI freezes, the input frame
# summaries, slow background tasks and analyses. Its times are UTC, to the second.
function Get-RustPyTimings([string]$Text) {
    $Freezes = New-Object System.Collections.Generic.List[object]
    $Windows = New-Object System.Collections.Generic.List[object]
    $Tasks = New-Object System.Collections.Generic.List[object]
    $Analyses = New-Object System.Collections.Generic.List[object]
    $Busy = $null
    foreach ($Line in ($Text -split "`r?`n")) {
        $M = [regex]::Match($Line, '^\[(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d)(?:\.\d+)?Z\s+[A-Z]+\s+[^\]]*\]\s(.*)$')
        if (-not $M.Success) { continue }
        $At = [DateTime]::ParseExact($M.Groups[1].Value, 'yyyy-MM-ddTHH:mm:ss', $Invariant, [Globalization.DateTimeStyles]'AssumeUniversal, AdjustToUniversal')
        $Message = $M.Groups[2].Value
        $F = [regex]::Match($Message, '^UI freeze: the UI thread has been busy for (\d+) ms \(last action: (.*?)\)\.')
        if ($F.Success) {
            if ($Busy) { $Freezes.Add($Busy) }
            $Busy = New-Freeze $At ([int]$F.Groups[1].Value) $F.Groups[2].Value $false
            continue
        }
        $F = [regex]::Match($Message, '^UI freeze: a frame took (\d+) ms \(last action: (.*)\)\s*$')
        if ($F.Success) {
            $Frame = New-Freeze $At ([int]$F.Groups[1].Value) $F.Groups[2].Value $true
            # The watchdog warns while the frame still runs; the frame's own warning follows when it
            # ends. Both describe one freeze, unless the frame was shorter than what the watchdog saw;
            # together they tell more precisely when it began.
            if ($Busy -and ($Frame.ms -lt $Busy.ms -or ($At - $Busy.at).TotalSeconds -gt ($Frame.ms / 1000.0 + 2))) { $Freezes.Add($Busy) }
            elseif ($Busy -and $Busy.earliest -le $Frame.latest -and $Frame.earliest -le $Busy.latest) {
                if ($Busy.earliest -gt $Frame.earliest) { $Frame.earliest = $Busy.earliest }
                if ($Busy.latest -lt $Frame.latest) { $Frame.latest = $Busy.latest }
            }
            $Busy = $null
            $Freezes.Add($Frame)
            continue
        }
        $F = [regex]::Match($Message, '^frames with input: n=(\d+) p50=(\d+) ms p95=(\d+) ms max=(\d+) ms')
        if ($F.Success) {
            $Windows.Add([ordered]@{ at = $At; n = [int]$F.Groups[1].Value; p50 = [int]$F.Groups[2].Value; p95 = [int]$F.Groups[3].Value; max = [int]$F.Groups[4].Value })
            continue
        }
        $F = [regex]::Match($Message, "^background task '(.*)' (\w+) after (\d+) ms")
        if ($F.Success) {
            $Task = [ordered]@{ name = $F.Groups[1].Value; ms = [int]$F.Groups[3].Value; at = (Format-Utc $At) }
            if ($F.Groups[2].Value -ne 'Finished') { $Task.state = $F.Groups[2].Value }
            $Tasks.Add($Task)
            continue
        }
        $F = [regex]::Match($Message, '^analysis of (.+?) took (\d+) ms')
        if ($F.Success) {
            $File = ($F.Groups[1].Value -split '[\\/]')[-1]
            $Analyses.Add([ordered]@{ file = $File; ms = [int]$F.Groups[2].Value; at = (Format-Utc $At) })
        }
    }
    if ($Busy) { $Freezes.Add($Busy) }
    $Frames = [ordered]@{ windows = $Windows.Count; frames = 0; worst_ms = $null; worst_at = ''; p95_ms = $null; p50_ms = $null }
    if ($Windows.Count) {
        $Worst = $Windows[0]
        foreach ($W in $Windows) { $Frames.frames += $W.n; if ($W.max -gt $Worst.max) { $Worst = $W } }
        $Frames.worst_ms = $Worst.max
        $Frames.worst_at = Format-Utc $Worst.at
        # Each line summarizes about ten seconds; the highest p95 and the median p50 of those.
        $Frames.p95_ms = (@($Windows | ForEach-Object { $_.p95 }) | Measure-Object -Maximum).Maximum
        $P50 = @($Windows | ForEach-Object { $_.p50 } | Sort-Object)
        $Frames.p50_ms = $P50[[int][math]::Floor(($P50.Count - 1) / 2)]
    }
    return [ordered]@{
        freezes = $Freezes.ToArray()
        input_frames = $Frames
        slowest_tasks = @($Tasks | Sort-Object { -$_.ms } | Select-Object -First 5)
        slowest_analyses = @($Analyses | Sort-Object { -$_.ms } | Select-Object -First 3)
    }
}

# Script steps as UTC intervals: Part A from the trace's first_frame and `mark` rows (a step is
# the input that leads to its mark), with the process start and end.
function Get-TraceSteps([string]$TraceText, [double]$StartUnixMs, [double]$EndUnixMs) {
    $Steps = New-Object System.Collections.Generic.List[object]
    $FirstFrame = $null
    $Previous = $null
    foreach ($Line in ($TraceText -split "`r?`n")) {
        $M = [regex]::Match($Line, '"epoch_ns":(\d+),"kind":"(first_frame|script_step)","data":\{(?:"label":"([^"]*)")?')
        if (-not $M.Success) { continue }
        $Ms = [double]$M.Groups[1].Value / 1e6
        if ($M.Groups[2].Value -eq 'first_frame') { if ($null -eq $FirstFrame) { $FirstFrame = $Ms; $Previous = $Ms }; continue }
        $From = if ($null -ne $Previous) { $Previous } else { $StartUnixMs }
        $Steps.Add([ordered]@{ label = "tour step '$($M.Groups[3].Value)'"; start = (ConvertFrom-UnixMs $From); end = (ConvertFrom-UnixMs $Ms) })
        $Previous = $Ms
    }
    if ($null -ne $Previous -and $EndUnixMs -gt $Previous) { $Steps.Add([ordered]@{ label = 'after the tour (exit)'; start = (ConvertFrom-UnixMs $Previous); end = (ConvertFrom-UnixMs $EndUnixMs) }) }
    if ($null -ne $FirstFrame) { $Steps.Insert(0, [ordered]@{ label = 'start-up'; start = (ConvertFrom-UnixMs $StartUnixMs); end = (ConvertFrom-UnixMs $FirstFrame) }) }
    $FirstFrameMs = if ($null -ne $FirstFrame -and $StartUnixMs -gt 0) { [int][math]::Round($FirstFrame - $StartUnixMs) } else { $null }
    return [ordered]@{ first_frame_ms = $FirstFrameMs; steps = $Steps.ToArray() }
}

# Part B's steps: each stop from its first key press (or its start, without keys) to its end.
function Get-StopSteps($Stops) {
    $Steps = New-Object System.Collections.Generic.List[object]
    foreach ($S in $Stops) {
        $From = ConvertFrom-RoundTrip "$($S.sent)"; if (-not $From) { $From = ConvertFrom-RoundTrip "$($S.began)" }
        $To = ConvertFrom-RoundTrip "$($S.ended)"
        if ($From -and $To) { $Steps.Add([ordered]@{ label = "$($S.stop)"; start = $From.ToUniversalTime(); end = $To.ToUniversalTime() }) }
    }
    return $Steps.ToArray()
}

# The step that was running when a freeze began: the last one to start before the latest time
# the freeze can have begun (a frame that freezes handles input sent before it). When the freeze
# began only after that step had ended, "after" it.
function Find-Step($Freeze, $Steps) {
    $Running = $null
    foreach ($S in $Steps) { if ($S.start -le $Freeze.latest -and (-not $Running -or $S.start -ge $Running.start)) { $Running = $S } }
    if (-not $Running) { return 'before the first script step' }
    if ($Freeze.earliest -gt $Running.end.AddSeconds(1)) { return "after $($Running.label)" }
    return "$($Running.label)"
}
function Format-Freeze($Freeze) {
    $Kind = if ($Freeze.ended) { '' } else { ' (UI thread still busy when last seen)' }
    return "$($Freeze.ms) ms during $($Freeze.step), last action: $($Freeze.action), at $(Format-Utc $Freeze.at)$Kind"
}

# NVDA's log: "<LEVEL> - <source> (HH:MM:SS.mmm) - <thread> (<id>):" then the entry's lines.
$NvdaHeader = '^([A-Z]+) - (.+?) \((\d\d):(\d\d):(\d\d)\.(\d{3})\) - .*:\s*$'
function Convert-SpeechLine([string]$Line) {
    if ($Line -notmatch '^Speaking \[(.*)\]\s*$') { return '' }
    $Body = $Matches[1] -replace 'LangChangeCommand \([^)]*\)', '' -replace '[A-Za-z]+Command\([^)]*\)', ''
    $Words = @([regex]::Matches($Body, "'((?:[^'\\]|\\.)*)'|`"((?:[^`"\\]|\\.)*)`"") | ForEach-Object { if ($_.Groups[1].Success) { $_.Groups[1].Value } else { $_.Groups[2].Value } })
    $Words = @($Words | ForEach-Object { $_ -replace '\\n', ' ' -replace "\\'", "'" -replace '\\\\', '\' } | Where-Object { $_.Trim() })
    return ($Words -join ' ')
}
function Get-NvdaEntries([string]$Text, [datetime]$Day) {
    $Entries = New-Object System.Collections.Generic.List[object]
    $Entry = $null
    $Base = $Day.Date
    $Last = $null
    foreach ($Line in ($Text -split "`r?`n")) {
        $M = [regex]::Match($Line, $NvdaHeader)
        if ($M.Success) {
            $Time = $Base.Add((New-Object TimeSpan 0, ([int]$M.Groups[3].Value), ([int]$M.Groups[4].Value), ([int]$M.Groups[5].Value), ([int]$M.Groups[6].Value)))
            # Past midnight.
            if ($Last -and ($Last - $Time).TotalHours -gt 12) { $Base = $Base.AddDays(1); $Time = $Time.AddDays(1) }
            $Last = $Time
            $Source = $M.Groups[2].Value
            $Kind = switch ($Source) { 'speech.speech.speak' { 'speech' } 'speech.speech.speakTypedCharacters' { 'typed' } 'inputCore.InputManager.executeGesture' { 'gesture' } default { 'other' } }
            $Entry = [ordered]@{ time = $Time; level = $M.Groups[1].Value; source = $Source; kind = $Kind; header = $Line; lines = (New-Object System.Collections.Generic.List[string]); text = '' }
            $Entries.Add($Entry)
            continue
        }
        if (-not $Entry) { continue }
        $Entry.lines.Add($Line)
        if ($Entry.kind -eq 'speech' -and -not $Entry.text) { $Entry.text = Convert-SpeechLine $Line }
        elseif ($Entry.kind -eq 'gesture' -and $Line -match '^Input: (.*?)\s*$') { $Entry.text = $Matches[1] }
    }
    return $Entries.ToArray()
}

# Which program had the foreground: $Changes are {time, pid} samples (pid 0: no foreground
# window, for example while windows switch, keeps the previous owner); $Ours holds the process
# ids of RustPy and NVDA.
function Resolve-Foreground($Changes, [hashtable]$Ours) {
    $Out = New-Object System.Collections.Generic.List[object]
    $Previous = $false
    foreach ($C in $Changes) {
        $Mine = if ([int]$C.pid -eq 0) { $Previous } else { $Ours.ContainsKey([int]$C.pid) }
        $Out.Add([pscustomobject]@{ time = $C.time; ours = $Mine })
        $Previous = $Mine
    }
    return ,$Out.ToArray()
}
function Get-OwnerAt($Timeline, [datetime]$Time) {
    $Mine = $false
    foreach ($C in $Timeline) { if ($C.time -le $Time) { $Mine = $C.ours } else { break } }
    return $Mine
}
# The foreground is sampled every 25 ms, so a window that has just come to the front may be
# recorded a little after NVDA started to announce it.
function Test-OursAt($Timeline, [datetime]$Time) {
    return ((Get-OwnerAt $Timeline $Time) -or (Get-OwnerAt $Timeline $Time.AddMilliseconds(60)))
}
# Windows' own announcement of another program's notification ("New notification from ...").
function Test-ForeignNotification([string]$Text) { return [bool]($Text -match '^\s*(New notification from|Notification from)\b') }
function Hide-Addresses([string]$Text) { return [regex]::Replace($Text, '[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(\.[A-Za-z0-9-]+)*', '<address>') }

# The NVDA log as it goes into the bundle: NVDA's own start-up and shutdown lines, and what it
# spoke, the keys and its warnings while RustPy or NVDA had the foreground. Entries written while
# another program was in front are replaced by one line per run of them; Windows notifications
# are removed and mail-style addresses hidden.
function Format-NvdaLog($Entries, $Timeline) {
    $Out = New-Object System.Collections.Generic.List[string]
    $Removed = 0; $Notifications = 0; $Run = 0; $RunFrom = $null; $RunTo = $null
    foreach ($E in $Entries) {
        $Clock = $E.time.ToString('HH:mm:ss.fff', $Invariant)
        $Mine = Test-OursAt $Timeline $E.time
        if ($E.level -ne 'INFO' -and -not $Mine) {
            if ($Run -eq 0) { $RunFrom = $Clock }
            $Run++; $RunTo = $Clock; $Removed++
            continue
        }
        if ($Run) { $Out.Add("($Run log entries from $RunFrom to $RunTo removed: another program was in the foreground)"); $Run = 0 }
        if ($E.kind -eq 'speech' -and (Test-ForeignNotification $E.text)) {
            $Out.Add($E.header); $Out.Add('(a Windows notification of another program, removed)'); $Notifications++
            continue
        }
        $Out.Add($E.header)
        foreach ($L in $E.lines) { if ($L.Trim()) { $Out.Add((Hide-Addresses $L)) } }
    }
    if ($Run) { $Out.Add("($Run log entries from $RunFrom to $RunTo removed: another program was in the foreground)") }
    return [ordered]@{ text = ($Out -join "`r`n") + "`r`n"; removed = $Removed; notifications = $Notifications }
}

# Key press to speech for each stop that sent keys: for every key press NVDA logged that NVDA
# answered (spoke, with RustPy in front, before the next key press), the time to that speech;
# the stop's latency is the longest. A key the script sends on before anything is said (the
# characters of a typed word, or a key that moves nothing) is timed from the last of them, so the
# script's own pauses between keys do not count, and a freeze that holds back the echo does.
function Measure-SpeechLatency($Stops, $Entries, $Timeline) {
    $Out = New-Object System.Collections.Generic.List[object]
    foreach ($S in $Stops) {
        $Sent = ConvertFrom-RoundTrip "$($S.sent)"
        $Ended = ConvertFrom-RoundTrip "$($S.ended)"
        if (-not $Sent -or -not $Ended) { continue }
        $Sent = $Sent.ToLocalTime(); $Ended = $Ended.ToLocalTime()
        $Pending = $null; $Keys = 0; $Answered = 0; $Ms = $null; $Key = $null; $Said = $null
        foreach ($E in $Entries) {
            if ($E.time -gt $Ended) { break }
            if ($E.time -lt $Sent.AddMilliseconds(-150)) { continue }
            if ($E.kind -eq 'gesture') { $Pending = $E; $Keys++; continue }
            if (-not $Pending -or $E.kind -ne 'speech' -or -not $E.text.Trim() -or (Test-ForeignNotification $E.text) -or -not (Test-OursAt $Timeline $E.time)) { continue }
            $Gap = [int][math]::Round(($E.time - $Pending.time).TotalMilliseconds)
            if ($null -eq $Ms -or $Gap -gt $Ms) { $Ms = $Gap; $Key = $Pending; $Said = $E }
            $Answered++; $Pending = $null
        }
        if (-not $Keys) { continue }
        $First = if ($Said) { $Said.text } else { '' }
        if ($First.Length -gt 80) { $First = $First.Substring(0, 80) + '...' }
        $KeyName = if ($Key) { $Key.text -replace '^kb\([^)]*\):', '' } else { '' }
        $Out.Add([ordered]@{ stop = "$($S.stop)"; key = $KeyName; latency_ms = $Ms; speech = $First; keys = $Keys; answered = $Answered })
    }
    return $Out.ToArray()
}

# The warning threshold for key press to speech. NVDA follows RustPy's accessibility tree, which
# is updated when a frame is drawn, so the renderer sets the pace. Measured without a freeze, the
# slowest key took 0.26 s on a PC with a graphics driver, 0.28 s with Mesa's software OpenGL
# (llvmpipe) on a hosted runner and 3.8 s with Direct3D 12 drawn on the CPU (WARP); a 1.9 s UI
# freeze took 1.4 to 2.2 s. The limits leave about twice the healthy time (more on the CPU,
# whose times vary most); a freeze itself fails its own check whatever the renderer.
function Get-SpeechLatencyLimit([string]$Renderer, [int]$Override) {
    if ($Override -gt 0) { return [ordered]@{ ms = $Override; reason = 'set with -SpeechLatencyWarnMs' } }
    if ($Renderer -match 'CPU, software|softpipe|Basic Render') { return [ordered]@{ ms = 5000; reason = 'drawing on the CPU (WARP or softpipe)' } }
    if ($Renderer -match 'llvmpipe|swrast|GDI Generic|software') { return [ordered]@{ ms = 1000; reason = 'software OpenGL (llvmpipe)' } }
    return [ordered]@{ ms = 500; reason = 'a graphics driver' }
}
function Get-Percentile($Values, [double]$Fraction) {
    $Sorted = @($Values | Sort-Object)
    if (-not $Sorted.Count) { return $null }
    return $Sorted[[math]::Max(0, [int][math]::Ceiling($Sorted.Count * $Fraction) - 1)]
}

# One part's timings for results.json: freezes with the step that ran, input frames, tasks.
function Get-PartTimings([string]$LogText, $Steps, $WindowMs) {
    $T = Get-RustPyTimings $LogText
    $Freezes = @($T.freezes | ForEach-Object {
        $F = $_
        $F.step = Find-Step $F $Steps
        [ordered]@{ ms = $F.ms; step = $F.step; action = $F.action; at = (Format-Utc $F.at); ended = $F.ended; text = (Format-Freeze $F) }
    })
    return [ordered]@{ window_ms = $WindowMs; freezes = $Freezes; input_frames = $T.input_frames; slowest_tasks = $T.slowest_tasks; slowest_analyses = $T.slowest_analyses }
}
# The speech latency summary: measured stops, percentiles, the stops above the limit.
function Get-LatencySummary($Measured, $Limit) {
    $Timed = @($Measured | Where-Object { $null -ne $_.latency_ms })
    $Values = @($Timed | ForEach-Object { [int]$_.latency_ms })
    $Slow = @($Timed | Where-Object { $_.latency_ms -gt $Limit.ms } | Sort-Object { -$_.latency_ms })
    $Worst = @($Timed | Sort-Object { -$_.latency_ms } | Select-Object -First 1)
    return [ordered]@{
        limit_ms = $Limit.ms; limit_reason = $Limit.reason
        stops = $Timed.Count; without_speech = @($Measured | Where-Object { $null -eq $_.latency_ms }).Count
        p50_ms = (Get-Percentile $Values 0.5); p95_ms = (Get-Percentile $Values 0.95)
        worst_ms = $(if ($Worst.Count) { $Worst[0].latency_ms } else { $null }); worst_stop = $(if ($Worst.Count) { $Worst[0].stop } else { '' })
        slow = $Slow; slowest = @($Timed | Sort-Object { -$_.latency_ms } | Select-Object -First 5); measured = @($Measured)
    }
}

function Format-BuildSource($Source) {
    $Sha = "$($Source.exe_sha256)"; if ($Sha.Length -gt 12) { $Sha = $Sha.Substring(0, 12) + '...' }
    switch ("$($Source.kind)") {
        'release' { return "release $($Source.release), $($Source.asset); rustpy.exe SHA-256 $Sha" }
        'zip' { return "portable zip $($Source.asset); rustpy.exe SHA-256 $Sha" }
        'folder' { return "rustpy.exe from the given folder; SHA-256 $Sha" }
        default { return "the given rustpy.exe; SHA-256 $Sha" }
    }
}
# END pure helpers

# ---------------------------------------------------------------------------------------------
# Native helpers: window lookup and activation, real keyboard input (SendInput), DPI.
# C# 5 syntax: Windows PowerShell 5.1 compiles this with the .NET Framework compiler.
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
Add-Type -AssemblyName System.IO.Compression.FileSystem
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
namespace RustPyNvdaQa {
public static class Native {
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left; public int Top; public int Right; public int Bottom; }
    [StructLayout(LayoutKind.Sequential)] struct KEYBDINPUT { public ushort wVk; public ushort wScan; public uint dwFlags; public uint time; public IntPtr dwExtraInfo; }
    [StructLayout(LayoutKind.Sequential)] struct MOUSEINPUT { public int dx; public int dy; public uint mouseData; public uint dwFlags; public uint time; public IntPtr dwExtraInfo; }
    [StructLayout(LayoutKind.Explicit)] struct INPUTUNION { [FieldOffset(0)] public MOUSEINPUT mi; [FieldOffset(0)] public KEYBDINPUT ki; }
    [StructLayout(LayoutKind.Sequential)] struct INPUT { public uint type; public INPUTUNION u; }
    delegate bool EnumProc(IntPtr hwnd, IntPtr lParam);
    [DllImport("user32.dll", SetLastError = true)] static extern uint SendInput(uint count, INPUT[] inputs, int size);
    [DllImport("user32.dll")] static extern uint MapVirtualKey(uint code, uint mapType);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern short VkKeyScan(char ch);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr hwnd);
    [DllImport("user32.dll")] static extern bool BringWindowToTop(IntPtr hwnd);
    [DllImport("user32.dll")] static extern bool ShowWindow(IntPtr hwnd, int cmd);
    [DllImport("user32.dll")] static extern bool IsIconic(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern bool IsWindow(IntPtr hwnd);
    [DllImport("user32.dll")] static extern bool AttachThreadInput(uint attach, uint to, bool doAttach);
    [DllImport("kernel32.dll")] static extern uint GetCurrentThreadId();
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr hwnd, out RECT rect);
    [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr hwnd, int attribute, out RECT rect, int size);
    [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr hwnd);
    [DllImport("user32.dll")] static extern bool SetProcessDpiAwarenessContext(IntPtr value);
    [DllImport("user32.dll")] static extern bool SetProcessDPIAware();
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindow(string className, string title);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr hwnd, StringBuilder text, int count);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr hwnd, StringBuilder text, int count);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc callback, IntPtr lParam);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr hwnd, uint msg, IntPtr wParam, IntPtr lParam);
    [DllImport("user32.dll")] static extern bool SystemParametersInfo(uint action, uint param, ref bool value, uint winIni);

    public static void DpiAware() {
        try { if (SetProcessDpiAwarenessContext(new IntPtr(-4))) return; } catch (Exception) { }
        try { SetProcessDPIAware(); } catch (Exception) { }
    }
    public static string Title(IntPtr hwnd) { StringBuilder b = new StringBuilder(512); GetWindowText(hwnd, b, b.Capacity); return b.ToString(); }
    public static string ClassOf(IntPtr hwnd) { StringBuilder b = new StringBuilder(256); GetClassName(hwnd, b, b.Capacity); return b.ToString(); }
    public static uint PidOf(IntPtr hwnd) { uint pid; GetWindowThreadProcessId(hwnd, out pid); return pid; }
    public static uint ForegroundPid() { IntPtr f = GetForegroundWindow(); return f == IntPtr.Zero ? 0 : PidOf(f); }
    public static IntPtr[] VisibleWindowsOf(uint[] pids) {
        List<IntPtr> found = new List<IntPtr>();
        HashSet<uint> wanted = new HashSet<uint>(pids);
        EnumWindows(delegate(IntPtr h, IntPtr l) {
            if (IsWindowVisible(h) && wanted.Contains(PidOf(h))) found.Add(h);
            return true;
        }, IntPtr.Zero);
        return found.ToArray();
    }
    public static RECT Frame(IntPtr hwnd) {
        RECT r;
        if (DwmGetWindowAttribute(hwnd, 9, out r, Marshal.SizeOf(typeof(RECT))) != 0) GetWindowRect(hwnd, out r);
        return r;
    }
    public static bool Activate(IntPtr hwnd) {
        if (IsIconic(hwnd)) ShowWindow(hwnd, 9);
        IntPtr fg = GetForegroundWindow();
        if (fg == hwnd) return true;
        uint ignored;
        uint fgThread = fg == IntPtr.Zero ? 0 : GetWindowThreadProcessId(fg, out ignored);
        uint me = GetCurrentThreadId();
        bool attached = fgThread != 0 && fgThread != me && AttachThreadInput(me, fgThread, true);
        try { BringWindowToTop(hwnd); ShowWindow(hwnd, 5); SetForegroundWindow(hwnd); }
        finally { if (attached) AttachThreadInput(me, fgThread, false); }
        return GetForegroundWindow() == hwnd;
    }
    public static void MinimizeRestore(IntPtr hwnd) { ShowWindow(hwnd, 6); System.Threading.Thread.Sleep(300); ShowWindow(hwnd, 9); }
    public static bool ScreenReaderFlag() { bool on = false; SystemParametersInfo(0x0046, 0, ref on, 0); return on; }
    // WM_NULL to every top-level window: a program unloads hook libraries (NVDA's helper) that are
    // no longer used when its windows next handle a message.
    public static void NudgeAllWindows() { PostMessage(new IntPtr(0xFFFF), 0, IntPtr.Zero, IntPtr.Zero); }

    static INPUT Key(ushort vk, bool up) {
        INPUT i = new INPUT();
        i.type = 1;
        i.u.ki.wVk = vk;
        i.u.ki.wScan = (ushort)MapVirtualKey(vk, 0);
        uint flags = up ? 2u : 0u;
        if ((vk >= 0x21 && vk <= 0x28) || vk == 0x2D || vk == 0x2E || vk == 0x5B) flags |= 1u;
        i.u.ki.dwFlags = flags;
        return i;
    }
    static ushort Vk(string name) {
        string n = name.ToLowerInvariant();
        switch (n) {
            case "ctrl": case "control": return 0x11;
            case "alt": return 0x12;
            case "shift": return 0x10;
            case "tab": return 0x09;
            case "enter": case "return": return 0x0D;
            case "escape": case "esc": return 0x1B;
            case "space": return 0x20;
            case "backspace": return 0x08;
            case "pageup": return 0x21;
            case "pagedown": return 0x22;
            case "end": return 0x23;
            case "home": return 0x24;
            case "left": return 0x25;
            case "up": return 0x26;
            case "right": return 0x27;
            case "down": return 0x28;
            case "insert": return 0x2D;
            case "delete": return 0x2E;
        }
        if (n.Length == 1 && n[0] >= 'a' && n[0] <= 'z') return (ushort)(0x41 + n[0] - 'a');
        if (n.Length == 1 && n[0] >= '0' && n[0] <= '9') return (ushort)(0x30 + n[0] - '0');
        if (n.Length >= 2 && n[0] == 'f') { int f; if (int.TryParse(n.Substring(1), out f) && f >= 1 && f <= 24) return (ushort)(0x6F + f); }
        throw new ArgumentException("unknown key name: " + name);
    }
    // "ctrl+alt+s", "shift+Tab", "Escape": modifiers down, key down/up, modifiers up.
    public static void Chord(string spec) {
        string[] parts = spec.Split('+');
        List<INPUT> seq = new List<INPUT>();
        ushort[] vks = new ushort[parts.Length];
        for (int i = 0; i < parts.Length; i++) vks[i] = Vk(parts[i].Trim());
        for (int i = 0; i < vks.Length; i++) seq.Add(Key(vks[i], false));
        for (int i = vks.Length - 1; i >= 0; i--) seq.Add(Key(vks[i], true));
        SendInput((uint)seq.Count, seq.ToArray(), Marshal.SizeOf(typeof(INPUT)));
    }
    // Text through the keyboard layout (VkKeyScan), Unicode packets for the rest.
    public static void Text(string text) {
        foreach (char c in text) {
            List<INPUT> seq = new List<INPUT>();
            short scan = VkKeyScan(c);
            int shiftState = scan == -1 ? -1 : (scan >> 8) & 0xFF;
            if (scan != -1 && (shiftState & 6) == 0) {
                ushort vk = (ushort)(scan & 0xFF);
                if ((shiftState & 1) != 0) seq.Add(Key(0x10, false));
                seq.Add(Key(vk, false));
                seq.Add(Key(vk, true));
                if ((shiftState & 1) != 0) seq.Add(Key(0x10, true));
            } else {
                INPUT down = new INPUT(); down.type = 1; down.u.ki.wScan = c; down.u.ki.dwFlags = 4;
                INPUT up = new INPUT(); up.type = 1; up.u.ki.wScan = c; up.u.ki.dwFlags = 6;
                seq.Add(down); seq.Add(up);
            }
            SendInput((uint)seq.Count, seq.ToArray(), Marshal.SizeOf(typeof(INPUT)));
            System.Threading.Thread.Sleep(40);
        }
    }
}
// Which process owns the foreground window, sampled every 25 ms: tells NVDA's speech about
// RustPy from speech about other programs.
public static class ForegroundWatch {
    static System.Threading.Thread worker;
    static volatile bool running;
    static readonly List<long> ticks = new List<long>();
    static readonly List<uint> pids = new List<uint>();
    public static void Start() {
        if (running) return;
        running = true;
        worker = new System.Threading.Thread(Loop);
        worker.IsBackground = true;
        worker.Start();
    }
    static void Loop() {
        uint last = 0xFFFFFFFF;
        while (running) {
            uint pid = Native.ForegroundPid();
            if (pid != last) { lock (ticks) { ticks.Add(DateTime.Now.Ticks); pids.Add(pid); } last = pid; }
            System.Threading.Thread.Sleep(25);
        }
    }
    public static void Stop() { running = false; if (worker != null) worker.Join(1000); }
    public static long[] Ticks() { lock (ticks) { return ticks.ToArray(); } }
    public static uint[] Pids() { lock (ticks) { return pids.ToArray(); } }
}
}
'@
[RustPyNvdaQa.Native]::DpiAware()

# ---------------------------------------------------------------------------------------------
# Folders.
$PublicRoot = if ($env:PUBLIC -and (Test-Path -LiteralPath $env:PUBLIC)) { $env:PUBLIC } else { Join-Path $env:LOCALAPPDATA 'Temp' }
$Work = Join-Path $PublicRoot "rustpy-nvda-acceptance-$Stamp-$PID"
try { New-Item -ItemType Directory -Force -Path $Work | Out-Null } catch {
    $Work = Join-Path ([IO.Path]::GetTempPath()) "rustpy-nvda-acceptance-$Stamp-$PID"
    New-Item -ItemType Directory -Force -Path $Work | Out-Null
}
if (-not $OutputDir) {
    $Desktop = [Environment]::GetFolderPath('Desktop')
    $OutputDir = if ($Desktop -and (Test-Path -LiteralPath $Desktop)) { $Desktop } else { $Here }
}
New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null
$Bundle = Join-Path $OutputDir "rustpy-nvda-acceptance-$Stamp"
New-Item -ItemType Directory -Force -Path $Bundle | Out-Null
$Shots = Join-Path $Bundle 'screenshots'
New-Item -ItemType Directory -Force -Path $Shots | Out-Null

Say "RustPy Windows GUI and NVDA acceptance (script version $ScriptVersion)  $(Get-Date -Format s)"
Say "Collected: Windows version, display scale, processor, memory size and graphics adapter names; RustPy's logs, UI Automation"
Say "dumps and screenshots of the RustPy window (taken only while it is in front) on a throw-away"
Say "project; NVDA's log with its start-up lines and what it said, the keys pressed and its warnings"
Say "while RustPy or NVDA was in the foreground. Speech and keys in other programs (and this window)"
Say "and Windows notifications of other programs are removed; your user name and computer name are"
Say "replaced in the text files. Nothing is uploaded."
Say "Please do not use the keyboard or mouse until the script says it has finished."
Say ""

# ---------------------------------------------------------------------------------------------
# Machine information.
function Get-MachineInfo {
    $Info = [ordered]@{}
    try {
        $Cv = Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion'
        $Info.windows = "$($Cv.ProductName) $($Cv.DisplayVersion) build $($Cv.CurrentBuild).$($Cv.UBR)"
        if ([int]$Cv.CurrentBuild -ge 22000) { $Info.windows = $Info.windows -replace 'Windows 10', 'Windows 11' }
        $Info.edition = "$($Cv.EditionID)"
    } catch { $Info.windows = [Environment]::OSVersion.VersionString }
    $Info.architecture = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
    $Info.powershell = "$($PSVersionTable.PSVersion) $($PSVersionTable.PSEdition)"
    $Info.ui_culture = (Get-UICulture).Name
    $Info.github_actions = ($env:GITHUB_ACTIONS -eq 'true')
    if ($env:ImageOS) { $Info.runner_image = "$env:ImageOS $env:ImageVersion" }
    try {
        $Info.gpu = @(Get-CimInstance Win32_VideoController | ForEach-Object { "$($_.Name) (driver $($_.DriverVersion))" })
    } catch { $Info.gpu = @() }
    # Speech latency with CPU rendering depends on the processor: record it with the results.
    try {
        $Info.cpu = @(Get-CimInstance Win32_Processor | ForEach-Object { "$($_.Name.Trim()) ($($_.NumberOfCores) cores, $($_.NumberOfLogicalProcessors) threads)" })
        $Info.memory_gb = [int][math]::Round((Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory / 1GB)
    } catch { $Info.cpu = @() }
    try {
        Add-Type -AssemblyName System.Windows.Forms
        $Info.screens = @([System.Windows.Forms.Screen]::AllScreens | ForEach-Object { "$($_.Bounds.Width)x$($_.Bounds.Height)$(if ($_.Primary) { ' primary' })" })
    } catch {}
    try {
        $Dpi = (Get-ItemProperty 'HKCU:\Control Panel\Desktop\WindowMetrics' -ErrorAction Stop).AppliedDPI
        if ($Dpi) { $Info.system_dpi = [int]$Dpi; $Info.system_scale_percent = [int]([int]$Dpi * 100 / 96) }
    } catch {}
    $Info.screen_reader_flag_before = [RustPyNvdaQa.Native]::ScreenReaderFlag()
    return $Info
}
$Machine = Get-MachineInfo
$Results.machine = $Machine
Say "Windows: $($Machine.windows) ($($Machine.architecture)), PowerShell $($Machine.powershell)"
Say "Processor: $(@($Machine.cpu) -join '; '), $($Machine.memory_gb) GB memory"
Say "Graphics: $(@($Machine.gpu) -join '; ')"
Say "Screens: $(@($Machine.screens) -join '; '), scale $($Machine.system_scale_percent)%"

# ---------------------------------------------------------------------------------------------
# Process helpers.
function Get-ProcessTable { return @(Get-CimInstance Win32_Process -ErrorAction SilentlyContinue) }
function Get-Descendants([int]$Root) {
    $Table = Get-ProcessTable
    $Children = @{}
    foreach ($P in $Table) {
        $Key = [int]$P.ParentProcessId
        if (-not $Children.ContainsKey($Key)) { $Children[$Key] = New-Object System.Collections.Generic.List[object] }
        $Children[$Key].Add($P)
    }
    $Out = New-Object System.Collections.Generic.List[object]
    $Queue = New-Object System.Collections.Generic.Queue[int]
    $Queue.Enqueue($Root)
    while ($Queue.Count) {
        $Id = $Queue.Dequeue()
        if ($Children.ContainsKey($Id)) {
            foreach ($C in $Children[$Id]) {
                # A PID can be reused by an unrelated, older process: children start after parents.
                $Out.Add($C); $Queue.Enqueue([int]$C.ProcessId)
            }
        }
    }
    return $Out.ToArray()
}
$script:OurPids = @{}
function Remember-Descendants([int]$Root) {
    $script:OurPids[$Root] = $true
    foreach ($P in (Get-Descendants $Root)) {
        $script:OurPids[[int]$P.ProcessId] = $true
        $Key = "$($P.ProcessId)@$($P.CreationDate.Ticks)"
        if (-not $script:SeenDescendants.ContainsKey($Key)) {
            $Line = "$($P.CommandLine)"; if ($Line.Length -gt 240) { $Line = $Line.Substring(0, 240) + '...' }
            $script:SeenDescendants[$Key] = [ordered]@{ pid = [int]$P.ProcessId; name = "$($P.Name)"; created = $P.CreationDate; command = (Clean-Text $Line) }
        }
    }
}
function Get-LiveDescendants {
    $Alive = @()
    $Table = Get-ProcessTable
    foreach ($Seen in $script:SeenDescendants.Values) {
        $Match = @($Table | Where-Object { [int]$_.ProcessId -eq $Seen.pid -and $_.CreationDate -eq $Seen.created })
        if ($Match.Count) { $Alive += "$($Seen.name) ($($Seen.pid))" }
    }
    return $Alive
}
function Stop-Tree([int]$Root) {
    foreach ($P in @(Get-Descendants $Root)) { try { Stop-Process -Id $P.ProcessId -Force -ErrorAction SilentlyContinue } catch {} }
    try { Stop-Process -Id $Root -Force -ErrorAction SilentlyContinue } catch {}
}
function Ide-Pids([int]$Root) {
    $Ids = @([uint32]$Root)
    foreach ($P in (Get-Descendants $Root)) { $Ids += [uint32]$P.ProcessId }
    return [uint32[]]$Ids
}
function Quote-Arg([string]$A) {
    if ($A -and $A -notmatch '[\s"]') { return $A }
    return '"' + ($A -replace '(\\*)"', '$1$1\"' -replace '(\\+)$', '$1$1') + '"'
}

# ---------------------------------------------------------------------------------------------
# The build under test.
function Get-Arch { $A = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }; if ($A -eq 'ARM64') { 'arm64' } else { 'x86_64' } }
function Download([string]$Url, [string]$Path) {
    Invoke-WebRequest -UseBasicParsing -Uri $Url -OutFile $Path -Headers @{ 'User-Agent' = 'rustpy-nvda-acceptance' }
}
function Resolve-RustPy {
    $Source = [ordered]@{}
    $AppDir = Join-Path $Work 'app'
    $Candidate = $RustPy
    if (-not $Candidate) {
        $Arch = Get-Arch
        Say "Looking up the latest RustPy release for $Arch..."
        $Release = Invoke-RestMethod -UseBasicParsing -Uri "https://api.github.com/repos/$Repository/releases/latest" -Headers @{ 'User-Agent' = 'rustpy-nvda-acceptance' }
        $Zip = @($Release.assets | Where-Object { $_.name -match "^rustpy-.*-windows-$Arch-portable\.zip$" }) | Select-Object -First 1
        $Sums = @($Release.assets | Where-Object { $_.name -eq 'SHA256SUMS' }) | Select-Object -First 1
        if (-not $Zip -or -not $Sums) { throw "release $($Release.tag_name) has no portable zip for $Arch or no SHA256SUMS" }
        $Downloads = Join-Path $Work 'download'
        New-Item -ItemType Directory -Force -Path $Downloads | Out-Null
        $ZipPath = Join-Path $Downloads $Zip.name
        $SumsPath = Join-Path $Downloads 'SHA256SUMS'
        Say "Downloading $($Zip.name) ($([int]($Zip.size / 1MB)) MB)..."
        Download $Zip.browser_download_url $ZipPath
        Download $Sums.browser_download_url $SumsPath
        $Expected = $null
        foreach ($Line in Get-Content -LiteralPath $SumsPath) {
            if ($Line -match '^([0-9a-fA-F]{64})\s+\*?(.+)$' -and $Matches[2].Trim() -eq $Zip.name) { $Expected = $Matches[1].ToLowerInvariant() }
        }
        $Actual = (Get-Sha256 $ZipPath)
        if (-not $Expected -or $Expected -ne $Actual) { throw "SHA-256 of $($Zip.name) is $Actual, SHA256SUMS says '$Expected'" }
        Say "SHA-256 verified against the release's SHA256SUMS."
        $Source.kind = 'release'; $Source.release = "$($Release.tag_name)"; $Source.asset = $Zip.name; $Source.sha256 = $Actual
        $Candidate = $ZipPath
    }
    $Candidate = (Resolve-Path -LiteralPath $Candidate).Path
    if ((Test-Path -LiteralPath $Candidate -PathType Container)) {
        $Exe = @(Get-ChildItem -LiteralPath $Candidate -Recurse -Filter 'rustpy.exe' -File -ErrorAction SilentlyContinue | Sort-Object { $_.FullName.Length }) | Select-Object -First 1
        if (-not $Exe) {
            $Zips = @(Get-ChildItem -LiteralPath $Candidate -Recurse -Filter '*portable.zip' -File -ErrorAction SilentlyContinue)
            $Arch = Get-Arch
            $Zip = @($Zips | Where-Object { $_.Name -match "-$Arch-portable\.zip$" }) + $Zips | Select-Object -First 1
            if (-not $Zip) { throw "no rustpy.exe or portable zip under $Candidate" }
            $Candidate = $Zip.FullName
        } else { $Candidate = $Exe.FullName; if (-not $Source.kind) { $Source.kind = 'folder' } }
    }
    if ($Candidate -match '\.zip$') {
        if (-not $Source.kind) { $Source.kind = 'zip'; $Source.asset = (Split-Path -Leaf $Candidate); $Source.sha256 = (Get-Sha256 $Candidate) }
        Say "Extracting $(Split-Path -Leaf $Candidate)..."
        [IO.Compression.ZipFile]::ExtractToDirectory($Candidate, $AppDir)
        $Exe = @(Get-ChildItem -LiteralPath $AppDir -Recurse -Filter 'rustpy.exe' -File | Sort-Object { $_.FullName.Length }) | Select-Object -First 1
        if (-not $Exe) { throw "no rustpy.exe in $Candidate" }
        $Candidate = $Exe.FullName
    } elseif (-not $Source.kind) { $Source.kind = 'exe' }
    $Source.exe_sha256 = (Get-Sha256 $Candidate)
    return @{ Exe = $Candidate; Source = $Source }
}

# ---------------------------------------------------------------------------------------------
# UI Automation.
$UiaProps = @(
    [System.Windows.Automation.AutomationElement]::NameProperty,
    [System.Windows.Automation.AutomationElement]::ControlTypeProperty,
    [System.Windows.Automation.AutomationElement]::AutomationIdProperty,
    [System.Windows.Automation.AutomationElement]::IsKeyboardFocusableProperty,
    [System.Windows.Automation.AutomationElement]::HasKeyboardFocusProperty,
    [System.Windows.Automation.AutomationElement]::IsEnabledProperty,
    [System.Windows.Automation.AutomationElement]::IsOffscreenProperty,
    [System.Windows.Automation.AutomationElement]::HelpTextProperty,
    [System.Windows.Automation.AutomationElement]::BoundingRectangleProperty,
    [System.Windows.Automation.AutomationElement]::AcceleratorKeyProperty,
    [System.Windows.Automation.AutomationElement]::AccessKeyProperty,
    [System.Windows.Automation.TogglePattern]::ToggleStateProperty,
    [System.Windows.Automation.ExpandCollapsePattern]::ExpandCollapseStateProperty,
    [System.Windows.Automation.ValuePattern]::ValueProperty,
    [System.Windows.Automation.ValuePattern]::IsReadOnlyProperty,
    [System.Windows.Automation.SelectionItemPattern]::IsSelectedProperty,
    [System.Windows.Automation.RangeValuePattern]::ValueProperty
)
$Interactive = @('Button', 'CheckBox', 'ComboBox', 'Edit', 'Hyperlink', 'ListItem', 'MenuItem', 'RadioButton', 'Slider', 'Spinner', 'TabItem', 'TreeItem', 'SplitButton', 'DataItem')
function Cached($El, $Prop, [bool]$IgnoreDefault = $true) {
    try {
        $V = $El.GetCachedPropertyValue($Prop, $IgnoreDefault)
        # ReferenceEquals: PowerShell's -eq would convert NotSupported to $true when $V is a Boolean.
        if ([object]::ReferenceEquals($V, [System.Windows.Automation.AutomationElement]::NotSupported)) { return $null }
        return $V
    } catch { return $null }
}
function Describe-Element($El, [switch]$Cache) {
    if (-not $El) { return $null }
    $D = [ordered]@{}
    try {
        if ($Cache) {
            $Ct = Cached $El ([System.Windows.Automation.AutomationElement]::ControlTypeProperty)
            $D.role = if ($Ct) { $Ct.ProgrammaticName -replace '^ControlType\.', '' } else { '?' }
            $D.name = "$(Cached $El ([System.Windows.Automation.AutomationElement]::NameProperty))"
            $D.focusable = [bool](Cached $El ([System.Windows.Automation.AutomationElement]::IsKeyboardFocusableProperty) $false)
            $D.focused = [bool](Cached $El ([System.Windows.Automation.AutomationElement]::HasKeyboardFocusProperty) $false)
            $D.enabled = [bool](Cached $El ([System.Windows.Automation.AutomationElement]::IsEnabledProperty) $false)
            $D.offscreen = [bool](Cached $El ([System.Windows.Automation.AutomationElement]::IsOffscreenProperty) $false)
            $D.id = "$(Cached $El ([System.Windows.Automation.AutomationElement]::AutomationIdProperty))"
            $D.help = "$(Cached $El ([System.Windows.Automation.AutomationElement]::HelpTextProperty))"
            $D.shortcut = "$(Cached $El ([System.Windows.Automation.AutomationElement]::AcceleratorKeyProperty))$(Cached $El ([System.Windows.Automation.AutomationElement]::AccessKeyProperty))"
            $T = Cached $El ([System.Windows.Automation.TogglePattern]::ToggleStateProperty); if ($null -ne $T) { $D.toggle = "$T" }
            $E = Cached $El ([System.Windows.Automation.ExpandCollapsePattern]::ExpandCollapseStateProperty); if ($null -ne $E) { $D.expand = "$E" }
            $V = Cached $El ([System.Windows.Automation.ValuePattern]::ValueProperty); if ($null -ne $V) { $D.value = "$V" }
            $S = Cached $El ([System.Windows.Automation.SelectionItemPattern]::IsSelectedProperty); if ($null -ne $S) { $D.selected = [bool]$S }
            $R = Cached $El ([System.Windows.Automation.RangeValuePattern]::ValueProperty); if ($null -ne $R) { $D.range = "$R" }
            $B = Cached $El ([System.Windows.Automation.AutomationElement]::BoundingRectangleProperty) $false
            if ($B -and -not $B.IsEmpty) { $D.rect = '{0},{1} {2}x{3}' -f [int]$B.X, [int]$B.Y, [int]$B.Width, [int]$B.Height }
        } else {
            $C = $El.Current
            $D.role = $C.ControlType.ProgrammaticName -replace '^ControlType\.', ''
            $D.name = "$($C.Name)"
            $D.focusable = [bool]$C.IsKeyboardFocusable
            $D.enabled = [bool]$C.IsEnabled
            $D.id = "$($C.AutomationId)"
            try { $D.toggle = "$($El.GetCurrentPropertyValue([System.Windows.Automation.TogglePattern]::ToggleStateProperty, $true))" } catch {}
            if ($D.toggle -eq "$([System.Windows.Automation.AutomationElement]::NotSupported)") { $D.Remove('toggle') }
            try { $V = $El.GetCurrentPropertyValue([System.Windows.Automation.ValuePattern]::ValueProperty, $true); if ($V -ne [System.Windows.Automation.AutomationElement]::NotSupported) { $D.value = "$V" } } catch {}
        }
    } catch { $D.error = "$_" }
    return $D
}
function Format-Node($D) {
    $Flags = @()
    if ($D.focusable) { $Flags += 'focusable' }
    if ($D.focused) { $Flags += 'FOCUSED' }
    if (-not $D.enabled) { $Flags += 'disabled' }
    if ($D.offscreen) { $Flags += 'offscreen' }
    if ($D.Contains('toggle')) { $Flags += "toggle=$($D.toggle)" }
    if ($D.Contains('expand')) { $Flags += "expand=$($D.expand)" }
    if ($D.Contains('selected') -and $D.selected) { $Flags += 'selected' }
    if ($D.Contains('value') -and $D.value) { $V = $D.value; if ($V.Length -gt 60) { $V = $V.Substring(0, 60) + '...' }; $Flags += "value='$($V -replace "`r?`n", '\n')'" }
    if ($D.Contains('range')) { $Flags += "range=$($D.range)" }
    if ($D.shortcut) { $Flags += "shortcut=$($D.shortcut)" }
    if ($D.Contains('rect')) { $Flags += "@$($D.rect)" }
    if ($D.help) { $H = $D.help; if ($H.Length -gt 60) { $H = $H.Substring(0, 60) + '...' }; $Flags += "help='$H'" }
    return "[$($D.role)] '$($D.name)' $($Flags -join ' ')".TrimEnd()
}
# Dumps every visible top-level window of the IDE; returns the node count and flags unnamed controls.
function Dump-Uia([string]$Label, [uint32[]]$Pids) {
    $Lines = New-Object System.Collections.Generic.List[string]
    $Count = 0
    $Roles = @{}
    $Request = New-Object System.Windows.Automation.CacheRequest
    foreach ($P in $UiaProps) { $Request.Add($P) }
    $Request.TreeScope = [System.Windows.Automation.TreeScope]::Subtree
    $Request.TreeFilter = [System.Windows.Automation.Automation]::RawViewCondition
    foreach ($Hwnd in [RustPyNvdaQa.Native]::VisibleWindowsOf($Pids)) {
        $Lines.Add("== window '$([RustPyNvdaQa.Native]::Title($Hwnd))' class $([RustPyNvdaQa.Native]::ClassOf($Hwnd)) dpi $([RustPyNvdaQa.Native]::GetDpiForWindow($Hwnd))")
        $Request.Push()
        try { $Root = [System.Windows.Automation.AutomationElement]::FromHandle($Hwnd) } catch { $Lines.Add("  (UI Automation failed: $_)"); continue } finally { $Request.Pop() }
        $Stack = New-Object System.Collections.Generic.Stack[object]
        $Stack.Push(@($Root, 0, ''))
        while ($Stack.Count -and $Count -lt 6000) {
            $Item = $Stack.Pop()
            $El = $Item[0]; $Depth = $Item[1]; $Path = $Item[2]
            $D = Describe-Element $El -Cache
            $Count++
            $Roles[$D.role] = 1 + $(if ($Roles.ContainsKey($D.role)) { $Roles[$D.role] } else { 0 })
            $Lines.Add(('  ' * $Depth) + (Format-Node $D))
            $Here2 = if ($D.name) { "$Path > [$($D.role)] '$($D.name)'" } else { "$Path > [$($D.role)]" }
            if (-not $D.name.Trim() -and -not $D.offscreen -and ($D.focusable -or $Interactive -contains $D.role)) {
                $Unnamed.Add([ordered]@{ dump = $Label; role = $D.role; focusable = $D.focusable; enabled = $D.enabled; id = $D.id; path = (Clean-Text $Path); value = "$($D.value)"; rect = "$($D.rect)" })
            }
            $Kids = @()
            try { $Kids = @($El.CachedChildren) } catch {}
            for ($I = $Kids.Count - 1; $I -ge 0; $I--) { $Stack.Push(@($Kids[$I], ($Depth + 1), $Here2)) }
        }
    }
    Write-Utf8 (Join-Path $Bundle "uia-$Label.txt") ($Lines -join "`r`n")
    return @{ Count = $Count; Roles = $Roles; Text = ($Lines -join "`n") }
}
function Focused-Element {
    try { return (Describe-Element ([System.Windows.Automation.AutomationElement]::FocusedElement)) } catch { return $null }
}

# ---------------------------------------------------------------------------------------------
# Screenshots of a window (physical pixels; this process is DPI aware).
$script:ShotsSkipped = New-Object System.Collections.Generic.List[string]
function Save-Shot([IntPtr]$Hwnd, [string]$Name) {
    try {
        # A copy of the screen: only while RustPy is in front, so that no other window is in it
        # (between two windows, for a moment, no window is in front).
        $Owner = [RustPyNvdaQa.Native]::PidOf($Hwnd)
        for ($Try = 0; $Try -lt 10 -and [RustPyNvdaQa.Native]::ForegroundPid() -ne $Owner; $Try++) { Start-Sleep -Milliseconds 100 }
        if ([RustPyNvdaQa.Native]::ForegroundPid() -ne $Owner) { $script:ShotsSkipped.Add($Name); return $false }
        $R = [RustPyNvdaQa.Native]::Frame($Hwnd)
        $W = $R.Right - $R.Left; $H = $R.Bottom - $R.Top
        if ($W -le 0 -or $H -le 0) { return $false }
        $Bmp = New-Object System.Drawing.Bitmap $W, $H
        $G = [System.Drawing.Graphics]::FromImage($Bmp)
        $G.CopyFromScreen($R.Left, $R.Top, 0, 0, (New-Object System.Drawing.Size $W, $H))
        $Bmp.Save((Join-Path $Shots "$Name.png"), [System.Drawing.Imaging.ImageFormat]::Png)
        $G.Dispose(); $Bmp.Dispose()
        return $true
    } catch { return $false }
}

# ---------------------------------------------------------------------------------------------
# RustPy launch with an isolated configuration.
$Project = Join-Path $Work 'project'
function New-Fixture([string]$Path) {
    $script:Project = $Path
    New-Item -ItemType Directory -Force -Path (Join-Path $Project 'pkg') | Out-Null
    [IO.File]::WriteAllText((Join-Path $Project 'main.py'), "def greet(name):`n    return 'Hello ' + name`n`n`nprint(greet('NVDA'))`n")
    [IO.File]::WriteAllText((Join-Path $Project 'util.py'), "VALUE = 42`n")
    [IO.File]::WriteAllText((Join-Path $Project 'pkg\__init__.py'), "")
}
# Settings for a scripted run: no update check, no exit confirmation, no reopened projects;
# menu mnemonics (Alt+F opens File) so the menu bar can be reached from the keyboard.
$SettingsJson = '{"reopen_last_project": false, "confirm_exit": false, "updates": {"check_automatically": false, "download_automatically": false}, "menus": {"appearance": {"menu_mnemonics": true}}}'
function Start-Ide([string]$Name, [string[]]$Extra, [hashtable]$Env) {
    $Config = Join-Path $Work "config-$Name"
    foreach ($D in @($Config, (Join-Path $Work "system-$Name"), (Join-Path $Work "log-$Name"))) { New-Item -ItemType Directory -Force -Path $D | Out-Null }
    [IO.File]::WriteAllText((Join-Path $Config 'settings.json'), $SettingsJson)
    $Info = New-Object System.Diagnostics.ProcessStartInfo
    $Info.FileName = $script:Exe
    $Info.Arguments = ((@('--verbose', $Project, '--open-file', (Join-Path $Project 'main.py')) + $Extra | ForEach-Object { Quote-Arg $_ }) -join ' ')
    $Info.WorkingDirectory = $Project
    $Info.UseShellExecute = $false
    foreach ($K in @($Info.EnvironmentVariables.Keys)) { if ("$K" -like 'RUSTPY_*') { $Info.EnvironmentVariables.Remove("$K") } }
    $Info.EnvironmentVariables['RUSTPY_CONFIG_DIR'] = $Config
    $Info.EnvironmentVariables['RUSTPY_SYSTEM_DIR'] = (Join-Path $Work "system-$Name")
    $Info.EnvironmentVariables['RUSTPY_LOG_DIR'] = (Join-Path $Work "log-$Name")
    $Info.EnvironmentVariables['RUSTPY_TRUST_ALL'] = '1'
    $Info.EnvironmentVariables['RUSTPY_NO_STARTUP_TIPS'] = '1'
    if ($Env) { foreach ($K in $Env.Keys) { $Info.EnvironmentVariables[$K] = $Env[$K] } }
    # RustPy's console output (its --verbose log) goes to files, not to this window.
    $Info.RedirectStandardOutput = $true
    $Info.RedirectStandardError = $true
    $script:SeenDescendants = @{}
    $P = [System.Diagnostics.Process]::Start($Info)
    foreach ($Stream in @(@($P.StandardOutput, 'stdout'), @($P.StandardError, 'stderr'))) {
        $File = [IO.File]::Create((Join-Path $Work "$($Stream[1])-$Name.txt"))
        $script:Pipes += ,@($Stream[0].BaseStream.CopyToAsync($File), $File)
    }
    return $P
}
$script:Pipes = @()
function Close-Pipes {
    foreach ($Pipe in $script:Pipes) { try { [void]$Pipe[0].Wait(3000) } catch {}; try { $Pipe[1].Dispose() } catch {} }
    $script:Pipes = @()
}
function Wait-Window([System.Diagnostics.Process]$Proc, [int]$Seconds) {
    $Deadline = (Get-Date).AddSeconds($Seconds)
    while ((Get-Date) -lt $Deadline) {
        $Pids = Ide-Pids $Proc.Id
        foreach ($H in [RustPyNvdaQa.Native]::VisibleWindowsOf($Pids)) {
            # The IDE's own window (a child process's console window can be visible too).
            $Owner = Get-Process -Id ([RustPyNvdaQa.Native]::PidOf($H)) -ErrorAction SilentlyContinue
            if ($Owner -and $Owner.ProcessName -eq 'rustpy' -and [RustPyNvdaQa.Native]::Title($H)) { return $H }
        }
        if ($Proc.HasExited) { return [IntPtr]::Zero }
        Start-Sleep -Milliseconds 250
    }
    return [IntPtr]::Zero
}
function Copy-Log([string]$Name) {
    Close-Pipes
    $Err = Join-Path $Work "stderr-$Name.txt"
    if ((Test-Path -LiteralPath $Err) -and (Get-Item -LiteralPath $Err).Length) { Write-Utf8 (Join-Path $Bundle "rustpy-$Name-console.txt") (Read-Shared $Err) }
    $Log = Join-Path $Work "log-$Name\rustpy.log"
    if (Test-Path -LiteralPath $Log) {
        $Text = [IO.File]::ReadAllText($Log)
        Write-Utf8 (Join-Path $Bundle "rustpy-$Name.log") $Text
        return $Text
    }
    return ''
}
function Log-Facts([string]$Text, [string]$Part) {
    $Facts = [ordered]@{}
    foreach ($Key in 'version', 'renderer', 'vendor') {
        $M = [regex]::Match($Text, "opengl ${Key}: ([^\r\n]*)")
        if ($M.Success) { $Facts["gl_$Key"] = $M.Groups[1].Value.Trim() }
    }
    # RustPy's own line naming what draws the window ("renderer: OpenGL ..." or "renderer: Direct3D 12 ...").
    $M = [regex]::Match($Text, '\] renderer: ([^\r\n]*)')
    if ($M.Success) { $Facts.renderer = $M.Groups[1].Value.Trim() }
    # Windows' start-up check: "OpenGL 2.0 is not available: the graphics driver offers OpenGL 1.1.0 (GDI Generic); ..."
    $M = [regex]::Match($Text, 'OpenGL 2\.0 is not available: ([^\r\n;]*)')
    if ($M.Success) { $Facts.opengl_check = $M.Groups[1].Value.Trim() }
    # The fallback: a restart after a failed OpenGL start, or on Windows the start-up check.
    $Facts.software_rendering_retry = [bool]([regex]::IsMatch($Text, 'restarting with (software rendering|Direct3D 12)|; drawing with Direct3D 12'))
    $Facts.no_opengl2 = [bool]([regex]::IsMatch($Text, 'requires opengl 2\.0|OpenGL 2\.0 is not available'))
    $Facts.panics = @([regex]::Matches($Text, '[^\r\n]*panicked at[^\r\n]*') | ForEach-Object { Clean-Text $_.Value })
    $Facts.errors = @([regex]::Matches($Text, '[^\r\n]*\bERROR\b[^\r\n]*') | Select-Object -First 20 | ForEach-Object { Clean-Text $_.Value })
    return $Facts
}

# ---------------------------------------------------------------------------------------------
# NVDA (portable, private configuration, speech logged at input/output level).
$NvdaDir = Join-Path $Work 'nvda'
$NvdaConfig = Join-Path $Work 'nvda-config'
$NvdaLog = Join-Path $Work 'nvda.log'
function Test-NvdaRunning {
    $Found = @()
    if ([RustPyNvdaQa.Native]::FindWindow('wxWindowClassNR', 'NVDA') -ne [IntPtr]::Zero) { $Found += 'NVDA window' }
    $Found += @(Get-Process -Name 'nvda', 'nvda_slave', 'nvda_noUIAccess', 'nvda_uiAccess' -ErrorAction SilentlyContinue | ForEach-Object { "$($_.ProcessName) ($($_.Id))" })
    return $Found
}
function Prepare-Nvda {
    $Installer = $NvdaInstaller
    if (-not $Installer) {
        $Installer = Join-Path $Work "nvda_$NvdaVersion.exe"
        $Done = $false
        foreach ($Url in $NvdaUrls) {
            try { Say "Downloading NVDA $NvdaVersion from $(([Uri]$Url).Host)..."; Download $Url $Installer; $Done = $true; break } catch { Say "  download failed: $_" }
        }
        if (-not $Done) { throw "could not download NVDA $NvdaVersion" }
    }
    $Hash = (Get-Sha256 $Installer)
    if ($Hash -ne $NvdaSha256) { throw "NVDA installer SHA-256 is $Hash, expected $NvdaSha256" }
    Say "NVDA $NvdaVersion installer SHA-256 verified."
    New-Item -ItemType Directory -Force -Path $NvdaConfig | Out-Null
    $Synth = if ($Audible) { 'auto' } else { 'silence' }
    $Ini = @(
        'schemaVersion = 25',
        '[general]',
        '	language = en',
        '	showWelcomeDialogAtStartup = False',
        '	playStartAndExitSounds = False',
        '	askToExit = False',
        '	loggingLevel = IO',
        '[speech]',
        "	synth = $Synth",
        '[braille]',
        '	display = noBraille',
        '[mouse]',
        '	enableMouseTracking = False',
        '[update]',
        '	autoCheck = False',
        '	startupNotification = False',
        '	allowUsageStats = False',
        '	askedAllowUsageStats = True'
    )
    [IO.File]::WriteAllText((Join-Path $NvdaConfig 'nvda.ini'), (($Ini -join "`r`n") + "`r`n"))
    Say "Creating a portable NVDA copy in the work folder (no installation)..."
    $CreateLog = Join-Path $Work 'nvda-create-portable.log'
    $P = Start-Process -FilePath $Installer -ArgumentList @('--create-portable-silent', "--portable-path=`"$NvdaDir`"", '-c', "`"$NvdaConfig`"", "--log-file=`"$CreateLog`"", '--no-sr-flag') -PassThru
    $Deadline = (Get-Date).AddMinutes(4)
    while (-not $P.HasExited -and (Get-Date) -lt $Deadline) { Start-Sleep -Milliseconds 500 }
    if (-not $P.HasExited) { Stop-Tree $P.Id; throw 'creating the portable NVDA copy timed out' }
    $Exe = Join-Path $NvdaDir 'nvda.exe'
    for ($I = 0; $I -lt 60 -and -not (Test-Path -LiteralPath $Exe); $I++) { Start-Sleep -Milliseconds 500 }
    if (-not (Test-Path -LiteralPath $Exe)) { throw "portable NVDA was not created (launcher exit $($P.ExitCode))" }
    # The launcher's helper process may still be finishing; give it a moment and make sure nothing of it runs.
    for ($I = 0; $I -lt 20 -and @(Test-NvdaRunning).Count; $I++) { Start-Sleep -Milliseconds 500 }
    return $Exe
}
function Start-Nvda([string]$Exe) {
    $Args2 = @('-c', "`"$NvdaConfig`"", "--log-file=`"$NvdaLog`"", '-l', '12', '-m', '--no-sr-flag', '--disable-addons', '--lang', 'en')
    $P = Start-Process -FilePath $Exe -ArgumentList $Args2 -PassThru
    $Deadline = (Get-Date).AddSeconds(60)
    while ((Get-Date) -lt $Deadline) {
        if ($P.HasExited) { break }
        if ((Test-Path -LiteralPath $NvdaLog) -and (Read-Shared $NvdaLog) -match 'NVDA initialized') { return $P }
        Start-Sleep -Milliseconds 500
    }
    return $P
}
function Read-Shared([string]$Path) {
    try {
        $Fs = [IO.File]::Open($Path, 'Open', 'Read', 'ReadWrite')
        try { $Sr = New-Object IO.StreamReader($Fs, [Text.Encoding]::UTF8); return $Sr.ReadToEnd() } finally { $Fs.Dispose() }
    } catch { return '' }
}
$script:NvdaOffset = 0
$script:NvdaClock = $null
# The foreground owners so far, as Resolve-Foreground expects them.
function Get-ForegroundChanges {
    $Ticks = [RustPyNvdaQa.ForegroundWatch]::Ticks(); $Owners = [RustPyNvdaQa.ForegroundWatch]::Pids()
    $Out = New-Object System.Collections.Generic.List[object]
    for ($I = 0; $I -lt [math]::Min($Ticks.Count, $Owners.Count); $I++) { $Out.Add([pscustomobject]@{ time = (New-Object DateTime ([long]$Ticks[$I])); pid = [int]$Owners[$I] }) }
    return ,$Out.ToArray()
}
# New "Speaking [...]" entries since the last call, each as one utterance string; only what NVDA
# said while RustPy or NVDA had the foreground, never another program's notification.
function Read-Speech {
    if (-not (Test-Path -LiteralPath $NvdaLog)) { return @() }
    $Out = @()
    try {
        $Fs = [IO.File]::Open($NvdaLog, 'Open', 'Read', 'ReadWrite')
        try {
            if ($Fs.Length -lt $script:NvdaOffset) { $script:NvdaOffset = 0 }
            [void]$Fs.Seek($script:NvdaOffset, 'Begin')
            $Sr = New-Object IO.StreamReader($Fs, [Text.Encoding]::UTF8)
            $Text = $Sr.ReadToEnd()
            # Only consume complete lines.
            $Cut = $Text.LastIndexOf("`n")
            if ($Cut -lt 0) { return @() }
            $Text = $Text.Substring(0, $Cut + 1)
            $script:NvdaOffset += [Text.Encoding]::UTF8.GetByteCount($Text)
        } finally { $Fs.Dispose() }
    } catch { return @() }
    $Timeline = Resolve-Foreground (Get-ForegroundChanges) $script:OurPids
    $Now = Get-Date
    foreach ($Line in ($Text -split "`r?`n")) {
        $H = [regex]::Match($Line, $NvdaHeader)
        if ($H.Success) {
            $script:NvdaClock = $Now.Date.Add((New-Object TimeSpan 0, ([int]$H.Groups[3].Value), ([int]$H.Groups[4].Value), ([int]$H.Groups[5].Value), ([int]$H.Groups[6].Value)))
            if (($script:NvdaClock - $Now).TotalHours -gt 12) { $script:NvdaClock = $script:NvdaClock.AddDays(-1) }
            continue
        }
        $Said = Convert-SpeechLine $Line
        if (-not $Said -or (Test-ForeignNotification $Said)) { continue }
        if (-not $script:NvdaClock -or -not (Test-OursAt $Timeline $script:NvdaClock)) { continue }
        $Out += $Said
    }
    return $Out
}
function Stop-Nvda([string]$Exe) {
    if (-not $script:NvdaProcess) { return }
    if (-not $script:NvdaProcess.HasExited) {
        # Our NVDA is the only one running (checked before it started), so -q quits exactly it.
        try { Start-Process -FilePath $Exe -ArgumentList @('-q') -Wait -WindowStyle Hidden | Out-Null } catch {}
        for ($I = 0; $I -lt 40 -and -not $script:NvdaProcess.HasExited; $I++) { Start-Sleep -Milliseconds 250 }
        if (-not $script:NvdaProcess.HasExited) { Stop-Tree $script:NvdaProcess.Id }
    }
    # NVDA's helper processes (nvda_slave, nvda_noUIAccess, ...): only the ones of our portable copy.
    foreach ($P in @(Get-Process -ErrorAction SilentlyContinue)) {
        try { if ($P.Path -and $P.Path.StartsWith($NvdaDir + '\', [StringComparison]::OrdinalIgnoreCase)) { Stop-Process -Id $P.Id -Force } } catch {}
    }
}
# Programs whose executable lies in the work folder (RustPy, NVDA, their helpers) and that still run.
function Stop-WorkProcesses {
    foreach ($P in @(Get-Process -ErrorAction SilentlyContinue)) {
        try { if ($P.Path -and $P.Path.StartsWith($Work + '\', [StringComparison]::OrdinalIgnoreCase)) { Stop-Process -Id $P.Id -Force } } catch {}
    }
}
# Processes that have a file of the work folder loaded (NVDA's helper library is loaded into
# other programs while NVDA runs).
function Get-WorkFolderUsers {
    $Users = @()
    foreach ($P in @(Get-Process -ErrorAction SilentlyContinue)) {
        try {
            foreach ($M in $P.Modules) {
                if ($M.FileName -and $M.FileName.StartsWith($Work + '\', [StringComparison]::OrdinalIgnoreCase)) { $Users += "$($P.ProcessName) ($(Split-Path -Leaf $M.FileName))"; break }
            }
        } catch {}
    }
    return @($Users | Sort-Object -Unique)
}
function Remove-WorkFolder {
    for ($Try = 0; $Try -lt 8 -and (Test-Path -LiteralPath $Work); $Try++) {
        if ($Try) {
            Stop-WorkProcesses
            [RustPyNvdaQa.Native]::NudgeAllWindows()
            Start-Sleep -Seconds 2
        }
        Remove-Item -LiteralPath $Work -Recurse -Force -ErrorAction SilentlyContinue
    }
    if (Test-Path -LiteralPath $Work) {
        $Users = @(Get-WorkFolderUsers)
        $Why = if ($Users.Count) { "these programs still have a file of it loaded: $($Users -join ', '); it can be deleted once they are closed or after signing out" } else { 'a file in it is still in use' }
        Write-Host "Could not remove the work folder $Work completely ($Why)."
    }
}

# ---------------------------------------------------------------------------------------------
# Keyboard route with NVDA: one stop per key sequence.
$script:IdeHwnd = [IntPtr]::Zero
$script:IdeRoot = 0
$script:Aborted = $null
function Ensure-Foreground {
    $Pids = Ide-Pids $script:IdeRoot
    for ($Try = 0; $Try -lt 30; $Try++) {
        if ($Pids -contains [RustPyNvdaQa.Native]::ForegroundPid()) { return $true }
        if ([RustPyNvdaQa.Native]::IsWindow($script:IdeHwnd)) {
            if ($Try -eq 15) { [RustPyNvdaQa.Native]::MinimizeRestore($script:IdeHwnd) }
            [void][RustPyNvdaQa.Native]::Activate($script:IdeHwnd)
        }
        Start-Sleep -Milliseconds 300
    }
    if ($env:GITHUB_ACTIONS -ne 'true' -and [Environment]::UserInteractive) {
        Write-Host ''
        Write-Host 'The RustPy window is not in front. Click once on the RustPy window title bar to continue (waiting 60 seconds)...'
        for ($I = 0; $I -lt 240; $I++) {
            if ($Pids -contains [RustPyNvdaQa.Native]::ForegroundPid()) { Start-Sleep -Milliseconds 500; return $true }
            Start-Sleep -Milliseconds 250
        }
    }
    return $false
}
# Sends keys/text, then polls NVDA's speech and the UI Automation focus until the expectations
# hold (at least $Settle, at most $Timeout seconds). Never types into another program's window.
function Stop-At {
    param([string]$Label, [string[]]$Keys = @(), [string]$Text = '', [string[]]$Expect = @(), [hashtable]$Focus = @{},
          [double]$Settle = 1.0, [double]$Timeout = 0, [switch]$Quiet, [switch]$Info, [string]$Shot = '',
          [switch]$SpeaksFocus)
    if ($script:Aborted) { return $null }
    if ($Timeout -le 0) { $Timeout = $script:StepTimeout }
    $Began = Get-Date
    $Sent = $null
    if ($script:IdeProcess.HasExited) { $script:Aborted = "RustPy exited before '$Label'"; Add-Check 'B' $script:Aborted 'fail'; return $null }
    foreach ($K in $Keys) {
        if ($K -like 'sleep:*') { Start-Sleep -Milliseconds ([int]([double]$K.Substring(6) * 1000)); continue }
        if (-not (Ensure-Foreground)) { $script:Aborted = "RustPy lost the keyboard focus before '$Label'; stopped sending keys"; Add-Check 'B' $script:Aborted 'fail'; return $null }
        if (-not $Sent) { $Sent = Get-Date }
        [RustPyNvdaQa.Native]::Chord($K)
        Start-Sleep -Milliseconds 250
    }
    if ($Text) {
        if (-not (Ensure-Foreground)) { $script:Aborted = "RustPy lost the keyboard focus before '$Label'; stopped typing"; Add-Check 'B' $script:Aborted 'fail'; return $null }
        if (-not $Sent) { $Sent = Get-Date }
        [RustPyNvdaQa.Native]::Text($Text)
    }
    $Start = Get-Date
    $Speech = @()
    $UseSpeech = [bool]$script:NvdaProcess
    while ($true) {
        Start-Sleep -Milliseconds 400
        $Speech += @(Read-Speech)
        $F = Focused-Element
        $OkSpeech = $true
        if ($UseSpeech) { foreach ($E in $Expect) { if (-not @($Speech | Where-Object { $_ -match $E }).Count) { $OkSpeech = $false } } }
        # The newly focused control's own name must have been spoken.
        if ($UseSpeech -and $SpeaksFocus) {
            if (-not $F -or -not "$($F.name)".Trim() -or -not @($Speech | Where-Object { $_ -match [regex]::Escape("$($F.name)".Trim()) }).Count) { $OkSpeech = $false }
        }
        $OkFocus = $true
        foreach ($K in $Focus.Keys) { if (-not $F -or "$($F[$K])" -notmatch $Focus[$K]) { $OkFocus = $false } }
        $Elapsed = ((Get-Date) - $Start).TotalSeconds
        if (($OkSpeech -and $OkFocus -and $Elapsed -ge $Settle) -or $Elapsed -ge $Timeout) { break }
    }
    Remember-Descendants $script:IdeRoot
    $Rec = [ordered]@{ stop = $Label; keys = $Keys; text = $Text; speech = @($Speech | ForEach-Object { Clean-Text $_ }); focus = $F
                       expect = $Expect; expect_focus = $Focus; pass = ($OkSpeech -and $OkFocus); speech_checked = $UseSpeech
                       began = $Began.ToString('o'); sent = $(if ($Sent) { $Sent.ToString('o') } else { '' }); ended = (Get-Date).ToString('o') }
    if ($Shot) { [void](Save-Shot $script:IdeHwnd $Shot) }
    $Stops.Add($Rec)
    if (-not $Quiet) {
        $FocusText = if ($F) { "[$($F.role)] '$($F.name)'" } else { 'none' }
        $Said = (@($Speech) | Select-Object -First 6) -join ' | '
        $Detail = "focus $FocusText; NVDA: $Said"
        if ($Info) { Add-Check 'B' "info: $Label" 'info' $Detail }
        else { Check 'B' $Rec.pass $Label $Detail }
    }
    return $Rec
}
# Presses a key until the UI Automation focus's $Field matches $Pattern (keyboard reachability).
function Seek-Focus([string]$Label, [string]$Pattern, [int]$Limit = 40, [string]$Key = 'Tab', [string]$Field = 'name') {
    for ($I = 1; $I -le $Limit; $I++) {
        $Rec = Stop-At -Label "${Label}: $Key #$I" -Keys @($Key) -Focus @{ $Field = $Pattern } -Settle 0.5 -Timeout $script:TabTimeout -Quiet
        if (-not $Rec) { return $null }
        if ($Rec.focus -and "$($Rec.focus[$Field])" -match $Pattern) { return $Rec }
    }
    return $null
}
function Stops-Since([int]$Index) { if ($Stops.Count -le $Index) { return @() }; return @($Stops.GetRange($Index, $Stops.Count - $Index)) }

# ---------------------------------------------------------------------------------------------
# Timing checks and the timings section of the summary.
function Check-Freezes([string]$Part, $Freezes) {
    $List = @($Freezes)
    $Detail = if ($List.Count) { "$($List.Count) freeze(s): " + (@($List | ForEach-Object { $_.text }) -join '; ') } else { 'no freeze warning' }
    Check $Part (-not $List.Count) 'no UI freeze in the RustPy log (the UI thread busy for 1 s or more)' $Detail
}
function Check-SpeechLatency($Entries, $Limit) {
    $Timeline = Resolve-Foreground (Get-ForegroundChanges) $script:OurPids
    $Summary2 = Get-LatencySummary (Measure-SpeechLatency $Stops $Entries $Timeline) $Limit
    $Timings.speech_latency = $Summary2
    $Name = "NVDA speaks within $($Limit.ms) ms of every key press it answers ($($Limit.reason))"
    if (-not $Summary2.stops) { Add-Check 'B' $Name 'warn' 'no key press followed by speech was found in the NVDA log'; return }
    $Overall = "worst $($Summary2.worst_ms) ms at '$($Summary2.worst_stop)', p95 $($Summary2.p95_ms) ms, median $($Summary2.p50_ms) ms over $($Summary2.stops) stops"
    if (@($Summary2.slow).Count) {
        Add-Check 'B' $Name 'warn' ("$(@($Summary2.slow).Count) slower: " + ((@($Summary2.slow) | Select-Object -First 6 | ForEach-Object { "'$($_.stop)' $($_.latency_ms) ms" }) -join '; ') + "; $Overall")
    } else { Add-Check 'B' $Name 'pass' $Overall }
}
function Say-Timings($T) {
    Say "== Timings =="
    foreach ($Part in @(@('A', $T.part_a), @('B', $T.part_b))) {
        $P = $Part[1]
        if (-not $P) { continue }
        $Window = if ($null -ne $P.window_ms) { "main window after $([math]::Round($P.window_ms / 1000.0, 1)) s" } else { 'no main window' }
        if ($null -ne $P.first_frame_ms) { $Window += " (first frame $([math]::Round($P.first_frame_ms / 1000.0, 1)) s after the process started)" }
        Say "Part $($Part[0]): $Window"
        if (@($P.freezes).Count) { foreach ($F in $P.freezes) { Say "  UI freeze: $($F.text)" } } else { Say '  UI freezes: none' }
        $I = $P.input_frames
        if ($I.windows) { Say "  frames with input: worst $($I.worst_ms) ms (at $($I.worst_at)), highest p95 $($I.p95_ms) ms, median p50 $($I.p50_ms) ms, $($I.frames) frames" }
        if (@($P.slowest_tasks).Count) { Say "  slowest background tasks: $((@($P.slowest_tasks) | ForEach-Object { "$($_.name) $($_.ms) ms" }) -join ', ')" }
    }
    $L = $T.speech_latency
    if ($L -and $L.stops) {
        Say "Key press to NVDA's speech (slowest key of each stop): median $($L.p50_ms) ms, p95 $($L.p95_ms) ms, worst $($L.worst_ms) ms over $($L.stops) stops (warning above $($L.limit_ms) ms: $($L.limit_reason))"
        foreach ($S in $L.slowest) { Say "  $($S.latency_ms) ms  $($S.stop) [$($S.key)]: $($S.speech)" }
    }
}

# =============================================================================================
$ExitCode = 0
$NvdaExe = $null
$script:NvdaDay = Get-Date
$Timings = [ordered]@{}
try {
    if (-not $SkipNvda) {
        $Running = @(Test-NvdaRunning)
        if ($Running.Count) {
            Add-Check 'setup' 'no NVDA is already running' 'fail' ("found: " + ($Running -join ', ') + '. This script starts its own private NVDA, and starting a second NVDA would close yours. Quit NVDA (NVDA+Q) and run the script again, or run it with -SkipNvda to do the checks without speech.')
            $ExitCode = 3
            throw 'refused: NVDA is already running'
        }
    }
    $Resolved = Resolve-RustPy
    $script:Exe = $Resolved.Exe
    $Results.rustpy = $Resolved.Source
    $Results.no_opengl2_mode = [bool]$NoOpenGl2
    $VersionText = ''
    try { $VersionText = (& $script:Exe --version 2>&1 | Out-String).Trim() } catch { $VersionText = "$_" }
    $Results.rustpy.version = (Clean-Text $VersionText)
    Say "RustPy under test: $VersionText ($(Format-BuildSource $Resolved.Source))"
    Say "Work folder: $(Clean-Text $Work)"
    Say ""

    # ------------------------------------------------------------------ Part A: GUI tour ----
    Say "== Part A: GUI acceptance (RustPy's input script) =="
    $Tour = @(
        'wait 4', 'mark startup', 'wait 1',
        'key A ctrl shift', 'wait 1.5', 'typefast Settings', 'wait 1.5', 'mark find-action', 'wait 1', 'key Escape', 'wait 1',
        'key S ctrl alt', 'wait 2.5', 'type Accessibility', 'wait 2', 'mark settings', 'wait 1', 'key Escape', 'wait 1',
        'key N ctrl shift', 'wait 1.5', 'typefast util.py', 'wait 2', 'mark go-to-file', 'wait 1', 'key Enter', 'wait 2', 'mark util-open', 'wait 1',
        'key W ctrl', 'wait 1.5',
        'key End ctrl', 'key Enter', 'type x = gre', 'wait 0.5', 'key Space ctrl', 'wait 2.5', 'mark completion', 'wait 1', 'key Escape', 'wait 0.5',
        'key F alt', 'wait 1.5', 'mark file-menu', 'wait 1', 'key Escape', 'wait 1',
        'key 1 alt', 'wait 1.5', 'mark project-tool-window', 'wait 1',
        'key 7 alt', 'wait 1.5', 'mark structure-tool-window', 'wait 1',
        'key F12 alt', 'wait 4', 'mark terminal', 'wait 1',
        'typefast exit', 'key Enter', 'wait 3', 'key Escape', 'wait 1', 'mark end'
    )
    New-Fixture (Join-Path $Work 'project-a')
    $ScriptPath = Join-Path $Work 'tour.txt'
    [IO.File]::WriteAllText($ScriptPath, ($Tour -join "`n") + "`n")
    Copy-Item -LiteralPath $ScriptPath -Destination (Join-Path $Bundle 'part-a-input-script.txt')
    $Trace = Join-Path $Work 'part-a-trace.jsonl'
    $FinalShot = Join-Path $Shots 'a-99-final-by-rustpy.png'
    $Proc = Start-Ide 'a' @('--input-script', $ScriptPath, '--screenshot', $FinalShot) @{
        RUSTPY_PERFORMANCE_TRACE = $Trace; RUSTPY_PERFORMANCE_TRACE_COUNT_ONLY = 'frame'
        RUSTPY_SMOKE_AWAIT_SCRIPT = '1'; RUSTPY_SMOKE_DELAY = '1'; RUSTPY_SMOKE_DEADLINE = '240'
    }
    $script:IdeProcess = $Proc
    $T0 = Get-Date
    $StartA = try { $Proc.StartTime } catch { $T0 }
    $Hwnd = Wait-Window $Proc 90
    $WindowMsA = if ($Hwnd -ne [IntPtr]::Zero) { [int]((Get-Date) - $StartA).TotalMilliseconds } else { $null }
    Check 'A' ($Hwnd -ne [IntPtr]::Zero) 'the RustPy main window appears' $(if ($Hwnd -ne [IntPtr]::Zero) { "after $([math]::Round($WindowMsA / 1000.0, 1)) s, title '$([RustPyNvdaQa.Native]::Title($Hwnd))', $([RustPyNvdaQa.Native]::GetDpiForWindow($Hwnd)) dpi" } else { "process exited: $($Proc.HasExited)" })
    $Marks = New-Object System.Collections.Generic.List[string]
    $MarkFocus = [ordered]@{}
    if ($Hwnd -ne [IntPtr]::Zero) {
        $Results.part_a_window = [ordered]@{ title = (Clean-Text ([RustPyNvdaQa.Native]::Title($Hwnd))); class = [RustPyNvdaQa.Native]::ClassOf($Hwnd); dpi = [RustPyNvdaQa.Native]::GetDpiForWindow($Hwnd) }
        $Offset = 0
        $Deadline = (Get-Date).AddSeconds(260)
        $LastPass = $false
        while (-not $LastPass) {
            $LastPass = $Proc.HasExited -or (Get-Date) -ge $Deadline
            Remember-Descendants $Proc.Id
            if (Test-Path -LiteralPath $Trace) {
                $Text = Read-Shared $Trace
                if ($Text.Length -gt $Offset) {
                    $New = $Text.Substring($Offset); $Cut = $New.LastIndexOf("`n")
                    if ($Cut -ge 0) {
                        $Offset += $Cut + 1
                        foreach ($Line in ($New.Substring(0, $Cut) -split "`n")) {
                            if ($Line -notmatch '"script_step"') { continue }
                            try { $Label = ($Line | ConvertFrom-Json).data.label } catch { continue }
                            $Marks.Add($Label)
                            $N = '{0:D2}' -f $Marks.Count
                            [void](Save-Shot $Hwnd "a-$N-$Label")
                            $MarkFocus[$Label] = Focused-Element
                            if ($Label -in @('startup', 'completion', 'settings')) { $Dump = Dump-Uia "a-$Label" (Ide-Pids $Proc.Id); $MarkFocus["$Label-nodes"] = $Dump.Count }
                        }
                    }
                }
            }
            Start-Sleep -Milliseconds 150
        }
        $Results.part_a_marks_focus = $MarkFocus
    }
    $ExitA = Get-Date
    if (-not $Proc.HasExited) {
        Add-Check 'A' 'RustPy exits by itself after the input script' 'fail' 'still running after 260 s; stopped'
        Stop-Tree $Proc.Id
    } else {
        Check 'A' ($Proc.ExitCode -eq 0) 'RustPy exits by itself after the input script with exit code 0' "exit code $($Proc.ExitCode) after $([int]((Get-Date) - $T0).TotalSeconds) s"
    }
    foreach ($M in @('startup', 'find-action', 'settings', 'go-to-file', 'util-open', 'completion', 'file-menu', 'project-tool-window', 'structure-tool-window', 'terminal', 'end')) {
        Check 'A' ($Marks -contains $M) "tour step reached: $M" $(if ($Marks -contains $M) { 'screenshot a-*-' + $M + '.png' } else { '' })
    }
    Check 'A' (Test-Path -LiteralPath $FinalShot) "RustPy's own final screenshot was written"
    Start-Sleep -Seconds 3
    $Left = @(Get-LiveDescendants)
    Check 'A' (-not $Left.Count) 'no RustPy child process is left after exit' "$(@($script:SeenDescendants.Values).Count) child process(es) seen during the run$(if ($Left.Count) { '; still running: ' + ($Left -join ', ') })"
    $Results.part_a_children = @($script:SeenDescendants.Values | ForEach-Object { $_.command })
    foreach ($Name in $Left) { if ($Name -match '\((\d+)\)$') { try { Stop-Process -Id ([int]$Matches[1]) -Force } catch {} } }
    $LogA = Copy-Log 'a'
    $FactsA = Log-Facts $LogA 'A'
    $Results.part_a_log = $FactsA
    Check 'A' (-not @($FactsA.panics).Count) 'no panic in the RustPy log' (@($FactsA.panics) -join ' | ')
    $TraceText = if (Test-Path -LiteralPath $Trace) { Read-Shared $Trace } else { '' }
    $StepsA = Get-TraceSteps $TraceText (($StartA.ToUniversalTime() - $UnixEpoch).TotalMilliseconds) (($ExitA.ToUniversalTime() - $UnixEpoch).TotalMilliseconds)
    $Timings.part_a = Get-PartTimings $LogA $StepsA.steps $WindowMsA
    $Timings.part_a.first_frame_ms = $StepsA.first_frame_ms
    Check-Freezes 'A' $Timings.part_a.freezes
    if ("$($FactsA.gl_renderer)" -match 'softpipe' -or "$($FactsA.renderer)" -match 'CPU, software') { $script:StepTimeout = 30; $script:TabTimeout = 6; Say "Slow software renderer: step timeouts raised." }
    if ($FactsA.opengl_check) { Say "OpenGL check: $($FactsA.opengl_check)" }
    elseif ($FactsA.gl_version) { Say "OpenGL: $($FactsA.gl_version) $($FactsA.gl_renderer) ($($FactsA.gl_vendor))" }
    Say "Renderer: $($FactsA.renderer)$(if ($FactsA.software_rendering_retry) { '; OpenGL could not draw and RustPy switched to its fallback renderer' })"
    Check 'A' ([bool]$FactsA.renderer) 'the RustPy log names the renderer that draws the window' "$($FactsA.renderer)"
    if ($NoOpenGl2) {
        Check 'A' ($FactsA.no_opengl2 -and $FactsA.software_rendering_retry) 'without an OpenGL 2.0 driver RustPy notices it and switches to its fallback renderer' "OpenGL 2.0 missing: $($FactsA.no_opengl2); switch logged: $($FactsA.software_rendering_retry)"
        Check 'A' ("$($FactsA.renderer)" -like 'Direct3D 12*') 'without an OpenGL 2.0 driver RustPy draws with Direct3D 12' "$($FactsA.renderer)"
    }
    if ($FactsA.no_opengl2) {
        Say "NOTE: this machine offers no OpenGL 2.0 driver ($(if ($FactsA.opengl_check) { $FactsA.opengl_check } else { "$($FactsA.gl_renderer) $($FactsA.gl_version)" })); RustPy drew with $(if ($FactsA.renderer) { $FactsA.renderer } else { 'no renderer' }) instead."
        Say "      A graphics driver with OpenGL 2.0 draws faster (a virtual machine or a remote desktop session may not have one)."
    }
    if (Test-Path -LiteralPath $Trace) {
        Write-Utf8 (Join-Path $Bundle 'part-a-trace-marks.jsonl') ((Get-Content -LiteralPath $Trace | Where-Object { $_ -match '"script_step"|"first_frame"|"startup' }) -join "`n")
    }
    Say ""

    # ------------------------------------------------------------- Part B: accessibility ----
    Say "== Part B: accessibility (UI Automation$(if (-not $SkipNvda) { ' and NVDA' })) =="
    $script:OurPids = @{}
    [RustPyNvdaQa.ForegroundWatch]::Start()
    if (-not $SkipNvda) {
        $NvdaExe = Prepare-Nvda
        $script:NvdaDay = Get-Date
        $script:NvdaProcess = Start-Nvda $NvdaExe
        try { $script:OurPids[[int]$script:NvdaProcess.Id] = $true } catch {}
        $NvdaReady = (-not $script:NvdaProcess.HasExited) -and ((Read-Shared $NvdaLog) -match 'NVDA initialized')
        $NvdaHead = Read-Shared $NvdaLog
        $Ver = [regex]::Match($NvdaHead, 'Starting NVDA version ([^\r\n]+)')
        $Results.nvda = [ordered]@{ version = $(if ($Ver.Success) { $Ver.Groups[1].Value.Trim() } else { $NvdaVersion }); installer_sha256 = $NvdaSha256; portable = $true; synth = $(if ($Audible) { 'auto' } else { 'silence' }) }
        Check 'B' $NvdaReady "private portable NVDA started (speech logged$(if (-not $Audible) { ', silent synthesizer' }))" "NVDA $($Results.nvda.version)"
        if (-not $NvdaReady) { $script:NvdaProcess = $null }
        [void](Read-Speech)
    } else {
        Add-Check 'B' 'NVDA speech checks (-SkipNvda)' 'skip'
    }

    New-Fixture (Join-Path $Work 'project')
    $Proc = Start-Ide 'b' @() @{}
    $script:IdeProcess = $Proc
    $script:IdeRoot = $Proc.Id
    $script:OurPids[[int]$Proc.Id] = $true
    $StartB = try { $Proc.StartTime } catch { Get-Date }
    $Hwnd = Wait-Window $Proc 90
    $script:IdeHwnd = $Hwnd
    $WindowMsB = if ($Hwnd -ne [IntPtr]::Zero) { [int]((Get-Date) - $StartB).TotalMilliseconds } else { $null }
    Check 'B' ($Hwnd -ne [IntPtr]::Zero) 'the RustPy main window appears' "after $(if ($null -ne $WindowMsB) { [math]::Round($WindowMsB / 1000.0, 1) }) s, title '$(Clean-Text ([RustPyNvdaQa.Native]::Title($Hwnd)))'"
    if ($Hwnd -eq [IntPtr]::Zero) { $Results.part_b_log = Log-Facts (Copy-Log 'b') 'B'; throw 'RustPy did not open a window' }
    # Let the first frames, indexing and the accessibility tree settle.
    Start-Sleep -Seconds 4
    $Fg = Ensure-Foreground
    Check 'B' $Fg 'the RustPy window can be brought to the foreground for keyboard input'
    if (-not $Fg) { $script:Aborted = 'RustPy window not in the foreground' }
    Start-Sleep -Seconds 2

    # When RustPy takes the focus by itself, NVDA reads the window title and the editor's
    # caret line; when the script brings it forward, NVDA adds "window" and the editor's
    # name ("Source editor: main.py grouping"). Either tells the user where they are.
    Stop-At -Label 'startup: NVDA announces the RustPy window and the focused editor' -Expect @('rustpy', 'source editor: main\.py|line context: def greet') -Settle 1 -Timeout 20 -Shot 'b-01-startup' | Out-Null
    $Main = Dump-Uia 'b-main-window' (Ide-Pids $Proc.Id)
    $Results.uia_main = [ordered]@{ nodes = $Main.Count; roles = $Main.Roles }
    Check 'B' ($Main.Count -gt 20) 'UI Automation exposes the main window tree' "$($Main.Count) elements; roles: $((($Main.Roles.Keys | Sort-Object) | ForEach-Object { "$_=$($Main.Roles[$_])" }) -join ', ')"
    foreach ($Want in @(
        @('menu bar', '\[MenuBar\]|\[Menu\]|''File'''),
        @('editor', 'source editor'),
        @('Project tool window', 'Project'),
        @('status bar', '\[StatusBar\]|status')
    )) {
        Check 'B' ($Main.Text -match $Want[1]) "UI Automation tree contains the $($Want[0])"
    }

    # Editor.
    Stop-At -Label 'Escape keeps the keyboard in the editor' -Keys @('Escape') -Focus @{ name = 'source editor: main\.py' } | Out-Null
    Stop-At -Label 'editor: Down reads the next line' -Keys @('ctrl+Home', 'Down') -Expect @('return') | Out-Null
    Stop-At -Label 'editor: Up reads the previous line' -Keys @('Up') -Expect @('def greet') | Out-Null
    Stop-At -Label 'editor: typed characters are echoed' -Keys @('ctrl+End', 'Return') -Text 'x = 1' -Expect @('^x$|\bx\b', '^1$|\b1\b') -Info | Out-Null
    Stop-At -Label 'editor: undo typing' -Keys @('ctrl+z', 'ctrl+z', 'ctrl+z') -Quiet | Out-Null

    # Project tree.
    $Row = Stop-At -Label 'Alt+1 focuses the Project tree (selected row spoken)' -Keys @('alt+1') -Focus @{ role = 'TreeItem' } -SpeaksFocus -Shot 'b-02-project-tree'
    $Next = Stop-At -Label 'Project tree: Down announces the next row' -Keys @('Down') -Focus @{ role = 'TreeItem' } -SpeaksFocus
    if ($Row -and $Next -and $Row.focus -and $Next.focus) { Check 'B' ("$($Row.focus.name)" -ne "$($Next.focus.name)") 'Project tree: Down moves to another row' "'$($Row.focus.name)' -> '$($Next.focus.name)'" }
    Stop-At -Label 'Project tree: Up announces the previous row' -Keys @('Up') -Focus @{ role = 'TreeItem'; name = [regex]::Escape("$($Row.focus.name)") } -SpeaksFocus | Out-Null
    Stop-At -Label 'Escape returns to the editor' -Keys @('Escape') -Focus @{ name = 'source editor' } -Quiet | Out-Null

    # Menu bar.
    Stop-At -Label 'Alt+F opens the File menu (menu spoken)' -Keys @('alt+f') -Expect @('file') -Settle 1.5 -Shot 'b-03-file-menu' | Out-Null
    $Menu = Dump-Uia 'b-file-menu' (Ide-Pids $Proc.Id)
    # RustPy's own menu bar (not the window's 'System Menu Bar'), the title a menu item with a menu
    # named after it, and items named by their label only (the shortcut is a separate property).
    # The title's expanded state and the items' shortcuts are in the AccessKit tree (and on AT-SPI),
    # but accesskit_windows 0.32 has no UIA ExpandCollapse pattern or AcceleratorKey property.
    $FileNode = [regex]::Match($Menu.Text, "\[[A-Za-z]+\] 'File'[^\r\n]*").Value
    $MenuRoles = ($Menu.Text -match "\[MenuBar\] '(?!System)") -and ($FileNode -match "^\[MenuItem\] 'File'") -and
        ($Menu.Text -match "\[Menu\] 'File'") -and ($Menu.Text -match "\[MenuItem\] 'Open File") -and
        ($Menu.Text -match "\[MenuItem\] 'Exit'") -and ($Menu.Text -notmatch "\[MenuItem\] '[^'\r\n]*(Ctrl\+|Alt\+|Shift\+)")
    Check 'B' $MenuRoles 'the menu bar and the open File menu are exposed as menu bar / menu / menu items' "title: $FileNode"
    $Item = Stop-At -Label 'File menu: Down moves to the first menu item' -Keys @('Down') -Focus @{ role = 'MenuItem'; name = '^Open File' } -Settle 1 -Timeout 6 -Quiet
    $InMenu = $Item -and $Item.focus -and "$($Item.focus.role)" -eq 'MenuItem' -and "$($Item.focus.name)" -match '^Open File'
    $Said = if ($Item) { (@($Item.speech) | Select-Object -First 3) -join ' | ' } else { '' }
    $Where = if ($Item -and $Item.focus) { "[$($Item.focus.role)] '$($Item.focus.name)'" } else { 'none' }
    if ($InMenu -and $script:NvdaProcess) { $InMenu = @($Item.speech | Where-Object { $_ -match 'open file' }).Count -gt 0 }
    Check 'B' $InMenu 'File menu: Down moves into the open menu' "focus $Where; NVDA: $Said"
    Stop-At -Label 'Escape closes the File menu' -Keys @('Escape', 'sleep:0.3', 'Escape') -Focus @{ name = 'source editor' } -Quiet | Out-Null

    # Find Action.
    Stop-At -Label 'Ctrl+Shift+A opens Find Action (search field spoken)' -Keys @('ctrl+shift+a') -Expect @('action|search|edit') -Focus @{ role = 'Edit' } -Settle 1.5 -Shot 'b-04-find-action' | Out-Null
    Stop-At -Label 'Find Action: typing filters the list' -Text 'Settings' -Settle 1.5 -Quiet | Out-Null
    [void](Dump-Uia 'b-find-action' (Ide-Pids $Proc.Id))
    Stop-At -Label 'Find Action: Down announces a result' -Keys @('Down') -Expect @('settings') -Info | Out-Null
    Stop-At -Label 'Escape closes Find Action' -Keys @('Escape') -Focus @{ name = 'source editor' } | Out-Null

    # Settings dialog: search field, page tree, check box, combo box, button, notification.
    Stop-At -Label 'Ctrl+Alt+S opens Settings (dialog and search field spoken)' -Keys @('ctrl+alt+s') -Expect @('settings', 'search settings|edit') -Focus @{ role = 'Edit' } -Settle 1.5 -Shot 'b-05-settings' | Out-Null
    Stop-At -Label 'Settings: filter pages for Accessibility' -Text 'Accessibility' -Settle 2 -Quiet | Out-Null
    $Page = Seek-Focus 'seek the Accessibility page' '^accessibility' 20
    Check 'B' ($null -ne $Page) 'Tab reaches the Accessibility page entry' $(if ($Page) { "NVDA: $((@($Page.speech) | Select-Object -First 4) -join ' | ')" })
    if ($Page) { Stop-At -Label 'Space selects the Accessibility page' -Keys @('space') -Settle 1.5 -Shot 'b-06-settings-accessibility' -Quiet | Out-Null }
    $Before = $Stops.Count
    $Button = Seek-Focus 'seek the Test notification announcement button' 'test notification announcement' 60
    $Visited = Stops-Since $Before
    $SettingsDump = Dump-Uia 'b-settings-accessibility' (Ide-Pids $Proc.Id)
    # The resize handle between the page list and the page is a named splitter, not an empty custom element.
    $SplitterLine = "$(@($SettingsDump.Text -split "`n" | Where-Object { $_ -match 'Settings page list width' }) | Select-Object -First 1)".Trim()
    Check 'B' ([bool]$SplitterLine) 'Settings: the page list divider is a named splitter' $SplitterLine
    Check 'B' ($null -ne $Button) "Tab reaches 'Test notification announcement'" $(if ($Button) { "NVDA: $((@($Button.speech) | Select-Object -First 4) -join ' | ')" })
    if ($Button -and $script:NvdaProcess) {
        Check 'B' (@($Button.speech | Where-Object { $_ -match 'test notification announcement.*button|button.*test notification announcement' }).Count -gt 0) "the button is spoken with its name and role ('... button')" ((@($Button.speech) | Select-Object -First 4) -join ' | ')
    }
    # Every control visited on the way, by role: the spoken text must carry the name, the role and the state.
    foreach ($Kind in @(
        @{ role = 'CheckBox'; say = 'check ?box'; state = 'checked|not checked'; what = 'check box' },
        @{ role = 'ComboBox'; say = 'combo ?box'; state = ''; what = 'combo box' },
        @{ role = 'Slider'; say = 'slider'; state = '\d'; what = 'slider' }
    )) {
        $Hit = @($Visited | Where-Object { $_.focus -and $_.focus.role -eq $Kind.role }) | Select-Object -First 1
        if (-not $Hit) { Add-Check 'B' "Settings: a $($Kind.what) on the Tab route" 'info' 'none reached before the button'; continue }
        $Name = "$($Hit.focus.name)"
        Check 'B' ([bool]$Name.Trim()) "Settings: the first $($Kind.what) on the Tab route has a UI Automation name" "'$Name'$(if ($Hit.focus.Contains('toggle')) { ', toggle ' + $Hit.focus.toggle })"
        if ($script:NvdaProcess) {
            $Said = @($Hit.speech) -join ' | '
            $Ok = ($Name -and $Said -match [regex]::Escape($Name.Split(':')[0].Trim())) -and ($Said -match $Kind.say) -and (-not $Kind.state -or $Said -match $Kind.state)
            Check 'B' $Ok "Settings: NVDA speaks the $($Kind.what)'s name, role$(if ($Kind.state) { ' and state' })" $Said
        }
    }
    if ($Button) {
        Stop-At -Label "Space on 'Test notification announcement' is announced (live region)" -Keys @('space') -Expect @('accessibility notification test') -Settle 1.5 -Timeout 15 -Shot 'b-07-notification' | Out-Null
    }
    # Settings is modal: Shift+Tab never leaves it.
    $Before = $Stops.Count
    $Search = Seek-Focus 'Shift+Tab back to the search field' '^Edit$' 120 'shift+Tab' 'role'
    $LeftDialog = @(Stops-Since $Before | Where-Object { $_.focus -and "$($_.focus.name)" -match 'source editor' })
    Check 'B' (($null -ne $Search) -and -not $LeftDialog.Count) 'Shift+Tab stays inside Settings and reaches its search field' $(if ($LeftDialog.Count) { "left the dialog at $($LeftDialog.Count) stop(s)" })
    if ($Search -and $script:NvdaProcess) {
        Check 'B' (@($Search.speech | Where-Object { $_ -match 'edit' }).Count -gt 0) "Settings: NVDA speaks the search field as an edit field" ((@($Search.speech) | Select-Object -First 4) -join ' | ')
    }
    Stop-At -Label 'Escape closes Settings (back to the editor)' -Keys @('Escape') -Expect @('source editor') -Focus @{ name = 'source editor' } | Out-Null

    # Go to Line: a small modal dialog.
    Stop-At -Label 'Ctrl+G opens Go to Line (field spoken)' -Keys @('ctrl+g') -Expect @('line|edit') -Focus @{ role = 'Edit' } -Shot 'b-08-go-to-line' | Out-Null
    [void](Dump-Uia 'b-go-to-line' (Ide-Pids $Proc.Id))
    Stop-At -Label 'Escape closes Go to Line' -Keys @('Escape') -Expect @('source editor') -Focus @{ name = 'source editor' } | Out-Null

    # Unnamed controls across all dumps: an unnamed control (button, edit, check box...) fails;
    # an unnamed focusable container (custom, pane, group) is reported as a warning.
    $Distinct = @{}
    foreach ($U in $Unnamed) { $Distinct["$($U.role)|$($U.rect)|$($U.path)"] = $U }
    $Results.unnamed_controls = @($Distinct.Values)
    $Controls = @($Distinct.Values | Where-Object { $Interactive -contains $_.role })
    $Containers = @($Distinct.Values | Where-Object { $Interactive -notcontains $_.role })
    $Describe = { param($List) (@($List) | Select-Object -First 8 | ForEach-Object { "[$($_.role)] @$($_.rect) in $($_.dump)$(if ($_.value) { ", value '" + $_.value + "'" })" }) -join '; ' }
    Check 'B' (-not $Controls.Count) 'no unnamed control (button, edit, check box, ...) in the UI Automation dumps' "$($Controls.Count) found$(if ($Controls.Count) { ': ' + (& $Describe $Controls) })"
    if ($Containers.Count) { Add-Check 'B' 'no unnamed focusable container in the UI Automation dumps' 'warn' "$($Containers.Count) found: $(& $Describe $Containers)" }
    else { Add-Check 'B' 'no unnamed focusable container in the UI Automation dumps' 'pass' }

    # Terminal, then close the window as a user does (WM_CLOSE): RustPy asks before it ends the
    # running shell; the dialog must be spoken and keyboard-operable, and the IDE must exit with
    # code 0 leaving no child process.
    Stop-At -Label 'Alt+F12 opens the terminal (spoken)' -Keys @('alt+F12') -Expect @('terminal') -Settle 3 -Timeout 15 -Shot 'b-09-terminal' | Out-Null
    Remember-Descendants $Proc.Id
    $Closed = Get-Date
    [void][RustPyNvdaQa.Native]::PostMessage($Hwnd, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero)
    for ($I = 0; $I -lt 12 -and -not $Proc.HasExited; $I++) { Start-Sleep -Milliseconds 250 }
    if (-not $Proc.HasExited) {
        # The question is a dialog: NVDA names it and reads its message (the running process and
        # the question) before the default button, not just "Terminate and Exit button".
        $Ask = Stop-At -Label 'closing with a running terminal asks first (dialog and default button spoken)' -Expect @('exit rustpy', 'dialog', 'still running.{0,80}terminate and exit', 'terminate and exit\W+button') -Focus @{ name = 'terminate and exit' } -Settle 1 -Timeout 10 -Shot 'b-10-exit-dialog'
        $ExitDump = Dump-Uia 'b-exit-dialog' (Ide-Pids $Proc.Id)
        Check 'B' ("$($ExitDump.Text)" -match "\[Window\] 'Exit RustPy'") 'the exit question is a dialog in UI Automation' $(if ("$($ExitDump.Text)" -notmatch "\[Window\] 'Exit RustPy'") { "no Window (dialog) element named 'Exit RustPy' in uia-b-exit-dialog.txt" })
        if ($Ask -and $Ask.focus -and "$($Ask.focus.name)" -match 'terminate and exit') { Stop-At -Label 'Space on Terminate and Exit' -Keys @('space') -Settle 0.5 -Timeout 2 -Quiet | Out-Null }
        else { [void][RustPyNvdaQa.Native]::PostMessage($Hwnd, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) }
    }
    for ($I = 0; $I -lt 120 -and -not $Proc.HasExited; $I++) { Start-Sleep -Milliseconds 250 }
    if ($Proc.HasExited) {
        Check 'B' ($Proc.ExitCode -eq 0) 'closing the window exits RustPy with code 0' "exit code $($Proc.ExitCode) after $([math]::Round(((Get-Date) - $Closed).TotalSeconds, 1)) s"
    } else {
        Add-Check 'B' 'closing the window exits RustPy' 'fail' 'still running 30 s after WM_CLOSE; stopped'
        [void](Save-Shot $Hwnd 'b-99-close-timeout')
        Stop-Tree $Proc.Id
    }
    Start-Sleep -Seconds 3
    $Left = @(Get-LiveDescendants)
    Check 'B' (-not $Left.Count) 'no RustPy child process is left after closing' $(if ($Left.Count) { 'still running: ' + ($Left -join ', ') })
    foreach ($Name in $Left) { if ($Name -match '\((\d+)\)$') { try { Stop-Process -Id ([int]$Matches[1]) -Force } catch {} } }
    $Results.part_b_children = @($script:SeenDescendants.Values | ForEach-Object { $_.command })
    $LogB = Copy-Log 'b'
    $Results.part_b_log = Log-Facts $LogB 'B'
    Check 'B' (-not @($Results.part_b_log.panics).Count) 'no panic in the RustPy log' (@($Results.part_b_log.panics) -join ' | ')
    $Timings.part_b = Get-PartTimings $LogB (Get-StopSteps $Stops) $WindowMsB
    Check-Freezes 'B' $Timings.part_b.freezes
    if ($script:NvdaProcess) {
        $Renderer = "$($FactsA.renderer) $($FactsA.gl_renderer) $($Results.part_b_log.renderer)"
        Check-SpeechLatency (Get-NvdaEntries (Read-Shared $NvdaLog) $script:NvdaDay) (Get-SpeechLatencyLimit $Renderer $SpeechLatencyWarnMs)
    }
} catch {
    if ($ExitCode -ne 3) {
        Add-Check 'setup' 'the run completed' 'fail' "$_ $($_.InvocationInfo.PositionMessage)"
        if (-not $Checks.Count -or $ExitCode -eq 0) { $ExitCode = 2 }
    }
} finally {
    if ($script:IdeProcess -and -not $script:IdeProcess.HasExited) { Stop-Tree $script:IdeProcess.Id }
    if ($NvdaExe) { Stop-Nvda $NvdaExe }
    if (Test-Path -LiteralPath $NvdaLog) {
        $Filtered = Format-NvdaLog (Get-NvdaEntries (Read-Shared $NvdaLog) $script:NvdaDay) (Resolve-Foreground (Get-ForegroundChanges) $script:OurPids)
        Write-Utf8 (Join-Path $Bundle 'nvda.log') $Filtered.text
        $Results.nvda_log_filter = [ordered]@{ entries_removed_other_programs = $Filtered.removed; notifications_removed = $Filtered.notifications }
    }
    [RustPyNvdaQa.ForegroundWatch]::Stop()
    $CreateLog = Join-Path $Work 'nvda-create-portable.log'
    if (Test-Path -LiteralPath $CreateLog) { Write-Utf8 (Join-Path $Bundle 'nvda-create-portable.log') (Read-Shared $CreateLog) }
    $Results.machine.screen_reader_flag_after = [RustPyNvdaQa.Native]::ScreenReaderFlag()
    $Results.finished = (Get-Date).ToString('s')
    $Results.checks = $Checks
    $Results.stops = $Stops
    $Counts = @{ pass = 0; fail = 0; skip = 0; info = 0; warn = 0 }
    foreach ($C in $Checks) { $Counts[$C.status]++ }
    $Results.totals = $Counts
    $Results.result = if ($script:Fails) { 'fail' } else { 'pass' }
    $Results.timings = $Timings
    if ($script:ShotsSkipped.Count) { $Results.screenshots_skipped = @($script:ShotsSkipped) }
    Write-Utf8 (Join-Path $Bundle 'results.json') ($Results | ConvertTo-Json -Depth 8)
    Say ""
    Say-Timings $Timings
    if ($script:ShotsSkipped.Count) { Say "NOTE: $($script:ShotsSkipped.Count) screenshot(s) not taken because another window was in front: $(@($script:ShotsSkipped) -join ', ')" }
    Say ("RESULT: " + $(if ($script:Fails) { "$($script:Fails) check(s) FAILED" } else { 'all checks passed' }) + " ($($Counts.pass) passed, $($Counts.warn) warnings, $($Counts.skip) skipped, $($Counts.info) informational)")
    Write-Utf8 (Join-Path $Bundle 'summary.txt') ($Summary -join "`r`n")
    $Zip = "$Bundle.zip"
    try {
        if (Test-Path -LiteralPath $Zip) { Remove-Item -LiteralPath $Zip -Force }
        # Entry names with forward slashes (CreateFromDirectory on .NET Framework writes backslashes).
        $Archive = [IO.Compression.ZipFile]::Open($Zip, 'Create')
        try {
            foreach ($F in Get-ChildItem -LiteralPath $Bundle -Recurse -File) {
                $Entry = $F.FullName.Substring($Bundle.Length + 1).Replace('\', '/')
                [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($Archive, $F.FullName, $Entry)
            }
        } finally { $Archive.Dispose() }
        Write-Host ""
        Write-Host "Send back this file: $Zip"
    } catch { Write-Host "Could not create the zip ($_); send the folder $Bundle instead." }
    Start-Sleep -Seconds 1
    if ($KeepNvda -and (Test-Path -LiteralPath $NvdaDir)) {
        $Kept = Join-Path $OutputDir "rustpy-nvda-portable-$NvdaVersion"
        try { Move-Item -LiteralPath $NvdaDir -Destination $Kept -Force; Write-Host "Portable NVDA kept in $Kept" } catch { Write-Host "Portable NVDA kept in $NvdaDir" ; $Work = $null }
    }
    if ($Work -and (Test-Path -LiteralPath $Work)) { Remove-WorkFolder }
}
if ($ExitCode -eq 0 -and $script:Fails) { $ExitCode = 1 }
exit $ExitCode
