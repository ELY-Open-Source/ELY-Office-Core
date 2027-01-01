# Closed pivot items before (-Before) and after the step named in each case. The cells Excel shows are the expected answers.
param([string]$Out, [string[]]$Only, [switch]$Before)
$ErrorActionPreference = 'Stop'
$app = New-Object -ComObject Excel.Application
try {
  $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.AskToUpdateLinks = $false
  "build $($app.Version).$($app.Build)"
  $regions = 'North', 'South', 'East', 'West'; $products = 'Pen', 'Ink', 'Cap'; $sellers = 'Ada', 'Bo'
  function Report($wb, [string[]]$rows, [string[]]$columns, [int]$values = 1) {
    $ws = $wb.Worksheets.Item(1); $ws.Name = 'Data'; $c = 1
    foreach ($h in 'Region', 'Product', 'Seller', 'Units') { $ws.Cells.Item(1, $c).Formula = $h; $c++ }
    for ($i = 0; $i -lt 30; $i++) {
      $line = $regions[($i * 7) % 4], $products[($i * 5) % 3], $sellers[($i * 3 + [int][Math]::Floor($i / 5)) % 2], (1 + ($i * 11) % 17)
      for ($c = 0; $c -lt 4; $c++) { $ws.Cells.Item($i + 2, $c + 1).Formula = [string]$line[$c] }
    }
    $wb.Worksheets.Add().Name = 'Report'
    $pt = $wb.PivotCaches().Create(1, "'Data'!R1C1:R31C4").CreatePivotTable("'Report'!R1C1", 'Totals')
    foreach ($f in $rows) { $pt.PivotFields($f).Orientation = 1 }
    foreach ($f in $columns) { if ($f) { $pt.PivotFields($f).Orientation = 2 } }
    [void]$pt.AddDataField($pt.PivotFields('Units'), 'Sum', -4157)
    if ($values -gt 1) { [void]$pt.AddDataField($pt.PivotFields('Units'), 'Count', -4112) }
    return $pt
  }
  function Shown($pt) { ($pt.TableRange1.Value2 | ForEach-Object { if ($null -eq $_) { '_' } else { $_ } }) -join '|' }
  function Close($pt, $field, $item) { $pt.PivotFields($field).PivotItems($item).ShowDetail = $false }
  function Add($pt) { $ws = $pt.Parent.Parent.Worksheets.Item('Data'); $ws.Range('A2').Formula = 'Centre'; [void]$pt.RefreshTable() }
  function Case($name, [scriptblock]$body) {
    if ($Only -and $name -notin $Only) { return }
    $wb = $app.Workbooks.Add()
    try {
      $pt = & $body $wb
      "  $(Shown $pt)"
      $wb.RemovePersonalInformation = $true
      $wb.SaveAs((Join-Path $Out "$name.xlsx"), 51); "saved $name"
    } catch { "FAILED $name : $($_.Exception.Message)" }
    $wb.Close($false)
  }
  Case 'closed_compact' { param($wb) $pt = Report $wb 'Region', 'Product' @(); if (-not $Before) { Close $pt 'Region' 'South' }; $pt }
  Case 'closed_tabular' { param($wb) $pt = Report $wb 'Region', 'Product' @(); $pt.RowAxisLayout(1); if (-not $Before) { Close $pt 'Region' 'South' }; $pt }
  Case 'closed_bottom' { param($wb) $pt = Report $wb 'Region', 'Product' @(); $pt.SubtotalLocation(2); if (-not $Before) { Close $pt 'Region' 'South' }; $pt }
  Case 'closed_middle' { param($wb) $pt = Report $wb 'Region', 'Product', 'Seller' @(); if (-not $Before) { Close $pt 'Product' 'Ink' }; $pt }
  Case 'closed_columns' { param($wb) $pt = Report $wb 'Region' 'Product', 'Seller'; if (-not $Before) { Close $pt 'Product' 'Ink' }; $pt }
  Case 'closed_values' { param($wb) $pt = Report $wb 'Region', 'Seller' 'Product' 2; if (-not $Before) { Close $pt 'Region' 'South' }; $pt }
  Case 'closed_both' { param($wb) $pt = Report $wb 'Region', 'Product' 'Seller' 2; $pt.RowAxisLayout(2); if (-not $Before) { Close $pt 'Region' 'East'; Close $pt 'Region' 'West' }; $pt }
  Case 'closed_field' { param($wb) $pt = Report $wb 'Region', 'Product' @(); if (-not $Before) { $pt.PivotFields('Region').ShowDetail = $false }; $pt }
  Case 'closed_field_new' { param($wb) $pt = Report $wb 'Region', 'Product' @(); $pt.PivotFields('Region').ShowDetail = $false; if (-not $Before) { Add $pt }; $pt }
  Case 'closed_each_new' { param($wb) $pt = Report $wb 'Region', 'Product' @(); foreach ($r in $regions) { Close $pt 'Region' $r }; if (-not $Before) { Add $pt }; $pt }
  Case 'closed_one_new' { param($wb) $pt = Report $wb 'Region', 'Product' @(); Close $pt 'Region' 'South'; if (-not $Before) { Add $pt }; $pt }
} finally { $app.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($app); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
