<#
.SYNOPSIS
Read-only DWM and NxTools GPU samples for the current interactive desktop.
.DESCRIPTION
Run once per condition, keeping display configuration and other GPU work constant.
Set the gesture options manually. For post-release, perform gestures first, then
release the button and leave the pointer still. A high DWM sample alone cannot
attribute work to one application. Compare the disabled and visuals-off controls.
No process, window or setting is changed. No sample file is created.
.EXAMPLE
.\tests\performance\mouse-gestures-idle-gpu.ps1 -Phase PostRelease -Seconds 60 -AssertIdle
#>
[CmdletBinding()]
param(
    [ValidateSet('Disabled','EnabledIdle','Gesturing','PostRelease','Paused','VisualsOff')]
    [string]$Phase = 'PostRelease',
    [ValidateRange(5, 3600)][int]$Seconds = 30,
    [int]$DesktopProcessId = 0,
    [switch]$AssertIdle
)
$ErrorActionPreference = 'Stop'
$currentSession = (Get-Process -Id $PID).SessionId
$compositor = @(Get-Process -Name dwm | Where-Object SessionId -eq $currentSession)
$desktop = @(Get-Process -Name NxTools | Where-Object {
    $_.SessionId -eq $currentSession -and (!$DesktopProcessId -or $_.Id -eq $DesktopProcessId)
})
if ($compositor.Count -ne 1 -or $desktop.Count -ne 1) {
    throw 'Select exactly one running NxTools desktop with -DesktopProcessId in the active DWM session.'
}
if ($AssertIdle -and $Phase -eq 'Gesturing') { throw 'Idle assertion requires a stationary phase.' }
$os = Get-CimInstance Win32_OperatingSystem -Property Caption,BuildNumber
$filter = "Name LIKE 'pid_$($compositor[0].Id)_%' OR Name LIKE 'pid_$($desktop[0].Id)_%'"
function Get-PeakEngineUsage($Counters, [int]$ProcessId) {
    $prefix = "pid_${ProcessId}_"
    $peak = $Counters | Where-Object { $_.Name.StartsWith($prefix) -and $null -ne $_.UtilizationPercentage } |
        Measure-Object -Property UtilizationPercentage -Maximum
    if ($peak.Count -gt 0) { return [double]$peak.Maximum }
}
if ($Phase -eq 'PostRelease') { Start-Sleep -Seconds 3 }
$consecutive = 0
$longest = 0
$clock = [Diagnostics.Stopwatch]::StartNew()
$measurements = for ($index = 0; $index -lt $Seconds; $index++) {
    $delay = 1000 * $index - $clock.ElapsedMilliseconds
    if ($delay -gt 0) { Start-Sleep -Milliseconds $delay }
    $engines = @(Get-CimInstance Win32_PerfFormattedData_GPUPerformanceCounters_GPUEngine `
        -Filter $filter -Property Name,UtilizationPercentage)
    $dwmPeak = Get-PeakEngineUsage $engines $compositor[0].Id
    $appPeak = Get-PeakEngineUsage $engines $desktop[0].Id
    if ($null -eq $dwmPeak) { throw 'No DWM GPU counters available; idle behavior is unverified.' }
    if ($dwmPeak -ge 95) { $consecutive++ } else { $consecutive = 0 }
    $longest = [Math]::Max($longest, $consecutive)
    [pscustomobject]@{ Dwm = $dwmPeak; Desktop = $appPeak }
}
if ($compositor[0].HasExited -or $desktop[0].HasExited) {
    throw 'Desktop or DWM restarted during sampling. Repeat this phase.'
}
$dwmStats = $measurements | Measure-Object -Property Dwm -Average -Maximum
$available = @($measurements | Where-Object { $null -ne $_.Desktop })
[pscustomobject]@{
    System = $os.Caption
    Build = $os.BuildNumber
    Phase = $Phase
    Samples = $measurements.Count
    ElapsedSeconds = [Math]::Round($clock.Elapsed.TotalSeconds, 1)
    DwmMeanPercent = [Math]::Round($dwmStats.Average, 1)
    DwmPeakPercent = $dwmStats.Maximum
    DwmLongestRunAt95Percent = $longest
    DesktopSamples = $available.Count
    DesktopPeakPercent = if ($available.Count) { ($available | Measure-Object Desktop -Maximum).Maximum } else { $null }
}
if ($AssertIdle -and $longest -ge 5) {
    throw "Sustained DWM saturation: $longest consecutive samples at or above 95% during $Phase."
}
