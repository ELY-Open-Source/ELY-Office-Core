# Renders the shows of decks to MP4 with Microsoft PowerPoint. Run it only through the Office lock.
param(
    [Parameter(Mandatory)][string]$Out,
    [Parameter(Mandatory)][string[]]$Decks,
    [int]$Height = 540,
    [int]$Fps = 30,
    [int]$SlideSeconds = 1,
    [int]$Limit = 240
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 3
$folder = (New-Item -ItemType Directory -Force $Out).FullName
$failed = 0
$app = New-Object -ComObject PowerPoint.Application
try {
    $app.AutomationSecurity = 3
    $app.DisplayAlerts = 1
    foreach ($deck in $Decks) {
        $path = (Resolve-Path -LiteralPath $deck).Path
        $target = Join-Path $folder ([IO.Path]::GetFileNameWithoutExtension($path) + '.mp4')
        if (Test-Path -LiteralPath $target) { throw "$target exists" }
        $presentation = $app.Presentations.Open2007($path, -1, 0, 0, 0)
        try {
            $presentation.CreateVideo($target, $true, $SlideSeconds, $Height, $Fps, 100)
            $clock = [Diagnostics.Stopwatch]::StartNew()
            # 1 in progress, 2 queued, 3 done, 4 failed.
            while ($presentation.CreateVideoStatus -in 1, 2 -and $clock.Elapsed.TotalSeconds -lt $Limit) {
                Start-Sleep -Milliseconds 500
            }
            $state = $presentation.CreateVideoStatus
            if ($state -ne 3) { $failed++ }
            Write-Output ('{0} status {1} {2:n1}s' -f $target, $state, $clock.Elapsed.TotalSeconds)
        } finally {
            $presentation.Close()
            [void][Runtime.InteropServices.Marshal]::ReleaseComObject($presentation)
        }
    }
} finally {
    $app.Quit()
    [void][Runtime.InteropServices.Marshal]::ReleaseComObject($app)
    [GC]::Collect()
    [GC]::WaitForPendingFinalizers()
}
exit $(if ($failed) { 1 } else { 0 })
