# Print icons and data bars in cells of different fonts, alignments and heights, with grid lines. Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $out = [IO.StreamWriter]::new((Join-Path $Folder 'place.tsv'), $false, [Text.UTF8Encoding]::new($false)); $out.NewLine = "`n"
  $book = $excel.Workbooks.Add(); while ($book.Worksheets.Count -lt 3) { [void]$book.Worksheets.Add([Type]::Missing, $book.Worksheets.Item($book.Worksheets.Count)) }
  try {
    $out.WriteLine("build $($excel.Version).$($excel.Build)")
    $sheet = $book.Worksheets.Item(1); $sheet.Name = 'icons'; $row = 0
    function Add-Case([string]$Font, [int]$Size, [int]$Across, [int]$Down, [double]$Height, [int]$Indent) {
      $script:row++; $cell = $sheet.Cells.Item($script:row, 1); $cell.Value2 = [double]$script:row
      $cell.Font.Name = $Font; $cell.Font.Size = $Size; $cell.HorizontalAlignment = $Across; $cell.VerticalAlignment = $Down
      if ($Height) { $sheet.Rows.Item($script:row).RowHeight = $Height }
      if ($Indent) { $cell.IndentLevel = $Indent }
      $script:out.WriteLine("icons`t$($script:row)`t$Font`t$Size`t$Across`t$Down`t$Height`t$Indent`t$($cell.Height)`t$($cell.Width)")
    }
    foreach ($size in 6, 7, 8, 9, 10, 11, 12, 13, 14, 16, 18, 20, 22, 24, 28, 36, 48) { Add-Case 'Calibri' $size 1 -4107 0 0 }
    foreach ($font in 'Arial', 'Segoe UI', 'Microsoft YaHei') { foreach ($size in 9, 11, 16, 28) { Add-Case $font $size 1 -4107 0 0 } }
    foreach ($down in -4160, -4108, -4107) { Add-Case 'Calibri' 11 1 $down 40 0 }
    foreach ($height in 6, 9, 12, 20) { Add-Case 'Calibri' 11 1 -4107 $height 0 }
    foreach ($across in -4131, -4108, -4152) { Add-Case 'Calibri' 11 $across -4107 0 0 }
    Add-Case 'Calibri' 11 -4131 -4107 0 3; Add-Case 'Calibri' 11 -4152 -4107 0 3
    $last = $row
    foreach ($across in 1, -4131, -4108, -4152) { foreach ($down in -4160, -4108, -4107) { Add-Case 'Calibri' 11 $across $down 30 0 } }
    $sheet.Columns.Item(1).ColumnWidth = 20
    $rule = $sheet.Range("A1:A$last").FormatConditions.AddIconSetCondition(); $rule.IconSet = $book.IconSets.Item(4)
    $rule = $sheet.Range("A$($last + 1):A$row").FormatConditions.AddIconSetCondition(); $rule.IconSet = $book.IconSets.Item(4); $rule.ShowIconOnly = $true
    $out.WriteLine("only`t$($last + 1)")
    # Data bars: one sheet column for each rule and list of values.
    $sheet = $book.Worksheets.Item(2); $sheet.Name = 'bars'
    $sets = @(@(1, 2, 3, 4, 5, 6, 7, 8, 9, 10), @(-10, -5, -2, 0, 1, 2, 5, 10, 15, 20), @(-10, -8, -6, -5, -4, -3, -2, -1.5, -1, -0.5))
    $kinds = 'gradient', 'auto', 'autogradient', 'middle', 'noaxis', 'rtl', 'fixed', 'percent', 'percentile', 'only'
    $column = 0
    foreach ($kind in $kinds) { foreach ($set in 0..2) {
      $column++; for ($r = 1; $r -le 10; $r++) { $sheet.Cells.Item($r, $column).Value2 = [double]$sets[$set][$r - 1] }
      $sheet.Columns.Item($column).ColumnWidth = 10
      $bar = $sheet.Range($sheet.Cells.Item(1, $column), $sheet.Cells.Item(10, $column)).FormatConditions.AddDatabar()
      if ($kind -notin 'gradient', 'autogradient') { $bar.BarFillType = 0 }
      switch ($kind) {
        'auto' { $bar.AxisPosition = 0; $bar.NegativeBarFormat.ColorType = 0; $bar.NegativeBarFormat.Color.Color = 0x0000FF; $bar.AxisColor.Color = 0 }
        'autogradient' { $bar.AxisPosition = 0; $bar.BarBorder.Type = 1; $bar.BarBorder.Color.Color = 0xFF0000; $bar.NegativeBarFormat.ColorType = 0; $bar.NegativeBarFormat.Color.Color = 0x0000FF; $bar.NegativeBarFormat.BorderColorType = 0; $bar.NegativeBarFormat.BorderColor.Color = 0x00FF00 }
        'middle' { $bar.AxisPosition = 1 }
        'noaxis' { $bar.AxisPosition = 2 }
        'rtl' { $bar.AxisPosition = 0; $bar.Direction = -5004 }
        'fixed' { $bar.MinPoint.Modify(0, -4); $bar.MaxPoint.Modify(0, 8) }
        'percent' { $bar.MinPoint.Modify(3, 20); $bar.MaxPoint.Modify(3, 80) }
        'percentile' { $bar.MinPoint.Modify(5, 20); $bar.MaxPoint.Modify(5, 80) }
        'only' { $bar.ShowValue = $false; $bar.PercentMax = 50; $bar.PercentMin = 10 }
      }
      $out.WriteLine("bars`	$column`	$kind`	$set`	$($sheet.Cells.Item(1, $column).Width)`	$($sheet.Cells.Item(1, 1).Height)")
    } }
    # One bar over the whole of cells with other sizes.
    $sheet = $book.Worksheets.Item(3); $sheet.Name = 'sizes'
    foreach ($r in 1..5) { $sheet.Rows.Item($r).RowHeight = @(8, 14, 20, 40, 80)[$r - 1]; foreach ($c in 1..4) { $sheet.Columns.Item($c).ColumnWidth = @(3, 10, 20, 40)[$c - 1]; $sheet.Cells.Item($r, $c).Value2 = [double]1 } }
    $bar = $sheet.Range('A1:D5').FormatConditions.AddDatabar(); $bar.BarFillType = 0; $bar.MinPoint.Modify(0, 0); $bar.MaxPoint.Modify(0, 1)
    foreach ($r in 1..5) { foreach ($c in 1..4) { $cell = $sheet.Cells.Item($r, $c); $out.WriteLine("sizes`	$r`	$c`	$($cell.Left)`	$($cell.Top)`	$($cell.Width)`	$($cell.Height)") } }
    $book.Worksheets.Item(1).PageSetup.PrintGridlines = $true
    foreach ($i in 1, 2, 3) { $book.Worksheets.Item($i).PageSetup.Orientation = 2 }
    $book.SaveAs((Join-Path $Folder 'place.xlsx'), 51); $book.ExportAsFixedFormat(0, (Join-Path $Folder 'place.pdf')); $book.Close($false)
  } finally { $out.Dispose() }
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
