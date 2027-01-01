# Charts of pivot tables with groups, closed items, a shared cache, filters and shown values, before and after a change.
param([string]$Out)
$ErrorActionPreference = 'Stop'
$app = New-Object -ComObject Excel.Application
try {
  $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.AskToUpdateLinks = $false
  "build $($app.Version).$($app.Build)"
  $wb = $app.Workbooks.Add(); $data = $wb.Worksheets.Item(1); $data.Name = 'Data'; $c = 1
  foreach ($h in 'Region', 'Product', 'Date', 'Units') { $data.Cells.Item(1, $c).Formula = $h; $c++ }
  $regions = 'North', 'South', 'East', 'West'; $products = 'Pen', 'Ink', 'Cap'
  for ($i = 0; $i -lt 24; $i++) {
    $line = $regions[($i * 7) % 4], $products[($i * 5) % 3], (45000 + $i * 23), (1 + ($i * 11) % 17)
    for ($c = 0; $c -lt 4; $c++) { $data.Cells.Item($i + 2, $c + 1).Formula = [string]$line[$c] }
  }
  $data.Range('C2:C25').NumberFormat = 'yyyy-mm-dd'
  $pivots = @{}
  function Pivot($name, [string[]]$rows, [string[]]$columns, $cache) {
    $ws = $wb.Worksheets.Add([Type]::Missing, $wb.Worksheets.Item($wb.Worksheets.Count)); $ws.Name = $name
    if (-not $cache) { $cache = $wb.PivotCaches().Create(1, "'Data'!R1C1:R25C4") }
    $pt = $cache.CreatePivotTable("'$name'!R3C2", "P-$name")
    foreach ($f in $rows) { $pt.PivotFields($f).Orientation = 1 }
    foreach ($f in $columns) { if ($f) { $pt.PivotFields($f).Orientation = 2 } }
    [void]$pt.AddDataField($pt.PivotFields('Units'), 'Sum', -4157)
    $script:pivots[$name] = $pt; return $pt
  }
  function Plot($name) { $ws = $wb.Worksheets.Item($name); $ws.Shapes.AddChart2(201, 51, 500, 20, 360, 220).Chart.SetSourceData($script:pivots[$name].TableRange1) }
  function Split-Dates($pt, $field, $by, [int[]]$parts) { $p = @($false) * 7; foreach ($i in $parts) { $p[$i] = $true }; [void]$pt.PivotFields($field).DataRange.Cells.Item(1, 1).Group($true, $true, $by, $p) }
  $pt = Pivot 'months' 'Date'; Split-Dates $pt 'Date' ([Type]::Missing) 4, 6; Plot 'months'
  $pt = Pivot 'dates' 'Date'; Plot 'dates'
  $pt = Pivot 'closed' 'Region', 'Product'; $pt.PivotFields('Region').PivotItems('South').ShowDetail = $false; Plot 'closed'
  $pt = Pivot 'closed-columns' 'Region' 'Product', 'Date'; Split-Dates $pt 'Date' ([Type]::Missing) 6; $pt.PivotFields('Product').PivotItems('Ink').ShowDetail = $false; Plot 'closed-columns'
  $first = Pivot 'shared-first' 'Region' 'Product'; Plot 'shared-first'
  [void](Pivot 'shared-second' 'Product' @() $first.PivotCache()); Plot 'shared-second'
  $pt = Pivot 'top' 'Region' 'Product'; [void]$pt.PivotFields('Region').PivotFilters.Add2(1, $pt.DataFields('Sum'), 2); Plot 'top'
  $pt = Pivot 'shares' 'Region' 'Product'; $pt.DataFields('Sum').Calculation = 8; Plot 'shares'
  [void](Pivot 'to-close' 'Region', 'Product'); Plot 'to-close'
  $wb.RemovePersonalInformation = $true
  $wb.SaveAs((Join-Path $Out 'pivot-kinds-before.xlsx'), 51)
  $data.Range('A2').Formula = 'Centre'; $data.Range('D3').Formula = '40'; $data.Range('C4').Formula = '46400'
  foreach ($name in $pivots.Keys) { if ($name -ne 'shared-second') { [void]$pivots[$name].RefreshTable() } }
  $pivots['to-close'].PivotFields('Region').PivotItems('East').ShowDetail = $false
  foreach ($name in $pivots.Keys) { "$name series $($wb.Worksheets.Item($name).ChartObjects(1).Chart.SeriesCollection().Count) cells $($pivots[$name].TableRange1.Address())" }
  $wb.SaveAs((Join-Path $Out 'pivot-kinds-after.xlsx'), 51); 'saved'
  $wb.Close($false)
} finally { $app.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($app); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
