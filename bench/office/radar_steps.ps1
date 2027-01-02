param([Parameter(Mandatory)][string]$Out)
# Automatic steps of radar charts by the height of the chart, the letters of the values and the largest value.
$ErrorActionPreference = 'Stop'; $app = New-Object -ComObject Excel.Application
try {
  $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.Visible = $false; $book = $app.Workbooks.Add(); $sheet = $book.Worksheets.Item(1); $lines = @("# Excel $($app.Version).$($app.Build)")
  for ($r = 1; $r -le 5; $r++) { $sheet.Cells.Item($r, 1).Value2 = [string]"K$r"; $sheet.Cells.Item($r, 2).Value2 = [double](3 + $r) }
  $shape = $sheet.Shapes.AddChart2(-1, -4151, 100, 10, 420, 260, $true); $chart = $shape.Chart; $chart.SetSourceData($sheet.Range('A1:B5'), 2); $chart.SeriesCollection(1).Values = $sheet.Range('B1:B5'); $chart.SeriesCollection(1).XValues = $sheet.Range('A1:A5'); $chart.HasTitle = $false; $chart.HasLegend = $false; $y = $chart.Axes(2)
  foreach ($max in 9, 47, 100) { $sheet.Range('B5').Value2 = [double]$max
    foreach ($f in 6, 8, 9, 10, 12, 14, 18, 24) { $y.TickLabels.Font.Size = $f; $row = @()
      for ($h = 90; $h -le 480; $h += 15) { $shape.Height = $h; $row += "$h=$($y.MajorUnit)/$($y.MaximumScale)" }
      $lines += "max $max`tsize $f`t$($row -join ' ')" } }
  $sheet.Range('B5').Value2 = [double]9; $y.TickLabels.Font.Size = 9; $shape.Height = 260; $row = @()
  foreach ($v in 1, 2, 3, 4, 5, 6, 7, 7.5, 8, 8.5, 9, 9.5, 9.9, 10, 10.1, 11, 12, 14, 15, 16, 18, 19, 20, 21, 24, 25, 26, 30, 40, 49, 50, 51, 60, 75, 99, 100, 101, 0.3, 0.07) { $sheet.Range('B1:B5').Value2 = [double]$v; $row += "$v=$($y.MinimumScale)/$($y.MajorUnit)/$($y.MaximumScale)" }; $lines += "flat`t$($row -join ' ')"; $row = @()
  foreach ($p in @(90, 100), @(95, 100), @(99, 100), @(50, 100), @(84, 100), @(-5, 5), @(-9, 0), @(-9, -3), @(-90, -80), @(-3, 100), @(0, 0), @(1000, 1010), @(3, 3.1)) { $sheet.Range('B1:B5').Value2 = [double]$p[0]; $sheet.Range('B3').Value2 = [double]$p[1]; $row += "$($p -join '..')=$($y.MinimumScale)/$($y.MajorUnit)/$($y.MaximumScale)" }; $lines += "pairs`t$($row -join ' ')"
  [IO.File]::WriteAllText("$Out\steps.txt", ($lines -join "`n") + "`n"); $book.Close($false); "lines $($lines.Count)"
} finally { $app.Quit() }
