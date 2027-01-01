# Label, value, date and top ten filters and sorting by value, before (-Before) and after the source changes.
param([string]$Out, [string[]]$Only, [switch]$Before)
$ErrorActionPreference = 'Stop'
$no = [Type]::Missing
$app = New-Object -ComObject Excel.Application
try {
  $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.AskToUpdateLinks = $false
  "build $($app.Version).$($app.Build)"
  $regions = 'North', 'South', 'East', 'West'; $products = 'Pen', 'Ink', 'Cap'; $sellers = 'Ada', 'Bo', 'Cy', 'Di', 'Ed'
  function Report($wb, [string[]]$rows, [string[]]$columns, [switch]$plain) {
    $ws = $wb.Worksheets.Item(1); $ws.Name = 'Data'; $c = 1
    foreach ($h in 'Region', 'Product', 'Seller', 'Date', 'Units', 'Size') { $ws.Cells.Item(1, $c).Formula = $h; $c++ }
    for ($i = 0; $i -lt 40; $i++) {
      $line = $regions[($i * 7) % 4], $products[($i * 5) % 3], $sellers[($i * 3) % 5], (45000 + $i * 23), (1 + ($i * 11) % 17), (@(2, 10, 9, 100, 25)[($i * 7) % 5])
      for ($c = 0; $c -lt 6; $c++) { $ws.Cells.Item($i + 2, $c + 1).Formula = [string]$line[$c] }
    }
    $ws.Range('D2:D41').NumberFormat = 'yyyy-mm-dd'
    $wb.Worksheets.Add().Name = 'Report'
    $pt = $wb.PivotCaches().Create(1, "'Data'!R1C1:R41C6").CreatePivotTable("'Report'!R1C1", 'Totals')
    foreach ($f in $rows) { $pt.PivotFields($f).Orientation = 1 }
    foreach ($f in $columns) { if ($f) { $pt.PivotFields($f).Orientation = 2 } }
    if (-not $plain) { [void]$pt.AddDataField($pt.PivotFields('Units'), 'Sum', -4157) }
    return $pt
  }
  function Limit($pt, $field, $type, $first = $no, $second = $no, $by = 'Sum') {
    $data = if ($type -le 14) { $pt.DataFields($by) } else { $no }
    [void]$pt.PivotFields($field).PivotFilters.Add2($type, $data, $first, $second)
  }
  function Change($pt, $cells) { if ($Before) { return }; $ws = $pt.Parent.Parent.Worksheets.Item('Data'); foreach ($c in $cells) { $ws.Range($c[0]).Formula = $c[1] }; [void]$pt.RefreshTable() }
  function Case($name, [scriptblock]$body) {
    if ($Only -and $name -notin $Only) { return }
    $wb = $app.Workbooks.Add()
    try {
      $pt = & $body $wb
      "  $(($pt.TableRange1.Value2 | ForEach-Object { if ($null -eq $_) { '_' } else { $_ } }) -join '|')"
      $wb.RemovePersonalInformation = $true
      $wb.SaveAs((Join-Path $Out "$name.xlsx"), 51); "saved $name"
    } catch { "FAILED $name : $($_.Exception.Message)" }
    $wb.Close($false)
  }
  $tie = @(@('E2', '40'), @('E3', '1'))
  Case 'limit_top_inner' { param($wb) $pt = Report $wb 'Region', 'Seller' @(); Limit $pt 'Seller' 1 2; $pt }
  Case 'limit_top_outer' { param($wb) $pt = Report $wb 'Region', 'Seller' @(); Limit $pt 'Region' 1 2; Change $pt $tie; $pt }
  Case 'limit_top_both' { param($wb) $pt = Report $wb 'Region', 'Seller' @(); Limit $pt 'Region' 1 2; $pt.AllowMultipleFilters = $true; Limit $pt 'Seller' 2 1; $pt }
  Case 'limit_top_columns' { param($wb) $pt = Report $wb 'Seller' 'Product'; Limit $pt 'Seller' 1 2; $pt }
  Case 'limit_top_ties' { param($wb) $pt = Report $wb 'Size' @() -plain; [void]$pt.AddDataField($pt.PivotFields('Units'), 'Sum', -4112); Limit $pt 'Size' 1 2; $pt }
  Case 'limit_bottom_ties' { param($wb) $pt = Report $wb 'Size' @() -plain; [void]$pt.AddDataField($pt.PivotFields('Units'), 'Sum', -4112); Limit $pt 'Size' 2 2; $pt }
  Case 'limit_percent' { param($wb) $pt = Report $wb 'Seller' @(); Limit $pt 'Seller' 3 30; $pt }
  Case 'limit_percent_inner' { param($wb) $pt = Report $wb 'Region', 'Seller' @(); Limit $pt 'Seller' 3 40; $pt }
  Case 'limit_sum_bottom' { param($wb) $pt = Report $wb 'Seller' @(); Limit $pt 'Seller' 6 100; $pt }
  Case 'limit_sum_exact' { param($wb) $pt = Report $wb 'Region' @(); Limit $pt 'Region' 5 ([double]$pt.GetPivotData('Sum', 'Region', 'West').Value2); $pt }
  Case 'limit_value_equal' { param($wb) $pt = Report $wb 'Region' @(); Limit $pt 'Region' 7 ([double]$pt.GetPivotData('Sum', 'Region', 'West').Value2); $pt }
  Case 'limit_value_not_between' { param($wb) $pt = Report $wb 'Seller' @(); Limit $pt 'Seller' 14 60 75; $pt }
  Case 'limit_value_above' { param($wb) $pt = Report $wb 'Region', 'Seller' 'Product'; Limit $pt 'Seller' 9 15; Change $pt $tie; $pt }
  Case 'limit_value_below_empty' { param($wb) $pt = Report $wb 'Seller' 'Product'; Limit $pt 'Product' 11 1; $pt }
  Case 'limit_value_column' { param($wb) $pt = Report $wb 'Seller' 'Product'; Limit $pt 'Product' 9 115; $pt }
  Case 'limit_value_second' { param($wb) $pt = Report $wb 'Seller' @(); [void]$pt.AddDataField($pt.PivotFields('Size'), 'Mean', -4106); Limit $pt 'Seller' 9 30 $no 'Mean'; $pt }
  Case 'limit_label_equal' { param($wb) $pt = Report $wb 'Region' @(); Limit $pt 'Region' 15 'north'; $pt }
  Case 'limit_label_not' { param($wb) $pt = Report $wb 'Region' @(); Limit $pt 'Region' 16 'North'; Change $pt @(,@('A2', 'Centre')); $pt }
  Case 'limit_label_begins' { param($wb) $pt = Report $wb 'Region', 'Seller' @(); Limit $pt 'Seller' 17 'b'; $pt }
  Case 'limit_label_not_ends' { param($wb) $pt = Report $wb 'Region' @(); Limit $pt 'Region' 20 'th'; $pt }
  Case 'limit_label_wild' { param($wb) $pt = Report $wb 'Region' @(); Limit $pt 'Region' 15 '?o*th'; $pt }
  Case 'limit_label_not_contains' { param($wb) $pt = Report $wb 'Region' @(); Limit $pt 'Region' 22 'o'; $pt }
  Case 'limit_label_above' { param($wb) $pt = Report $wb 'Region' @(); Limit $pt 'Region' 23 'north'; $pt }
  Case 'limit_label_not_between' { param($wb) $pt = Report $wb 'Region' @(); Limit $pt 'Region' 28 'F' 'S'; $pt }
  Case 'limit_label_number' { param($wb) $pt = Report $wb 'Size' @(); Limit $pt 'Size' 24 '10'; $pt }
  Case 'limit_label_number_begins' { param($wb) $pt = Report $wb 'Size' @(); Limit $pt 'Size' 17 '1'; $pt }
  Case 'limit_date_before' { param($wb) $pt = Report $wb 'Date' @(); Limit $pt 'Date' 31 '2023-06-15'; $pt }
  Case 'limit_date_equal' { param($wb) $pt = Report $wb 'Date' @(); Limit $pt 'Date' 29 '2023-06-15'; $pt }
  Case 'limit_date_from' { param($wb) $pt = Report $wb 'Region', 'Date' @(); Limit $pt 'Date' 34 '2025-06-20'; $pt }
  Case 'limit_date_not_between' { param($wb) $pt = Report $wb 'Date' @(); Limit $pt 'Date' 36 '2023-05-01' '2025-07-13'; $pt }
  Case 'limit_date_quarter' { param($wb) $pt = Report $wb 'Date' @(); Limit $pt 'Date' 55; $pt }
  Case 'limit_date_month' { param($wb) $pt = Report $wb 'Date' @(); Limit $pt 'Date' 61; $pt }
  Case 'limit_and_hidden' { param($wb) $pt = Report $wb 'Region', 'Seller' @(); $pt.AllowMultipleFilters = $true; $pt.PivotFields('Seller').PivotItems('Ed').Visible = $false; Limit $pt 'Seller' 1 2; $pt }
  Case 'limit_label_and_value' { param($wb) $pt = Report $wb 'Region', 'Seller' @(); $pt.AllowMultipleFilters = $true; Limit $pt 'Seller' 18 'D'; Limit $pt 'Seller' 1 1; $pt }
  Case 'limit_page' { param($wb) $pt = Report $wb 'Seller' @(); $pt.PivotFields('Region').Orientation = 3; $pt.PivotFields('Region').CurrentPage = 'East'; Limit $pt 'Seller' 1 2; $pt }
  Case 'sorted_inner' { param($wb) $pt = Report $wb 'Region', 'Seller' @(); $pt.PivotFields('Seller').AutoSort(2, 'Sum'); Change $pt $tie; $pt }
  Case 'sorted_outer' { param($wb) $pt = Report $wb 'Region', 'Seller' 'Product'; $pt.PivotFields('Region').AutoSort(1, 'Sum'); Change $pt $tie; $pt }
  Case 'sorted_ties' { param($wb) $pt = Report $wb 'Size' @() -plain; [void]$pt.AddDataField($pt.PivotFields('Units'), 'Sum', -4112); $pt.PivotFields('Size').AutoSort(2, 'Sum'); $pt }
  Case 'sorted_ties_up' { param($wb) $pt = Report $wb 'Size' @() -plain; [void]$pt.AddDataField($pt.PivotFields('Units'), 'Sum', -4112); $pt.PivotFields('Size').AutoSort(1, 'Sum'); $pt }
  Case 'sorted_columns' { param($wb) $pt = Report $wb 'Seller' 'Product'; $pt.PivotFields('Product').AutoSort(2, 'Sum'); $pt }
  Case 'sorted_by_item' { param($wb) $pt = Report $wb 'Seller' 'Product'; $pt.PivotFields('Seller').AutoSort(2, 'Sum', $pt.PivotColumnAxis.PivotLines(2)); $pt }
  Case 'sorted_empty' { param($wb) $pt = Report $wb 'Region', 'Product', 'Seller' @(); $pt.PivotFields('Seller').AutoSort(1, 'Sum'); Change $pt @(@('E2', 'x'), @('E10', '-5')); $pt }
} finally { $app.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($app); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
