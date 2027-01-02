# Sorted groups of pivot tables, a group made by hand without its source field, and counts over errors.
param([string]$Out)
$ErrorActionPreference = 'Stop'
$Out = (Resolve-Path $Out).Path
$app = New-Object -ComObject Excel.Application
try {
  $app.Visible = $false; $app.DisplayAlerts = $false
  "build $($app.Version).$($app.Build)"; $no = [Type]::Missing
  function Report($wb, $values) {
    $ws = $wb.Worksheets.Item(1); $ws.Name = 'Data'; $c = 1; $r = 2
    foreach ($h in 'Flag', 'Units', 'Kind', 'Size', 'Mark') { $ws.Cells.Item(1, $c).Formula = $h; $c++ }
    foreach ($x in $values) {
      $ws.Cells.Item($r, 1).Formula = [Convert]::ToString($x, [cultureinfo]::InvariantCulture)
      if ($x -is [int] -and $x -gt 40000) { $ws.Cells.Item($r, 1).NumberFormat = 'yyyy-mm-dd' }
      $ws.Cells.Item($r, 2).Formula = [string]($r - 1); $ws.Cells.Item($r, 3).Formula = ('a', 'b')[$r % 2]; $ws.Cells.Item($r, 4).Formula = ('k', 'l', 'm')[$r % 3]
      $ws.Cells.Item($r, 5).Formula = ('5', '=NA()', 'x', '=1/0', '', '7')[$r % 6]; $r++
    }
    $wb.Worksheets.Add().Name = 'Report'
    $wb.PivotCaches().Create(1, "'Data'!R1C1:R$($r - 1)C5").CreatePivotTable("'Report'!R4C1", 'One')
  }
  $numbers = 1, 4, 7.5, 12, 15, 19; $days = 45000, 45040, 45400, 45800, 46000, 46020; $names = 'Pen', 'Ink', 'Cap', 'Pen', 'Ink', 'Cap'
  function New-Groups($pt, $first, $last, $step, $parts) { $pt.PivotFields('Flag').Orientation = 1; [void]$pt.AddDataField($pt.PivotFields('Units'), 'Sum', -4157); $cell = $pt.PivotFields('Flag').DataRange.Cells.Item(1); if ($parts) { [void]$cell.Group($true, $true, $step, [bool[]]$parts) } else { [void]$cell.Group($first, $last, $step) }; @($pt.RowFields() | ForEach-Object { $_ })[0] }
  $f = $false; $t = $true
  $cases = [ordered]@{
    order_numbers_up = { param($wb) $g = New-Groups (Report $wb $numbers) 1 20 5; $g.AutoSort(1, $g.Name) }
    order_numbers_down = { param($wb) $g = New-Groups (Report $wb $numbers) 1 20 5; $g.AutoSort(2, $g.Name) }
    order_negative_up = { param($wb) $g = New-Groups (Report $wb (-12, -7, -3, 0, 4, 9)) -15 10 5; $g.AutoSort(1, $g.Name) }
    order_hundreds_up = { param($wb) $g = New-Groups (Report $wb (5, 95, 105, 250, 999, 1500)) 0 1600 100; $g.AutoSort(1, $g.Name) }
    order_months_down = { param($wb) $g = New-Groups (Report $wb $days) 0 0 $no @($f, $f, $f, $f, $t, $f, $f); $g.AutoSort(2, $g.Name) }
    order_quarters_down = { param($wb) $g = New-Groups (Report $wb $days) 0 0 $no @($f, $f, $f, $f, $f, $t, $f); $g.AutoSort(2, $g.Name) }
    order_years_down = { param($wb) $g = New-Groups (Report $wb $days) 0 0 $no @($f, $f, $f, $f, $f, $f, $t); $g.AutoSort(2, $g.Name) }
    order_days_up = { param($wb) $g = New-Groups (Report $wb $days) 0 0 1 @($f, $f, $f, $t, $f, $f, $f); $g.AutoSort(1, $g.Name) }
    order_days_down = { param($wb) $g = New-Groups (Report $wb $days) 0 0 1 @($f, $f, $f, $t, $f, $f, $f); $g.AutoSort(2, $g.Name) }
    order_hand_alone = { param($wb) $pt = Report $wb $names; $x = $pt.PivotFields('Flag'); $x.Orientation = 1; [void]$pt.AddDataField($pt.PivotFields('Units'), 'Sum', -4157); [void]$app.Union($x.PivotItems('Pen').LabelRange, $x.PivotItems('Cap').LabelRange).Group(); $pt.PivotFields('Flag').Orientation = 0 }
    count_errors = { param($wb) $pt = Report $wb ($names + $names); $pt.PivotFields('Kind').Orientation = 1; $pt.PivotFields('Size').Orientation = 2; [void]$pt.AddDataField($pt.PivotFields('Mark'), 'Number', -4112); [void]$pt.AddDataField($pt.PivotFields('Units'), 'Sum', -4157) }
    count_errors_inner = { param($wb) $pt = Report $wb ($names + $names); $pt.PivotFields('Kind').Orientation = 1; $pt.PivotFields('Size').Orientation = 1; [void]$pt.AddDataField($pt.PivotFields('Mark'), 'Number', -4112); [void]$pt.AddDataField($pt.PivotFields('Units'), 'Sum', -4157) }
    count_errors_alone = { param($wb) $pt = Report $wb ($names + $names); $pt.PivotFields('Kind').Orientation = 1; $pt.PivotFields('Size').Orientation = 1; [void]$pt.AddDataField($pt.PivotFields('Mark'), 'Number', -4112) }
    count_errors_closed = { param($wb) $pt = Report $wb ($names + $names); $pt.PivotFields('Kind').Orientation = 1; $pt.PivotFields('Size').Orientation = 1; [void]$pt.AddDataField($pt.PivotFields('Mark'), 'Number', -4112); [void]$pt.AddDataField($pt.PivotFields('Units'), 'Sum', -4157); $pt.PivotFields('Kind').PivotItems('b').ShowDetail = $false }
  }
  foreach ($name in $cases.Keys) {
    $wb = $app.Workbooks.Add()
    try {
      [void](& $cases[$name] $wb); $c = $wb.Worksheets.Item('Report').PivotTables(1).TableRange1
      "$name | " + ((1..$c.Rows.Count | ForEach-Object { $row = $_; (1..$c.Columns.Count | ForEach-Object { $c.Cells.Item($row, $_).Text }) -join ',' }) -join ' / ')
      $wb.RemovePersonalInformation = $true; $wb.SaveAs((Join-Path $Out "$name.xlsx"), 51)
    } catch { "FAILED $name : $($_.Exception.Message)" }
    $wb.Close($false)
  }
} finally { $app.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($app) }
