param(
    [Parameter(Mandatory=$true)][int]$MainProcessId,
    [ValidateRange(2,60)][int]$Seconds = 10,
    [string]$OutputPath
)
$ErrorActionPreference = 'Stop'
# Read-only sampler. Launch/close DeskWeave separately; no Explorer or registry changes here.
$processRows = Get-CimInstance Win32_Process -Filter "name = 'DeskWeave.exe'"
$ids = @($MainProcessId) + @($processRows | Where-Object { $_.ParentProcessId -eq $MainProcessId -and $_.CommandLine -match '--guard' } | ForEach-Object { [int]$_.ProcessId })
$before = @{}
foreach ($id in $ids) { $p = Get-Process -Id $id; $before[$id] = $p.TotalProcessorTime.TotalSeconds }
$watch = [System.Diagnostics.Stopwatch]::StartNew()
Start-Sleep -Seconds $Seconds
$elapsed = $watch.Elapsed.TotalSeconds
$logical = [Environment]::ProcessorCount
$measurements = foreach ($id in $ids) {
    $p = Get-Process -Id $id
    $cpu = $p.TotalProcessorTime.TotalSeconds - $before[$id]
    $gpu = @()
    try {
        $gpu = @(Get-CimInstance Win32_PerfFormattedData_GPUPerformanceCounters_GPUProcessMemory -ErrorAction Stop | Where-Object Name -Like "pid_${id}_*" | Select-Object Name,LocalUsage,NonLocalUsage,TotalCommitted)
    } catch { $gpu = @(@{status='unavailable';reason=$_.Exception.Message}) }
    [ordered]@{
        role = $(if ($id -eq $MainProcessId) { 'main' } else { 'guard' })
        process_id = $id
        working_set_bytes = $p.WorkingSet64
        private_bytes = $p.PrivateMemorySize64
        handle_count = $p.HandleCount
        cpu_seconds_delta = $cpu
        cpu_percent_machine = [Math]::Round($cpu / $elapsed / $logical * 100,4)
        cpu_percent_one_core = [Math]::Round($cpu / $elapsed * 100,4)
        gpu = $gpu
    }
}
$result = [ordered]@{ captured_at=(Get-Date).ToString('o'); seconds=$elapsed; logical_processors=$logical; processes=@($measurements) }
$json = $result | ConvertTo-Json -Depth 7
if ($OutputPath) { $json | Set-Content -LiteralPath $OutputPath -Encoding utf8 }
$json
