# Lets Excel build one workbook per pivot table feature. The cells it shows are the expected answers.
param([string]$Out, [string[]]$Only)
$ErrorActionPreference = 'Stop'
$no = [Type]::Missing
$log = [System.Collections.Generic.List[string]]::new()
function Note([string]$t) { $log.Add($t) }
$app = New-Object -ComObject Excel.Application
try {
  $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.AskToUpdateLinks = $false
  Note "build $($app.Version).$($app.Build)"
  $regions = 'North', 'South', 'East', 'West'; $products = 'Pen', 'Ink', 'Cap'; $sellers = 'Ada', 'Bo', 'Cy', 'Di', 'Ed'
  function Report($wb, [string[]]$rows, [string[]]$columns, [string[]]$pages) {
    $ws = $wb.Worksheets.Item(1); $ws.Name = 'Data'
    $c = 1
    foreach ($h in 'Region', 'Product', 'Seller', 'Date', 'Units', 'Price') { $ws.Cells.Item(1, $c).Formula = $h; $c++ }
    for ($i = 0; $i -lt 40; $i++) {
      $line = $regions[($i * 7) % 4], $products[($i * 5) % 3], $sellers[($i * 3) % 5], (45000 + $i * 23), (1 + ($i * 11) % 17), (2.5 + ($i * 13) % 9)
      for ($c = 0; $c -lt 6; $c++) { $ws.Cells.Item($i + 2, $c + 1).Formula = [Convert]::ToString($line[$c], [cultureinfo]::InvariantCulture) }
    }
    $ws.Range('D2:D41').NumberFormat = 'yyyy-mm-dd'
    $ps = $wb.Worksheets.Add(); $ps.Name = 'Report'
    $pt = $wb.PivotCaches().Create(1, "'Data'!R1C1:R41C6").CreatePivotTable("'Report'!R6C1", 'Totals')
    foreach ($set in @($rows, 1), @($columns, 2), @($pages, 3)) { foreach ($f in $set[0]) { if ($f) { $pt.PivotFields($f).Orientation = $set[1] } } }
    return $pt
  }
  function Value($pt, $field, $caption, $function) { return $pt.AddDataField($pt.PivotFields($field), $caption, $function) }
  function Case($name, [scriptblock]$body) {
    if ($Only -and $name -notin $Only) { return }
    $wb = $app.Workbooks.Add()
    try {
      & $body $wb
      $wb.RemovePersonalInformation = $true
      $path = Join-Path $Out "$name.xlsx"
      if (Test-Path $path) { Remove-Item $path }
      $wb.SaveAs($path, 51)
      Note "saved $name"
    } catch { Note "FAILED $name : $($_.Exception.Message)" }
    $wb.Close($false)
  }
  $sum = -4157
  # Forms, subtotals and grand totals.
  foreach ($form in @('compact', 0), @('tabular', 1), @('outline', 2)) {
    Case "form_$($form[0])" { param($wb) $pt = Report $wb @('Region', 'Product', 'Seller') @() @(); [void](Value $pt 'Units' 'Sum' $sum); $pt.RowAxisLayout($form[1]) }
    Case "form_$($form[0])_columns" { param($wb) $pt = Report $wb @('Region', 'Seller') @('Product') @(); [void](Value $pt 'Units' 'Sum' $sum); $pt.RowAxisLayout($form[1]) }
    Case "form_$($form[0])_repeat" { param($wb) $pt = Report $wb @('Region', 'Product', 'Seller') @() @(); [void](Value $pt 'Units' 'Sum' $sum); $pt.RowAxisLayout($form[1]); $pt.RepeatAllLabels(2) }
  }
  Case 'subtotal_bottom' { param($wb) $pt = Report $wb @('Region', 'Product') @() @(); [void](Value $pt 'Units' 'Sum' $sum); $pt.SubtotalLocation(2) }
  Case 'subtotal_none' { param($wb) $pt = Report $wb @('Region', 'Product') @() @(); [void](Value $pt 'Units' 'Sum' $sum); $pt.PivotFields('Region').Subtotals(1) = $true; $pt.PivotFields('Region').Subtotals(1) = $false }
  Case 'subtotal_functions' { param($wb) $pt = Report $wb @('Region', 'Product') @() @(); [void](Value $pt 'Units' 'Sum' $sum); $f = $pt.PivotFields('Region'); $f.Subtotals(1) = $false; $f.Subtotals(2) = $true; $f.Subtotals(4) = $true; $f.Subtotals(5) = $true }
  Case 'blank_lines' { param($wb) $pt = Report $wb @('Region', 'Product') @() @(); [void](Value $pt 'Units' 'Sum' $sum); $pt.PivotFields('Region').LayoutBlankLine = $true }
  Case 'no_total_column' { param($wb) $pt = Report $wb @('Region') @('Product') @(); [void](Value $pt 'Units' 'Sum' $sum); $pt.RowGrand = $false }
  Case 'no_total_row' { param($wb) $pt = Report $wb @('Region') @('Product') @(); [void](Value $pt 'Units' 'Sum' $sum); $pt.ColumnGrand = $false }
  # Several values, on columns and on rows.
  Case 'values_columns' { param($wb) $pt = Report $wb @('Region') @() @(); [void](Value $pt 'Units' 'Sum' $sum); [void](Value $pt 'Price' 'Mean' (-4106)); [void](Value $pt 'Price' 'Top' (-4136)) }
  Case 'values_under_columns' { param($wb) $pt = Report $wb @('Region') @('Product') @(); [void](Value $pt 'Units' 'Sum' $sum); [void](Value $pt 'Units' 'Number' (-4112)) }
  Case 'values_rows' { param($wb) $pt = Report $wb @('Region') @() @(); [void](Value $pt 'Units' 'Sum' $sum); [void](Value $pt 'Price' 'Mean' (-4106)); $pt.DataPivotField.Orientation = 1 }
  $n = 0
  foreach ($f in -4157, -4112, -4113, -4106, -4139, -4136, -4149, -4155, -4156, -4164, -4165) { $n++; Case "function_$n" { param($wb) $pt = Report $wb @('Region') @() @(); [void](Value $pt 'Price' 'Value' $f) } }
  # Show values as, XlPivotFieldCalculation.
  $shows = @{ percent_total = 8; percent_row = 6; percent_column = 7; percent_of = 3; difference = 2; percent_difference = 4; running = 5; percent_running = 13; rank_up = 14; rank_down = 15; index = 9; percent_parent_row = 10; percent_parent_column = 11; percent_parent = 12 }
  foreach ($key in $shows.Keys | Sort-Object) {
    Case "show_$key" { param($wb)
      $pt = Report $wb @('Region', 'Seller') @('Product') @()
      $d = Value $pt 'Units' 'Sum' $sum
      $d.Calculation = $shows[$key]
      if ($key -in 'percent_of', 'difference', 'percent_difference') { $d.BaseField = 'Region'; $d.BaseItem = 'North' }
      if ($key -in 'running', 'percent_running', 'rank_up', 'rank_down', 'percent_parent') { $d.BaseField = 'Region' }
    }
  }
  # Grouping.
  foreach ($g in @('months', 4), @('quarters', 5), @('years', 6), @('days', 3)) {
    Case "group_$($g[0])" { param($wb) $pt = Report $wb @('Date') @() @(); [void](Value $pt 'Units' 'Sum' $sum); $p = @($false) * 7; $p[$g[1]] = $true; $by = $(if ($g[1] -eq 3) { 7 } else { $no }); [void]$pt.PivotFields('Date').DataRange.Cells.Item(1, 1).Group($true, $true, $by, $p) }
  }
  Case 'group_years_quarters_months' { param($wb) $pt = Report $wb @('Date') @() @(); [void](Value $pt 'Units' 'Sum' $sum); [void]$pt.PivotFields('Date').DataRange.Cells.Item(1, 1).Group($true, $true, $no, @($false, $false, $false, $false, $true, $true, $true)) }
  Case 'group_numbers' { param($wb) $pt = Report $wb @('Units') @() @(); [void](Value $pt 'Price' 'Sum' $sum); [void]$pt.PivotFields('Units').DataRange.Cells.Item(1, 1).Group(0, 20, 5) }
  Case 'group_numbers_auto' { param($wb) $pt = Report $wb @('Units') @() @(); [void](Value $pt 'Price' 'Sum' $sum); [void]$pt.PivotFields('Units').DataRange.Cells.Item(1, 1).Group($true, $true, 4) }
  Case 'group_items' { param($wb) $pt = Report $wb @('Region') @() @(); [void](Value $pt 'Units' 'Sum' $sum); $r = $pt.PivotFields('Region').DataRange; [void]$pt.Parent.Range($r.Cells.Item(1, 1), $r.Cells.Item(2, 1)).Group() }
  # Calculated fields and items.
  Case 'calculated_field' { param($wb) $pt = Report $wb @('Region') @() @(); [void](Value $pt 'Units' 'Sum' $sum); [void]$pt.CalculatedFields().Add('Revenue', '=Units*Price', $true); [void](Value $pt 'Revenue' 'Total' $sum) }
  Case 'calculated_item' { param($wb) $pt = Report $wb @('Region') @() @(); [void](Value $pt 'Units' 'Sum' $sum); [void]$pt.PivotFields('Region').CalculatedItems().Add('Poles', '=North+South', $true) }
  # Filters, XlPivotFilterType.
  Case 'page_one' { param($wb) $pt = Report $wb @('Region') @() @('Product', 'Seller'); [void](Value $pt 'Units' 'Sum' $sum); $pt.PivotFields('Product').CurrentPage = 'Ink' }
  Case 'page_several' { param($wb) $pt = Report $wb @('Region') @() @('Product'); [void](Value $pt 'Units' 'Sum' $sum); $f = $pt.PivotFields('Product'); $f.EnableMultiplePageItems = $true; $f.PivotItems('Cap').Visible = $false }
  Case 'page_over' { param($wb) $pt = Report $wb @('Region') @() @('Product', 'Seller'); [void](Value $pt 'Units' 'Sum' $sum); $pt.PageFieldOrder = 2; $pt.PageFieldWrapCount = 2 }
  Case 'row_hidden_item' { param($wb) $pt = Report $wb @('Region', 'Product') @() @(); [void](Value $pt 'Units' 'Sum' $sum); $pt.PivotFields('Product').PivotItems('Cap').Visible = $false }
  Case 'filter_top3' { param($wb) $pt = Report $wb @('Seller') @() @(); $d = Value $pt 'Units' 'Sum' $sum; [void]$pt.PivotFields('Seller').PivotFilters.Add2(1, $d, 3) }
  Case 'filter_bottom_percent' { param($wb) $pt = Report $wb @('Seller') @() @(); $d = Value $pt 'Units' 'Sum' $sum; [void]$pt.PivotFields('Seller').PivotFilters.Add2(4, $d, 50) }
  Case 'filter_top_sum' { param($wb) $pt = Report $wb @('Seller') @() @(); $d = Value $pt 'Units' 'Sum' $sum; [void]$pt.PivotFields('Seller').PivotFilters.Add2(5, $d, 150) }
  Case 'filter_value_between' { param($wb) $pt = Report $wb @('Seller') @() @(); $d = Value $pt 'Units' 'Sum' $sum; [void]$pt.PivotFields('Seller').PivotFilters.Add2(13, $d, 60, 75) }
  Case 'filter_label_contains' { param($wb) $pt = Report $wb @('Region') @() @(); [void](Value $pt 'Units' 'Sum' $sum); [void]$pt.PivotFields('Region').PivotFilters.Add2(21, $no, 'th') }
  Case 'filter_label_between' { param($wb) $pt = Report $wb @('Region') @() @(); [void](Value $pt 'Units' 'Sum' $sum); [void]$pt.PivotFields('Region').PivotFilters.Add2(27, $no, 'F', 'S') }
  Case 'filter_date_between' { param($wb) $pt = Report $wb @('Date') @() @(); [void](Value $pt 'Units' 'Sum' $sum); [void]$pt.PivotFields('Date').PivotFilters.Add2(35, $no, '2023-06-01', '2023-12-31') }
  # Order, empty cells and collapsed items.
  Case 'sort_descending' { param($wb) $pt = Report $wb @('Region', 'Product') @() @(); [void](Value $pt 'Units' 'Sum' $sum); $pt.PivotFields('Region').AutoSort(2, 'Region') }
  Case 'sort_by_value' { param($wb) $pt = Report $wb @('Region', 'Product') @() @(); [void](Value $pt 'Units' 'Sum' $sum); $pt.PivotFields('Region').AutoSort(2, 'Sum'); $pt.PivotFields('Product').AutoSort(1, 'Sum') }
  Case 'sort_manual' { param($wb) $pt = Report $wb @('Region') @() @(); [void](Value $pt 'Units' 'Sum' $sum); $pt.PivotFields('Region').PivotItems('West').Position = 1 }
  Case 'empty_as_zero' { param($wb) $pt = Report $wb @('Region', 'Seller') @('Product') @(); [void](Value $pt 'Units' 'Sum' $sum); $pt.NullString = '0' }
  Case 'empty_items' { param($wb) $pt = Report $wb @('Region', 'Seller') @() @(); [void](Value $pt 'Units' 'Sum' $sum); $pt.PivotFields('Region').PivotItems('North').Visible = $true; $pt.PivotFields('Seller').ShowAllItems = $true }
  Case 'collapsed' { param($wb) $pt = Report $wb @('Region', 'Product') @() @(); [void](Value $pt 'Units' 'Sum' $sum); $pt.PivotFields('Region').PivotItems('East').ShowDetail = $false }
  Case 'number_formats' { param($wb) $pt = Report $wb @('Date') @() @(); $d = Value $pt 'Price' 'Sum' $sum; $d.NumberFormat = '#,##0.00' }
  Case 'captions' { param($wb) $pt = Report $wb @('Region') @('Product') @(); [void](Value $pt 'Units' 'Sum' $sum); $f = $pt.PivotFields('Region'); $f.PivotItems('North').Caption = 'Top'; $f.Caption = 'Area'; $pt.GrandTotalName = 'All' }
} finally {
  $app.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($app); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
  $log | Add-Content (Join-Path $Out 'answers.txt') -Encoding utf8
}
