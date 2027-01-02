# Cells of pivot tables formatted by hand, before (-Before) and after the source changes.
param([string]$Out, [switch]$Before)
$ErrorActionPreference = 'Stop'
$app = New-Object -ComObject Excel.Application
try {
  $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.AskToUpdateLinks = $false
  "build $($app.Version).$($app.Build)"
  $regions = 'North', 'South', 'East', 'West'; $products = 'Pen', 'Ink', 'Cap'
  function Report($wb, [string[]]$rows, [string[]]$columns) {
    $ws = $wb.Worksheets.Item(1); $ws.Name = 'Data'; $c = 1
    foreach ($h in 'Region', 'Product', 'Units') { $ws.Cells.Item(1, $c).Formula = $h; $c++ }
    for ($i = 0; $i -lt 12; $i++) { $line = $regions[($i * 7) % 4], $products[($i * 5) % 3], (1 + ($i * 11) % 17); for ($c = 0; $c -lt 3; $c++) { $ws.Cells.Item($i + 2, $c + 1).Formula = [string]$line[$c] } }
    $wb.Worksheets.Add().Name = 'Report'
    $pt = $wb.PivotCaches().Create(1, "'Data'!R1C1:R13C3").CreatePivotTable("'Report'!R1C1", 'Totals')
    foreach ($f in $rows) { $pt.PivotFields($f).Orientation = 1 }; foreach ($f in $columns) { if ($f) { $pt.PivotFields($f).Orientation = 2 } }
    [void]$pt.AddDataField($pt.PivotFields('Units'), 'Sum', -4157); return $pt
  }
  function Paint($range) { $range.Interior.Color = 65535; $range.Font.Bold = $true }
  function Case($name, [scriptblock]$body) {
    $wb = $app.Workbooks.Add()
    try {
      $pt = & $body $wb; $ws = $pt.Parent
      if (-not $Before) { $d = $wb.Worksheets.Item('Data'); $d.Range('A2').Formula = 'Centre'; $d.Range('A3').Formula = 'East'; $d.Range('A7').Formula = 'East'; $d.Range('A11').Formula = 'East'; [void]$pt.RefreshTable() }
      for ($r = 1; $r -le 12; $r++) { "  $((1..6 | ForEach-Object { $c = $ws.Cells.Item($r, $_); $t = if ($c.Interior.ColorIndex -ne -4142) { '#' } else { '' }; if ($c.Font.Bold) { $t += 'b' }; "$($c.Text)$(if ($t) { "<$t>" })" }) -join ' | ')" }
      $wb.RemovePersonalInformation = $true; $wb.SaveAs((Join-Path $Out "$name.xlsx"), 51); "saved $name"
    } catch { "FAILED $name : $($_.Exception.Message)" }
    $wb.Close($false)
  }
  Case 'painted_values' { param($wb) $pt = Report $wb 'Region' 'Product'; Paint $pt.DataBodyRange; $pt }
  Case 'painted_table' { param($wb) $pt = Report $wb 'Region' 'Product'; Paint $pt.TableRange1; $pt }
  Case 'painted_labels' { param($wb) $pt = Report $wb 'Region', 'Product' @(); Paint $pt.RowRange; $pt }
  Case 'painted_heading' { param($wb) $pt = Report $wb 'Region' 'Product'; Paint $pt.Parent.Range('A1:E2'); $pt }
  Case 'painted_total_row' { param($wb) $pt = Report $wb 'Region' 'Product'; Paint $pt.Parent.Range('A7:E7'); $pt }
  Case 'painted_total_column' { param($wb) $pt = Report $wb 'Region' 'Product'; Paint $pt.Parent.Range('E2:E7'); $pt }
  Case 'painted_item_row' { param($wb) $pt = Report $wb 'Region' 'Product'; Paint $pt.Parent.Range('A4:E4'); $pt }
  Case 'painted_item_group' { param($wb) $pt = Report $wb 'Region', 'Product' @(); Paint $pt.Parent.Range('A6:B9'); $pt }
  Case 'painted_cell' { param($wb) $pt = Report $wb 'Region' 'Product'; Paint $pt.Parent.Range('C5'); $pt }
  Case 'painted_column' { param($wb) $pt = Report $wb 'Region' 'Product'; Paint $pt.Parent.Range('C2:C7'); $pt }
} finally { $app.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($app); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
