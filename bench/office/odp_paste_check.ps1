param([Parameter(Mandatory)][string]$Dir)
# Lists the series of every chart in the ODP files of a folder as PowerPoint reads them, and compares them with wanted.txt.
$ErrorActionPreference = 'Stop'
$wanted = @{}; Get-Content "$Dir\wanted.txt" -Encoding utf8 | ForEach-Object { $name, $rest = $_ -split "`t", 2; $wanted[$name] += @($rest) }
$app = New-Object -ComObject PowerPoint.Application
try {
  $app.DisplayAlerts = 1; $app.AutomationSecurity = 3
  "# PowerPoint $($app.Version).$($app.Build)"
  foreach ($file in Get-ChildItem $Dir -Filter *.odp | Sort-Object Name) {
    $deck = $null
    try {
      $deck = $app.Presentations.Open($file.FullName, -1, 0, 0); $found = @()
      foreach ($slide in $deck.Slides) { foreach ($shape in $slide.Shapes) { if ($shape.HasChart) {
        $chart = $shape.Chart
        for ($i = 1; $i -le $chart.SeriesCollection().Count; $i++) { $s = $chart.SeriesCollection($i); $found += "$($s.Name)`t$($s.ChartType)`t$($s.AxisGroup)`t$($s.Values -join ',')" }
        $slide.Export("$Dir\$($file.BaseName).png", 'PNG', 1280, 720)
      } } }
      # PowerPoint counts the series by kinds, so only the order within one kind is compared.
      $order = { ($_ -split "`t")[1, 2] -join ' ' }; $a = ($found | Sort-Object $order -Stable) -join "`n"; $b = ($wanted[$file.BaseName] | Sort-Object $order -Stable) -join "`n"
      if ($a -eq $b) { "same $($file.BaseName) $($found.Count)" } else { "DIFFERENT $($file.BaseName)`nPowerPoint:`n$a`nEOC:`n$b" }
    } catch { "FAILED $($file.BaseName) $($_.Exception.Message)" } finally { if ($deck) { $deck.Close() } }
  }
} finally { $app.Quit() }
