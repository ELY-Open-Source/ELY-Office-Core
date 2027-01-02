# Pivot tables with several values among the row fields, or not last among the column fields, before (-Before) and after the source changes.
param([string]$Out, [string[]]$Only, [switch]$Before)
$ErrorActionPreference = 'Stop'
$app = New-Object -ComObject Excel.Application
try {
  $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.AskToUpdateLinks = $false
  "build $($app.Version).$($app.Build)"
  $regions = 'North', 'South', 'East', 'West'; $products = 'Pen', 'Ink', 'Cap'; $sizes = 'Big', 'Small'
  # Values is a field of its own. Its place among the others is given by the word Values. Axis 1 is rows, 2 is columns.
  function Report($wb, [string[]]$rows, [string[]]$columns, $layout, $top) {
    $ws = $wb.Worksheets.Item(1); $ws.Name = 'Data'; $c = 1
    foreach ($h in 'Region', 'Product', 'Size', 'Units', 'Price') { $ws.Cells.Item(1, $c).Formula = $h; $c++ }
    for ($i = 0; $i -lt 20; $i++) {
      $line = $regions[($i * 7) % 4], $products[($i * 5) % 3], $sizes[[math]::Floor($i / 3) % 2], (1 + ($i * 11) % 17), (2.5 + ($i * 13) % 9)
      for ($c = 0; $c -lt 5; $c++) { $ws.Cells.Item($i + 2, $c + 1).Formula = [Convert]::ToString($line[$c], [cultureinfo]::InvariantCulture) }
    }
    $wb.Worksheets.Add().Name = 'Report'
    $pt = $wb.PivotCaches().Create(1, "'Data'!R1C1:R21C5").CreatePivotTable("'Report'!R1C1", 'Totals')
    $pt.RowAxisLayout($layout)
    foreach ($f in $rows) { if ($f -ne 'Values') { $pt.PivotFields($f).Orientation = 1 } }
    foreach ($f in $columns) { if ($f -and $f -ne 'Values') { $pt.PivotFields($f).Orientation = 2 } }
    [void]$pt.AddDataField($pt.PivotFields('Units'), 'Sum', -4157)
    [void]$pt.AddDataField($pt.PivotFields('Price'), 'Mean', -4106)
    $own = $pt.DataPivotField
    if ($rows -contains 'Values') { $own.Orientation = 1; $own.Position = [array]::IndexOf($rows, 'Values') + 1 }
    else { $own.Orientation = 2; $own.Position = [array]::IndexOf($columns, 'Values') + 1 }
    $pt.RowAxisLayout($layout); $pt.SubtotalLocation($(if ($top) { 1 } else { 2 }))
    return $pt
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
  Case 'stacked_only' { param($wb) Report $wb @('Values') @() 0 $true }
  Case 'stacked_only_columns' { param($wb) Report $wb @('Values') @('Product') 0 $true }
  Case 'stacked_last' { param($wb) Report $wb @('Region', 'Values') @() 0 $true }
  Case 'stacked_first' { param($wb) Report $wb @('Values', 'Region') @() 0 $true }
  Case 'stacked_last_columns' { param($wb) Report $wb @('Region', 'Values') @('Product') 0 $true }
  Case 'stacked_first_columns' { param($wb) Report $wb @('Values', 'Region') @('Product') 0 $true }
  Case 'stacked_two_last' { param($wb) Report $wb @('Region', 'Product', 'Values') @() 0 $true }
  Case 'stacked_two_middle' { param($wb) Report $wb @('Region', 'Values', 'Product') @() 0 $true }
  Case 'stacked_two_first' { param($wb) Report $wb @('Values', 'Region', 'Product') @() 0 $true }
  Case 'stacked_two_below' { param($wb) Report $wb @('Region', 'Product', 'Values') @('Size') 0 $false }
  Case 'stacked_outline_last' { param($wb) Report $wb @('Region', 'Product', 'Values') @() 2 $true }
  Case 'stacked_outline_middle' { param($wb) Report $wb @('Region', 'Values', 'Product') @() 2 $true }
  Case 'stacked_outline_first' { param($wb) Report $wb @('Values', 'Region', 'Product') @() 2 $true }
  Case 'stacked_outline_below' { param($wb) Report $wb @('Region', 'Values', 'Product') @() 2 $false }
  Case 'stacked_tabular_last' { param($wb) Report $wb @('Region', 'Product', 'Values') @() 1 $false }
  Case 'stacked_tabular_middle' { param($wb) Report $wb @('Region', 'Values', 'Product') @() 1 $false }
  Case 'stacked_tabular_first' { param($wb) Report $wb @('Values', 'Region', 'Product') @() 1 $false }
  Case 'stacked_no_subtotals' { param($wb) $pt = Report $wb @('Region', 'Product', 'Values') @() 1 $false; $pt.PivotFields('Region').Subtotals(1) = $false; $pt }
  Case 'stacked_no_totals' { param($wb) $pt = Report $wb @('Region', 'Values') @('Product') 0 $true; $pt.ColumnGrand = $false; $pt.RowGrand = $false; $pt }
  Case 'stacked_closed' { param($wb) $pt = Report $wb @('Region', 'Values', 'Product') @() 0 $true; $pt.PivotFields('Region').PivotItems('East').ShowDetail = $false; $pt }
  Case 'stacked_share' { param($wb) $pt = Report $wb @('Region', 'Values') @('Product') 0 $true; $pt.DataFields('Sum').Calculation = 7; $pt }
  Case 'across_first' { param($wb) Report $wb @('Region') @('Values', 'Product') 0 $true }
  Case 'across_middle' { param($wb) Report $wb @('Region') @('Product', 'Values', 'Size') 0 $true }
  Case 'across_first_two' { param($wb) Report $wb @('Region') @('Values', 'Product', 'Size') 1 $false }
} finally { $app.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($app); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
