# Mide un programa de grabación durante un intervalo. Usar la misma escena y configuración en cada pasada.
# Ejemplo: .\medir-grabador.ps1 -Nombre Cut -Patron '^Cut$'
param(
  [Parameter(Mandatory)][string]$Nombre,
  [Parameter(Mandatory)][string]$Patron,   # expresión regular con los nombres de proceso
  [int]$Segundos = 120,
  [string]$Salida = (Join-Path $PSScriptRoot 'mediciones.csv')
)
$nucleos = [Environment]::ProcessorCount
function Procesos { @(Get-Process | Where-Object ProcessName -match $Patron) }
if (-not (Procesos)) { throw "No hay procesos que coincidan con $Patron." }

$previo = @{}; Procesos | ForEach-Object { $previo[$_.Id] = $_.TotalProcessorTime.TotalSeconds }
$reloj = [Diagnostics.Stopwatch]::StartNew(); $antes = 0.0
$muestras = while ($reloj.Elapsed.TotalSeconds -lt $Segundos) {
  Start-Sleep -Seconds 2
  $p = Procesos; $ahora = $reloj.Elapsed.TotalSeconds
  $cpu = 0.0
  foreach ($x in $p) {
    $t = $x.TotalProcessorTime.TotalSeconds
    if ($previo.ContainsKey($x.Id)) { $cpu += $t - $previo[$x.Id] }
    $previo[$x.Id] = $t
  }
  $ids = @($p.Id)
  $ram = (Get-CimInstance Win32_PerfFormattedData_PerfProc_Process | Where-Object { $ids -contains $_.IDProcess } | Measure-Object WorkingSetPrivate -Sum).Sum
  $motores = Get-CimInstance Win32_PerfFormattedData_GPUPerformanceCounters_GPUEngine |
    Where-Object { $_.Name -match '^pid_(\d+)_' -and $ids -contains [int]$Matches[1] }
  $vram = (Get-CimInstance Win32_PerfFormattedData_GPUPerformanceCounters_GPUProcessMemory |
    Where-Object { $_.Name -match '^pid_(\d+)_' -and $ids -contains [int]$Matches[1] } | Measure-Object DedicatedUsage -Sum).Sum
  $nv = (nvidia-smi --query-gpu=utilization.gpu,utilization.encoder --format=csv,noheader,nounits) -split ','
  [pscustomobject]@{
    cpu  = 100 * $cpu / (($ahora - $antes) * $nucleos)
    ram  = $ram / 1MB
    g3d  = [double]($motores | Where-Object Name -match 'engtype_3D' | Measure-Object UtilizationPercentage -Sum).Sum
    enc  = [double]($motores | Where-Object Name -match 'engtype_VideoEncode' | Measure-Object UtilizationPercentage -Sum).Sum
    vram = $vram / 1MB
    gpuTotal = [double]$nv[0]; encTotal = [double]$nv[1]
  }
  $antes = $ahora
}

function M($campo, [switch]$Pico) {
  $m = $muestras | Measure-Object $campo -Average -Maximum
  [math]::Round($(if ($Pico) { $m.Maximum } else { $m.Average }), 1)
}
$fila = [pscustomobject]@{
  fecha = Get-Date -Format 'yyyy-MM-dd HH:mm'; programa = $Nombre; segundos = $Segundos; muestras = $muestras.Count
  procesos = (Procesos).Count
  cpu_prom = M cpu; cpu_pico = M cpu -Pico
  ram_privada_mb = M ram; ram_pico_mb = M ram -Pico
  gpu3d_proc = M g3d; encoder_proc = M enc; vram_mb = M vram
  gpu_total = M gpuTotal; encoder_total = M encTotal
}
$fila | Export-Csv -Path $Salida -Append -NoTypeInformation
$fila | Format-List
