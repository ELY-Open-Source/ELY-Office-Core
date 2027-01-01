# "Show values as" beyond the simple cases of excel_pivots.ps1. The cells Excel shows are the expected answers.
param([string]$Out, [string[]]$Only)
$ErrorActionPreference = 'Stop'
$app = New-Object -ComObject Excel.Application
try {
  $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.AskToUpdateLinks = $false
  "build $($app.Version).$($app.Build)"
  $regions = 'North', 'South', 'East', 'West'; $products = 'Pen', 'Ink', 'Cap'; $sellers = 'Ada', 'Bo'
  function Report($wb, [string[]]$rows, [string[]]$columns, [scriptblock]$units = { param($i) 1 + ($i * 11) % 17 }) {
    $ws = $wb.Worksheets.Item(1); $ws.Name = 'Data'; $c = 1
    foreach ($h in 'Region', 'Product', 'Seller', 'Units') { $ws.Cells.Item(1, $c).Formula = $h; $c++ }
    for ($i = 0; $i -lt 24; $i++) {
      $line = $regions[($i * 7) % 4], $products[($i * 5) % 3], $sellers[($i * 3 + [int][Math]::Floor($i / 5)) % 2], (& $units $i)
      for ($c = 0; $c -lt 4; $c++) { $ws.Cells.Item($i + 2, $c + 1).Formula = [string]$line[$c] }
    }
    $wb.Worksheets.Add().Name = 'Report'
    $pt = $wb.PivotCaches().Create(1, "'Data'!R1C1:R25C4").CreatePivotTable("'Report'!R1C1", 'Totals')
    foreach ($f in $rows) { $pt.PivotFields($f).Orientation = 1 }
    foreach ($f in $columns) { if ($f) { $pt.PivotFields($f).Orientation = 2 } }
    return $pt
  }
  function Show($pt, $kind, $field, $item, $function = -4157, $caption = 'Shown') {
    $d = $pt.AddDataField($pt.PivotFields('Units'), $caption, $function); $d.Calculation = $kind
    if ($field) { $d.BaseField = $field }; if ($item) { $d.BaseItem = $item }
  }
  function Case($name, [scriptblock]$body) {
    if ($Only -and $name -notin $Only) { return }
    $wb = $app.Workbooks.Add()
    try {
      $pt = & $body $wb
      "  $(($pt.TableRange1.Value2 | ForEach-Object { if ($null -eq $_) { '_' } elseif ($_ -is [double]) { [Math]::Round($_, 4) } else { $_ } }) -join '|')"
      $wb.RemovePersonalInformation = $true
      $wb.SaveAs((Join-Path $Out "$name.xlsx"), 51); "saved $name"
    } catch { "FAILED $name : $($_.Exception.Message)" }
    $wb.Close($false)
  }
  $two = 'Region', 'Seller'; $zero = { param($i) @(0, 3, -3, 5, 0, 2)[$i % 6] }; $ties = { param($i) @(2, 2, 4, 1)[($i * 7) % 4] }
  Case 'shown_previous' { param($wb) $pt = Report $wb $two 'Product'; Show $pt 2 'Region' '(previous)'; $pt }
  Case 'shown_next' { param($wb) $pt = Report $wb $two 'Product'; Show $pt 2 'Region' '(next)'; $pt }
  Case 'shown_previous_percent' { param($wb) $pt = Report $wb $two 'Product'; Show $pt 3 'Region' '(previous)'; $pt }
  Case 'shown_previous_change' { param($wb) $pt = Report $wb $two 'Product'; Show $pt 4 'Region' '(previous)'; $pt }
  Case 'shown_inner' { param($wb) $pt = Report $wb $two 'Product'; Show $pt 2 'Seller' 'Ada'; $pt }
  Case 'shown_inner_previous' { param($wb) $pt = Report $wb $two 'Product'; Show $pt 4 'Seller' '(previous)'; $pt }
  Case 'shown_column' { param($wb) $pt = Report $wb $two 'Product'; Show $pt 2 'Product' 'Ink'; $pt }
  Case 'shown_column_running' { param($wb) $pt = Report $wb $two 'Product'; Show $pt 5 'Product'; $pt }
  Case 'shown_column_rank' { param($wb) $pt = Report $wb $two 'Product'; Show $pt 15 'Product'; $pt }
  Case 'shown_inner_running' { param($wb) $pt = Report $wb $two 'Product'; Show $pt 5 'Seller'; $pt }
  Case 'shown_inner_running_percent' { param($wb) $pt = Report $wb $two 'Product'; Show $pt 13 'Seller'; $pt }
  Case 'shown_inner_rank' { param($wb) $pt = Report $wb $two 'Product'; Show $pt 14 'Seller'; $pt }
  Case 'shown_inner_parent' { param($wb) $pt = Report $wb $two 'Product'; Show $pt 12 'Seller'; $pt }
  Case 'shown_zero_percent' { param($wb) $pt = Report $wb $two 'Product' $zero; Show $pt 3 'Region' 'North'; $pt }
  Case 'shown_zero_change' { param($wb) $pt = Report $wb $two 'Product' $zero; Show $pt 4 'Region' 'North'; $pt }
  Case 'shown_zero_row' { param($wb) $pt = Report $wb $two 'Product' $zero; Show $pt 6; $pt }
  Case 'shown_zero_index' { param($wb) $pt = Report $wb $two 'Product' $zero; Show $pt 9; $pt }
  Case 'shown_zero_parent' { param($wb) $pt = Report $wb $two 'Product' $zero; Show $pt 10; $pt }
  Case 'shown_zero_running' { param($wb) $pt = Report $wb $two 'Product' $zero; Show $pt 13 'Region'; $pt }
  Case 'shown_ties' { param($wb) $pt = Report $wb $two 'Product' $ties; Show $pt 15 'Region'; $pt }
  Case 'shown_average' { param($wb) $pt = Report $wb $two 'Product'; Show $pt 8 $null $null (-4106); $pt }
  Case 'shown_average_running' { param($wb) $pt = Report $wb $two 'Product'; Show $pt 5 'Region' $null (-4106); $pt }
  Case 'shown_count_parent' { param($wb) $pt = Report $wb $two 'Product'; Show $pt 10 $null $null (-4112); $pt }
  Case 'shown_deviation' { param($wb) $pt = Report $wb $two 'Product'; Show $pt 3 'Region' 'North' (-4155); $pt }
  Case 'shown_several' { param($wb) $pt = Report $wb $two 'Product'; Show $pt 8 $null $null (-4157) 'Share'; Show $pt 5 'Region' $null (-4157) 'Run'; [void]$pt.AddDataField($pt.PivotFields('Units'), 'Plain', -4157); $pt }
  Case 'shown_rows_only' { param($wb) $pt = Report $wb $two @(); Show $pt 11; Show $pt 7 $null $null (-4157) 'Share'; $pt }
  Case 'shown_bottom' { param($wb) $pt = Report $wb $two 'Product'; $pt.RowAxisLayout(1); Show $pt 2 'Region' '(previous)'; $pt }
  Case 'shown_no_totals' { param($wb) $pt = Report $wb $two 'Product'; $pt.RowGrand = $false; $pt.ColumnGrand = $false; Show $pt 8; $pt }
  Case 'shown_no_subtotals' { param($wb) $pt = Report $wb $two 'Product'; $pt.PivotFields('Region').Subtotals(1) = $false; Show $pt 10; $pt }
  Case 'shown_hidden_base' { param($wb) $pt = Report $wb $two 'Product'; Show $pt 2 'Region' 'North'; $pt.PivotFields('Region').PivotItems('North').Visible = $false; $pt }
  Case 'shown_hidden_total' { param($wb) $pt = Report $wb $two 'Product'; Show $pt 8; $pt.PivotFields('Region').PivotItems('North').Visible = $false; $pt }
  Case 'shown_descending' { param($wb) $pt = Report $wb $two 'Product'; $pt.PivotFields('Region').AutoSort(2, 'Region'); Show $pt 5 'Region'; $pt }
  Case 'shown_two_columns' { param($wb) $pt = Report $wb 'Region' 'Product', 'Seller'; Show $pt 11; $pt }
  Case 'shown_three_rows' { param($wb) $pt = Report $wb 'Region', 'Product', 'Seller' @(); Show $pt 2 'Product' 'Ink'; $pt }
  Case 'shown_three_parent' { param($wb) $pt = Report $wb 'Region', 'Product', 'Seller' @(); Show $pt 12 'Region'; $pt }
  Case 'shown_three_rank' { param($wb) $pt = Report $wb 'Region', 'Product', 'Seller' @(); Show $pt 14 'Product'; $pt }
  Case 'shown_closed' { param($wb) $pt = Report $wb $two 'Product'; Show $pt 2 'Seller' 'Ada'; $pt.PivotFields('Region').PivotItems('South').ShowDetail = $false; $pt }
  $three = 'Region', 'Product', 'Seller'
  Case 'shown_three_previous' { param($wb) $pt = Report $wb $three @(); Show $pt 2 'Product' '(previous)'; $pt }
  Case 'shown_three_next_percent' { param($wb) $pt = Report $wb $three @(); Show $pt 3 'Product' '(next)'; $pt }
  Case 'shown_three_percent' { param($wb) $pt = Report $wb $three @(); Show $pt 3 'Product' 'Ink'; $pt }
  Case 'shown_three_running' { param($wb) $pt = Report $wb $three @(); Show $pt 13 'Product'; $pt }
  Case 'shown_closed_running' { param($wb) $pt = Report $wb $two 'Product'; Show $pt 5 'Seller'; $pt.PivotFields('Region').PivotItems('South').ShowDetail = $false; $pt }
  Case 'shown_closed_rank' { param($wb) $pt = Report $wb $two 'Product'; Show $pt 14 'Seller'; $pt.PivotFields('Region').PivotItems('South').ShowDetail = $false; $pt }
  Case 'shown_closed_parent' { param($wb) $pt = Report $wb $two 'Product'; Show $pt 12 'Seller'; $pt.PivotFields('Region').PivotItems('South').ShowDetail = $false; $pt }
  Case 'shown_column_parent' { param($wb) $pt = Report $wb 'Region' 'Product', 'Seller'; Show $pt 12 'Product'; $pt }
  Case 'shown_column_previous' { param($wb) $pt = Report $wb 'Region' 'Product', 'Seller'; Show $pt 2 'Product' '(previous)'; $pt }
  Case 'shown_column_inner' { param($wb) $pt = Report $wb 'Region' 'Product', 'Seller'; Show $pt 4 'Seller' 'Ada'; $pt }
  Case 'shown_zero_all' { param($wb) $pt = Report $wb $two 'Product' { param($i) 0 }; Show $pt 13 'Region'; Show $pt 10 $null $null (-4157) 'Parent'; Show $pt 7 $null $null (-4157) 'Column'; Show $pt 9 $null $null (-4157) 'Index'; Show $pt 11 $null $null (-4157) 'Across'; $pt }
  Case 'shown_page' { param($wb) $pt = Report $wb 'Seller' 'Product'; $pt.PivotFields('Region').Orientation = 3; $pt.PivotFields('Region').CurrentPage = 'East'; Show $pt 8; $pt }
} finally { $app.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($app); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
