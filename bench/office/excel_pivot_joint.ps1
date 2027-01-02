# Two reports on one cache. A group or calculated field is changed in the first one only. Before (-Before) and after that change.
param([string]$Out, [string[]]$Only, [switch]$Before)
$ErrorActionPreference = 'Stop'
$app = New-Object -ComObject Excel.Application
try {
  $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.AskToUpdateLinks = $false
  "build $($app.Version).$($app.Build)"
  $regions = 'North', 'South', 'East', 'West'; $products = 'Pen', 'Ink', 'Cap'
  function Book($wb) {
    $ws = $wb.Worksheets.Item(1); $ws.Name = 'Data'; $c = 1
    foreach ($h in 'Region', 'Product', 'Date', 'Units', 'Price') { $ws.Cells.Item(1, $c).Formula = $h; $c++ }
    for ($i = 0; $i -lt 16; $i++) {
      $line = $regions[($i * 7) % 4], $products[($i * 5) % 3], (45000 + $i * 37), (1 + ($i * 11) % 17), (2.5 + ($i * 13) % 9)
      for ($c = 0; $c -lt 5; $c++) { $ws.Cells.Item($i + 2, $c + 1).Formula = [Convert]::ToString($line[$c], [cultureinfo]::InvariantCulture) }
    }
    $ws.Range('C2:C17').NumberFormat = 'yyyy-mm-dd'
    $wb.Worksheets.Add().Name = 'Second'; $wb.Worksheets.Add().Name = 'Report'
  }
  function Report($wb, $cache, $sheet, $name, [string[]]$rows, [string[]]$columns, [string[]]$pages) {
    $pt = $cache.CreatePivotTable("'$sheet'!R4C1", $name)
    foreach ($f in $rows) { if ($f) { $x = $pt.PivotFields($f); $x.Orientation = 1; $x.Position = [array]::IndexOf($rows, $f) + 1 } }
    foreach ($f in $columns) { if ($f) { $pt.PivotFields($f).Orientation = 2 } }
    foreach ($f in $pages) { if ($f) { $pt.PivotFields($f).Orientation = 3 } }
    [void]$pt.AddDataField($pt.PivotFields('Units'), 'Sum', -4157)
    return $pt
  }
  function Pair($wb, [string[]]$rows, [string[]]$others, [string[]]$columns = @(), [string[]]$pages = @()) {
    Book $wb; $cache = $wb.PivotCaches().Create(1, "'Data'!R1C1:R17C5")
    $a = Report $wb $cache 'Report' 'One' $rows @() @()
    $b = Report $wb $cache 'Second' 'Two' $others $columns $pages
    return $a, $b
  }
  function Months($pt, $field, [bool[]]$periods) { $pt.PivotFields($field).DataRange.Cells.Item(1, 1).Group($true, $true, 1, $periods) | Out-Null }
  $month = [bool[]]($false, $false, $false, $false, $true, $false, $false); $both = [bool[]]($false, $false, $false, $false, $true, $false, $true); $quarter = [bool[]]($false, $false, $false, $false, $false, $true, $false)
  function Regions($pt) { $r = $pt.PivotFields('Region').DataRange; [void]$app.Union($r.Cells.Item(1, 1), $r.Cells.Item(2, 1)).Group() }
  function Table($pt) {
    $area = $pt.TableRange2
    "  $($pt.Name) $($area.Address($false, $false)) cache $($pt.CacheIndex) rows $((@($pt.RowFields()) | ForEach-Object { $_.Name }) -join ',') all $((@($pt.PivotFields()) | ForEach-Object { $_.Name }) -join ',')"
    for ($r = 1; $r -le $area.Rows.Count; $r++) { '    ' + ((1..$area.Columns.Count | ForEach-Object { $v = $area.Cells.Item($r, $_).Value2; if ($null -eq $v) { '_' } else { $v } }) -join '|') }
  }
  function Case($name, [scriptblock]$make, [scriptblock]$change) {
    if ($Only -and $name -notin $Only) { return }
    $wb = $app.Workbooks.Add()
    try {
      $name
      $pair = & $make $wb; $a = $pair[-2]; $b = $pair[-1]
      if (-not $Before) { try { & $change $a $b } catch { "  refused: $($_.Exception.Message)" } }
      foreach ($sheet in 'Report', 'Second') { foreach ($pt in $wb.Worksheets.Item($sheet).PivotTables()) { Table $pt } }
      $wb.RemovePersonalInformation = $true
      $wb.SaveAs((Join-Path $Out "$name.xlsx"), 51)
    } catch { "FAILED $name : $($_.Exception.Message)" }
    $wb.Close($false)
  }
  Case 'joint_months' { param($wb) Pair $wb 'Date' 'Date' } { param($a, $b) Months $a 'Date' $month }
  Case 'joint_months_years' { param($wb) Pair $wb 'Date' 'Date' } { param($a, $b) Months $a 'Date' $both }
  Case 'joint_months_columns' { param($wb) Pair $wb 'Date' 'Region' 'Date' } { param($a, $b) Months $a 'Date' $month }
  Case 'joint_months_page' { param($wb) Pair $wb 'Date' 'Region' @() 'Date' } { param($a, $b) Months $a 'Date' $month }
  Case 'joint_months_page_one' { param($wb) $p = Pair $wb 'Date' 'Region' @() 'Date'; $f = $p[-1].PivotFields('Date'); $f.CurrentPage = $f.PivotItems(3).Name; $p } { param($a, $b) Months $a 'Date' $month }
  Case 'joint_months_absent' { param($wb) Pair $wb 'Date' 'Region' } { param($a, $b) Months $a 'Date' $month }
  Case 'joint_months_hidden' { param($wb) $p = Pair $wb 'Date' 'Date'; $p[-1].PivotFields('Date').PivotItems(2).Visible = $false; $p } { param($a, $b) Months $a 'Date' $month }
  Case 'joint_numbers' { param($wb) Pair $wb 'Price' 'Price' } { param($a, $b) [void]$a.PivotFields('Price').DataRange.Cells.Item(1, 1).Group(2, 12, 5) }
  Case 'joint_items' { param($wb) Pair $wb 'Region' 'Region' } { param($a, $b) Regions $a }
  Case 'joint_items_absent' { param($wb) Pair $wb 'Region' 'Product' } { param($a, $b) Regions $a }
  Case 'joint_regroup' { param($wb) $p = Pair $wb 'Date' 'Date'; Months $p[-2] 'Date' $month; $p } { param($a, $b) Months $a 'Months (Date)' $quarter }
  Case 'joint_years_more' { param($wb) $p = Pair $wb 'Date' 'Date'; Months $p[-2] 'Date' $month; $p } { param($a, $b) Months $a 'Months (Date)' $both }
  Case 'joint_ungroup' { param($wb) $p = Pair $wb 'Date' 'Date'; Months $p[-2] 'Date' $month; $p } { param($a, $b) [void]$a.PivotFields('Months (Date)').DataRange.Cells.Item(1, 1).Ungroup() }
  Case 'joint_ungroup_years' { param($wb) $p = Pair $wb 'Date' 'Date'; Months $p[-2] 'Date' $both; $y = @($p[-2].PivotFields() | Where-Object { $_.Name -like 'Years*' })[0].Name; $p[-1].PivotFields($y).Orientation = 1; $p[-1].PivotFields($y).Position = 1; $p } { param($a, $b) $y = @($a.PivotFields() | Where-Object { $_.Name -like 'Years*' })[0]; [void]$y.DataRange.Cells.Item(1, 1).Ungroup() }
  Case 'joint_ungroup_items' { param($wb) $p = Pair $wb 'Region' 'Region'; Regions $p[-2]; $p[-1].PivotFields('Region2').Orientation = 1; $p[-1].PivotFields('Region2').Position = 1; $p } { param($a, $b) [void]$a.PivotFields('Region2').DataRange.Cells.Item(1, 1).Ungroup() }
  Case 'joint_rename_group' { param($wb) $p = Pair $wb 'Region' 'Region'; Regions $p[-2]; $p[-1].PivotFields('Region2').Orientation = 1; $p[-1].PivotFields('Region2').Position = 1; $p } { param($a, $b) $a.PivotFields('Region2').PivotItems('Group1').Caption = 'Coast' }
  # Both reports show the months only.
  function Twins($wb) { $p = Pair $wb 'Date' 'Date'; Months $p[-2] 'Date' $month; $p[-1].PivotFields('Date').Orientation = 0; return $p }
  Case 'joint_twins_ungroup' { param($wb) Twins $wb } { param($a, $b) [void]$a.PivotFields('Months (Date)').DataRange.Cells.Item(1, 1).Ungroup() }
  Case 'joint_twins_regroup' { param($wb) Twins $wb } { param($a, $b) Months $a 'Months (Date)' $quarter }
  Case 'joint_twins_more' { param($wb) Twins $wb } { param($a, $b) Months $a 'Months (Date)' $both }
  Case 'joint_months_tabular' { param($wb) $p = Pair $wb 'Date' @('Region', 'Date'); $p[-1].RowAxisLayout(1); $p } { param($a, $b) Months $a 'Date' $month }
  Case 'joint_twins_limit' { param($wb) $p = Twins $wb; $f = $p[-1].PivotFields('Months (Date)'); $f.PivotItems('Feb').Visible = $false; $p } { param($a, $b) Months $a 'Months (Date)' $both }
  Case 'joint_field_add' { param($wb) Pair $wb 'Region' 'Region' } { param($a, $b) [void]$a.CalculatedFields().Add('Sales', '=Units*Price', $true); [void]$a.AddDataField($a.PivotFields('Sales'), 'Made', -4157) }
  Case 'joint_field_change' { param($wb) $p = Pair $wb 'Region' 'Region'; [void]$p[-2].CalculatedFields().Add('Sales', '=Units*Price', $true); foreach ($t in $p[-2], $p[-1]) { [void]$t.AddDataField($t.PivotFields('Sales'), 'Made', -4157) }; $p } { param($a, $b) $a.CalculatedFields().Item('Sales').StandardFormula = '=Units+Price' }
  Case 'joint_field_delete' { param($wb) $p = Pair $wb 'Region' 'Region'; [void]$p[-2].CalculatedFields().Add('Sales', '=Units*Price', $true); foreach ($t in $p[-2], $p[-1]) { [void]$t.AddDataField($t.PivotFields('Sales'), 'Made', -4157) }; $p } { param($a, $b) $a.CalculatedFields().Item('Sales').Delete() }
} finally { $app.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($app); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
