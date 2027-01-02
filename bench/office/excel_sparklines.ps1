# Sparklines of every type and setting over the same numbers, as Excel prints them. Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $book = $excel.Workbooks.Add(); $sheet = $book.Worksheets.Item(1); $sheet.Name = 'Spark'
  $font = $book.Styles.Item('Normal').Font; $font.Name = 'Arial'; $font.Size = 10
  $data = $book.Worksheets.Add([Type]::Missing, $sheet); $data.Name = 'Data'
  $sets = @(
    @(3, 7, 2, 9, 5, 6), @(-3, 4, -1, 6, 0, 2), @(5, 5, 5, 5), @(8), @(1, 2, $null, 4, 8), @(-5, -2, -9), @(1, 'text', 3, 9), @(0, 0, 4),
    (1..40 | ForEach-Object { [math]::Round(50 + 40 * [math]::Sin($_ / 3), 2) }), @(1e-3, 2e-3, 1.5e-3), @(10, 20, 30, 40, 50),
    @(9, 4, -3, 5, -6), @(-4, -4, -4), @(0, 0, 0), @(2, 'true', 6, 4), @(2, 'error', 6, 4), @(2, 9, 6, 4))
  # PowerShell keeps one type for each COM property, so the text goes another way than the numbers.
  for ($r = 0; $r -lt $sets.Count; $r++) {
    for ($c = 0; $c -lt $sets[$r].Count; $c++) {
      $value = $sets[$r][$c]
      if ($value -in 'true', 'error') { $data.Cells.Item($r + 1, $c + 1).Formula = @{ true = '=TRUE()'; error = '=NA()' }[$value] }
      elseif ($value -is [string]) { [void][__ComObject].InvokeMember('Value2', 'SetProperty', $null, $data.Cells.Item($r + 1, $c + 1), @($value)) }
      elseif ($null -ne $value) { $data.Cells.Item($r + 1, $c + 1).Value2 = [double]$value }
    }
  }
  $lines = @("build $($excel.Version).$($excel.Build)", "row`ttype`tset`tchange")
  $script:row = 0
  function Add-Spark([int]$type, [int]$set, [string]$note, [scriptblock]$change) {
    $script:row++
    $cell = $sheet.Cells.Item($script:row, 2)
    $last = $data.Cells.Item($set, [math]::Max(1, $sets[$set - 1].Count)).Address($false, $false)
    $group = $cell.SparklineGroups.Add($type, "Data!A${set}:$last")
    if ($change) { & $change $group $cell }
    $script:lines += "$($script:row)`t$type`t$set`t$note"
  }
  # 1 line, 2 column, 3 win or loss
  foreach ($type in 1..3) { foreach ($set in 1..11) { Add-Spark $type $set 'plain' $null } }
  foreach ($type in 1..3) {
    Add-Spark $type 2 'axis' { param($g) $g.Axes.Horizontal.Axis.Visible = $true }
    Add-Spark $type 1 'high low' { param($g) $g.Points.Highpoint.Visible = $true; $g.Points.Lowpoint.Visible = $true; $g.Points.Highpoint.Color.Color = 255; $g.Points.Lowpoint.Color.Color = 65280 }
    Add-Spark $type 2 'first last negative' { param($g) $g.Points.Firstpoint.Visible = $true; $g.Points.Lastpoint.Visible = $true; $g.Points.Negative.Visible = $true; $g.Points.Firstpoint.Color.Color = 255; $g.Points.Lastpoint.Color.Color = 65280; $g.Points.Negative.Color.Color = 16711935 }
    Add-Spark $type 5 'zero' { param($g) $g.DisplayBlanksAs = 2 }
    Add-Spark $type 5 'span' { param($g) $g.DisplayBlanksAs = 3 }
    Add-Spark $type 1 'from zero' { param($g) $g.Axes.Vertical.MinScaleType = 3; $g.Axes.Vertical.CustomMinScaleValue = [double]0; $g.Axes.Vertical.MaxScaleType = 3; $g.Axes.Vertical.CustomMaxScaleValue = [double]20 }
    Add-Spark $type 1 'cut' { param($g) $g.Axes.Vertical.MinScaleType = 3; $g.Axes.Vertical.CustomMinScaleValue = [double]4; $g.Axes.Vertical.MaxScaleType = 3; $g.Axes.Vertical.CustomMaxScaleValue = [double]6 }
    Add-Spark $type 1 'backward' { param($g) $g.Axes.Horizontal.RightToLeftPlotOrder = $true }
    Add-Spark $type 1 'high row' { param($g, $c) $c.RowHeight = [double]60 }
    Add-Spark $type 1 'low row' { param($g, $c) $c.RowHeight = [double]6 }
    Add-Spark $type 1 'red' { param($g) $g.SeriesColor.Color = 255 }
  }
  Add-Spark 1 1 'markers' { param($g) $g.Points.Markers.Visible = $true; $g.Points.Markers.Color.Color = 255 }
  foreach ($weight in 0.25, 1.5, 3, 6) { Add-Spark 1 1 "weight $weight" ([scriptblock]::Create("param(`$g) `$g.LineWeight = [double]$weight; `$g.Points.Markers.Visible = `$true")) }
  foreach ($type in 1..3) {
    foreach ($set in 13..16) { Add-Spark $type $set 'plain' $null }
    Add-Spark $type 12 'all points' {
      param($g)
      $color = 255, 65280, 16711680, 65535, 16711935, 16776960
      $points = $g.Points.Highpoint, $g.Points.Lowpoint, $g.Points.Firstpoint, $g.Points.Lastpoint, $g.Points.Negative, $g.Points.Markers
      for ($i = 0; $i -lt 6; $i++) { $points[$i].Visible = $true; $points[$i].Color.Color = $color[$i] }
    }
    Add-Spark $type 12 'first last negative markers' {
      param($g)
      $color = 16711680, 65535, 16711935, 16776960
      $points = $g.Points.Firstpoint, $g.Points.Lastpoint, $g.Points.Negative, $g.Points.Markers
      for ($i = 0; $i -lt 4; $i++) { $points[$i].Visible = $true; $points[$i].Color.Color = $color[$i] }
    }
  }
  foreach ($weight in 0.5, 1, 1.25, 2, 2.25, 2.5, 4, 5, 8) { Add-Spark 1 1 "weight $weight" ([scriptblock]::Create("param(`$g) `$g.LineWeight = [double]$weight; `$g.Points.Markers.Visible = `$true")) }
  # Two sparklines of one group share a scale.
  $script:row++; $group = $sheet.Range("B$($script:row):B$($script:row + 1)").SparklineGroups.Add(2, 'Data!A1:E2')
  $group.Axes.Vertical.MinScaleType = 1; $group.Axes.Vertical.MaxScaleType = 1; $lines += "$($script:row)`t2`t1`tgroup"; $script:row++; $lines += "$($script:row)`t2`t2`tgroup"
  $sheet.Range("A1:C$($script:row)").Borders.LineStyle = 1; $sheet.Range("A1:C$($script:row)").Borders.Color = 12632256
  for ($r = 1; $r -le $script:row; $r++) { $sheet.Cells.Item($r, 1).Value2 = [double]$r }
  $sheet.Columns.Item(2).ColumnWidth = [double]20
  $sheet.PageSetup.Zoom = 100
  # Hidden cells leave their places, unless the group shows them. The column lies on a sheet of its own to hide nothing else.
  $other = $book.Worksheets.Add([Type]::Missing, $data); $other.Name = 'Hidden'
  foreach ($c in 1..5) { $other.Cells.Item(1, $c).Value2 = [double](3, 8, 2, 9, 5)[$c - 1] }
  $other.Columns.Item(2).Hidden = $true
  foreach ($shown in $false, $true) {
    $script:row++; $group = $sheet.Cells.Item($script:row, 2).SparklineGroups.Add(2, 'Hidden!A1:E1'); $group.DisplayHidden = $shown
    $lines += "$($script:row)`t2`thidden`t$shown"
  }
  $book.SaveAs((Join-Path $Folder 'sparklines.xlsx'), 51)
  $sheet.ExportAsFixedFormat(0, (Join-Path $Folder 'sparklines.pdf'))
  $book.Close($false)
  [IO.File]::WriteAllLines((Join-Path $Folder 'sparklines.tsv'), $lines)
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
