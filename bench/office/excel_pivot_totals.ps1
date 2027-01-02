# Pivot tables whose fields have chosen or several subtotal functions, before (-Before) and after the source changes.
param([string]$Out, [string[]]$Only, [switch]$Before)
$ErrorActionPreference = 'Stop'
$app = New-Object -ComObject Excel.Application
try {
  $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.AskToUpdateLinks = $false
  "build $($app.Version).$($app.Build)"
  $regions = 'North', 'South', 'East', 'West'; $products = 'Pen', 'Ink', 'Cap'; $sizes = 'Big', 'Small'
  # Places in the list of Subtotals: 2 sum, 3 count, 4 average, 5 max, 6 min, 7 product, 8 count numbers, 9 deviation, 10 of all, 11 variance, 12 of all.
  function Report($wb, [string[]]$rows, [string[]]$columns, $layout, $top, $values = 1) {
    $ws = $wb.Worksheets.Item(1); $ws.Name = 'Data'; $c = 1
    foreach ($h in 'Region', 'Product', 'Size', 'Units', 'Price') { $ws.Cells.Item(1, $c).Formula = $h; $c++ }
    for ($i = 0; $i -lt 20; $i++) {
      $line = $regions[($i * 7) % 4], $products[($i * 5) % 3], $sizes[[math]::Floor($i / 3) % 2], (1 + ($i * 11) % 17), (2.5 + ($i * 13) % 9)
      for ($c = 0; $c -lt 5; $c++) { $ws.Cells.Item($i + 2, $c + 1).Formula = [Convert]::ToString($line[$c], [cultureinfo]::InvariantCulture) }
    }
    $wb.Worksheets.Add().Name = 'Report'
    $pt = $wb.PivotCaches().Create(1, "'Data'!R1C1:R21C5").CreatePivotTable("'Report'!R1C1", 'Totals')
    $pt.RowAxisLayout($layout)
    foreach ($f in $rows) { $pt.PivotFields($f).Orientation = 1 }
    foreach ($f in $columns) { if ($f) { $pt.PivotFields($f).Orientation = 2 } }
    [void]$pt.AddDataField($pt.PivotFields('Units'), 'Sum', -4157)
    if ($values -gt 1) { [void]$pt.AddDataField($pt.PivotFields('Price'), 'Mean', -4106) }
    $pt.RowAxisLayout($layout); $pt.SubtotalLocation($(if ($top) { 1 } else { 2 }))
    return $pt
  }
  function Totals($pt, $field, [int[]]$places) {
    $f = $pt.PivotFields($field); $f.Subtotals(1) = $true; $f.Subtotals(1) = $false
    foreach ($place in $places) { $f.Subtotals($place) = $true }
  }
  function Change($pt) { if ($Before) { return }; $ws = $pt.Parent.Parent.Worksheets.Item('Data'); $ws.Range('D2').Formula = '30'; $ws.Range('A3').Formula = 'Centre'; [void]$pt.RefreshTable() }
  function Case($name, [scriptblock]$body) {
    if ($Only -and $name -notin $Only) { return }
    $wb = $app.Workbooks.Add()
    try {
      $pt = & $body $wb
      Change $pt
      $area = $pt.TableRange1
      "$name $($area.Address($false, $false))"
      for ($r = 1; $r -le $area.Rows.Count; $r++) { '  ' + ((1..$area.Columns.Count | ForEach-Object { $v = $area.Cells.Item($r, $_).Value2; if ($null -eq $v) { '_' } else { $v } }) -join '|') }
      $wb.RemovePersonalInformation = $true
      $wb.SaveAs((Join-Path $Out "$name.xlsx"), 51)
    } catch { "FAILED $name : $($_.Exception.Message)" }
    $wb.Close($false)
  }
  Case 'totals_two' { param($wb) $pt = Report $wb @('Region', 'Product') @() 0 $true; Totals $pt 'Region' 2, 4; $pt }
  Case 'totals_two_outline' { param($wb) $pt = Report $wb @('Region', 'Product') @() 2 $true; Totals $pt 'Region' 2, 4; $pt }
  Case 'totals_two_tabular' { param($wb) $pt = Report $wb @('Region', 'Product') @() 1 $false; Totals $pt 'Region' 2, 4; $pt }
  Case 'totals_one' { param($wb) $pt = Report $wb @('Region', 'Product') @() 0 $true; Totals $pt 'Region' 4; $pt }
  Case 'totals_one_tabular' { param($wb) $pt = Report $wb @('Region', 'Product') @() 1 $false; Totals $pt 'Region' 3; $pt }
  Case 'totals_all' { param($wb) $pt = Report $wb @('Region', 'Product') @() 0 $true; Totals $pt 'Region' 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12; $pt }
  Case 'totals_inner' { param($wb) $pt = Report $wb @('Region', 'Product') @() 0 $true; Totals $pt 'Product' 2, 5; $pt }
  Case 'totals_inner_default' { param($wb) $pt = Report $wb @('Region', 'Product') @('Size') 1 $false; Totals $pt 'Product' 2; $pt }
  Case 'totals_three' { param($wb) $pt = Report $wb @('Region', 'Product', 'Size') @() 2 $true; Totals $pt 'Region' 2, 4; Totals $pt 'Product' 6; $pt }
  Case 'totals_columns' { param($wb) $pt = Report $wb @('Region') @('Product', 'Size') 0 $true; Totals $pt 'Product' 2, 4; $pt }
  Case 'totals_cross' { param($wb) $pt = Report $wb @('Region', 'Product') @('Size') 0 $true; Totals $pt 'Region' 4, 5; Totals $pt 'Size' 3; $pt }
  Case 'totals_both' { param($wb) $pt = Report $wb @('Region', 'Product') @('Size', 'Price') 1 $false; Totals $pt 'Region' 4; Totals $pt 'Size' 5; $pt }
  Case 'totals_values' { param($wb) $pt = Report $wb @('Region', 'Product') @() 0 $true 2; Totals $pt 'Region' 2, 5; $pt }
  Case 'totals_stacked' { param($wb) $pt = Report $wb @('Region', 'Product') @() 0 $true 2; $pt.DataPivotField.Orientation = 1; Totals $pt 'Region' 2, 5; $pt }
  Case 'totals_stacked_first' { param($wb) $pt = Report $wb @('Region', 'Product') @() 0 $true 2; $pt.DataPivotField.Orientation = 1; $pt.DataPivotField.Position = 1; Totals $pt 'Region' 2, 5; $pt }
  Case 'totals_closed' { param($wb) $pt = Report $wb @('Region', 'Product') @() 0 $true; Totals $pt 'Region' 2, 4; $pt.PivotFields('Region').PivotItems('East').ShowDetail = $false; $pt }
  Case 'totals_share' { param($wb) $pt = Report $wb @('Region', 'Product') @() 0 $true; Totals $pt 'Region' 2, 4; $pt.DataFields('Sum').Calculation = 7; $pt }
  Case 'totals_sorted' { param($wb) $pt = Report $wb @('Region', 'Product') @() 0 $true; Totals $pt 'Region' 4, 5; $pt.PivotFields('Region').AutoSort(2, 'Sum'); $pt }
  Case 'totals_same' { param($wb) $pt = Report $wb @('Region', 'Product') @('Size', 'Price') 1 $false; Totals $pt 'Region' 4, 5; Totals $pt 'Size' 5, 4; $pt }
  Case 'totals_usual_cross' { param($wb) $pt = Report $wb @('Region', 'Product') @('Size', 'Price') 1 $false; Totals $pt 'Size' 5; $pt }
  Case 'totals_inner_columns' { param($wb) $pt = Report $wb @('Region') @('Product', 'Size') 0 $true; Totals $pt 'Size' 2, 4; $pt }
  Case 'totals_inner_three' { param($wb) $pt = Report $wb @('Region', 'Product', 'Size') @() 1 $false; Totals $pt 'Product' 2, 4; Totals $pt 'Size' 5; $pt }
  Case 'totals_inner_outer' { param($wb) $pt = Report $wb @('Region', 'Product') @() 2 $false; Totals $pt 'Region' 2, 4; Totals $pt 'Product' 5, 6; $pt }
  Case 'totals_inner_cross' { param($wb) $pt = Report $wb @('Region', 'Product') @('Size', 'Price') 1 $false; Totals $pt 'Product' 2; Totals $pt 'Size' 2, 5; $pt }
  Case 'totals_inner_values' { param($wb) $pt = Report $wb @('Region', 'Product') @() 0 $true 2; Totals $pt 'Product' 2, 5; $pt }
  Case 'totals_inner_stacked' { param($wb) $pt = Report $wb @('Region', 'Product') @() 0 $true 2; $pt.DataPivotField.Orientation = 1; Totals $pt 'Product' 2, 5; $pt }
  Case 'totals_inner_no_grand' { param($wb) $pt = Report $wb @('Region', 'Product') @() 0 $true; Totals $pt 'Product' 4; $pt.ColumnGrand = $false; $pt }
  Case 'totals_only_field' { param($wb) $pt = Report $wb @('Region') @() 0 $true; Totals $pt 'Region' 2, 4; $pt }
  Case 'totals_grouped' { param($wb) $pt = Report $wb @('Price', 'Product') @() 0 $true; [void]$pt.PivotFields('Price').DataRange.Cells.Item(1, 1).Group(2, 12, 5); Totals $pt 'Price' 2, 3; $pt }
  Case 'totals_inner_closed' { param($wb) $pt = Report $wb @('Region', 'Product') @() 0 $true; Totals $pt 'Product' 2, 5; $pt.PivotFields('Region').PivotItems('East').ShowDetail = $false; $pt }
} finally { $app.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($app); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
