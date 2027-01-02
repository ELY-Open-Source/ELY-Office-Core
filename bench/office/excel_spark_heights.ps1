# Sparklines in rows of many heights, as Excel prints them. Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $book = $excel.Workbooks.Add(); $sheet = $book.Worksheets.Item(1); $sheet.Name = 'Spark'
  $font = $book.Styles.Item('Normal').Font; $font.Name = 'Arial'; $font.Size = 10
  $data = $book.Worksheets.Add([Type]::Missing, $sheet); $data.Name = 'Data'
  $sets = @(@(3, 7, 2, 9, 5, 6), @(-3, 4, -1, 6, 0, 2), @(-5, -2, -9, -4, -7, -3), @(10, 20, 30, 40, 50, 15), @(4, 0, 9, 2, 6, 3),
    @(3, 7, 2, 9, 5, 6), @(5, 8, 4, 12, 6, 10))
  for ($r = 0; $r -lt $sets.Count; $r++) {
    for ($c = 0; $c -lt 6; $c++) { $data.Cells.Item($r + 1, $c + 1).Value2 = [double]$sets[$r][$c] }
  }
  $lines = @("row`ttype`tset`theight`tlow`thigh"); $row = 0
  foreach ($height in 6, 9, 12.75, 18, 24, 30, 45, 60, 75, 90, 120, 200) {
    foreach ($type in 1, 2) { foreach ($set in 1..4) {
      $row++; $cell = $sheet.Cells.Item($row, 2); $cell.RowHeight = [double]$height
      [void]$cell.SparklineGroups.Add($type, "Data!A${set}:F$set")
      $lines += "$row`t$type`t$set`t$([double]$cell.RowHeight)`town`town"
    } }
  }
  # Limits of their own, and two sparklines that share them.
  foreach ($type in 1, 2) {
    foreach ($case in @(1, 1, 'own'), @(1, 2, 'own'), @(1, 'own', 12), @(1, 1, 12), @(3, 'own', -1), @(3, -12, 'own'), @(5, 'own', 'own')) {
      $row++; $cell = $sheet.Cells.Item($row, 2); $cell.RowHeight = [double]120
      $set, $low, $high = $case
      $axis = $cell.SparklineGroups.Add($type, "Data!A${set}:F$set").Axes.Vertical
      if ($low -isnot [string]) { $axis.MinScaleType = 3; $axis.CustomMinScaleValue = [double]$low }
      if ($high -isnot [string]) { $axis.MaxScaleType = 3; $axis.CustomMaxScaleValue = [double]$high }
      $lines += "$row`t$type`t$set`t120`t$low`t$high"
    }
    $row++; $both = $sheet.Range("B${row}:B$($row + 1)"); $both.RowHeight = [double]120
    $group = $both.SparklineGroups.Add($type, 'Data!A4:F5'); $group.Axes.Vertical.MinScaleType = 1; $group.Axes.Vertical.MaxScaleType = 1
    $lines += "$row`t$type`t4`t120`t0`t50"; $row++; $lines += "$row`t$type`t5`t120`t0`t50"
    $row++; $both = $sheet.Range("B${row}:B$($row + 1)"); $both.RowHeight = [double]120
    $group = $both.SparklineGroups.Add($type, 'Data!A6:F7'); $group.Axes.Vertical.MinScaleType = 1; $group.Axes.Vertical.MaxScaleType = 1
    $lines += "$row`t$type`t6`t120`tshared`tshared"; $row++; $lines += "$row`t$type`t7`t120`tshared`tshared"
  }
  $sheet.Columns.Item(2).ColumnWidth = [double]20
  $sheet.PageSetup.Zoom = 100
  $book.SaveAs((Join-Path $Folder 'heights.xlsx'), 51)
  $sheet.ExportAsFixedFormat(0, (Join-Path $Folder 'heights.pdf'))
  $book.Close($false)
  [IO.File]::WriteAllLines((Join-Path $Folder 'heights.tsv'), $lines)
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
