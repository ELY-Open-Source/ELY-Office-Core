# Row heights and baselines on paper: filled rows with one font each, in workbooks with different default fonts.
# excel_rows.py reads the prints. Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
$fonts = 'Calibri', 'Arial', 'Times New Roman', 'Courier New', 'Segoe UI', 'Cambria', 'Verdana', 'Microsoft YaHei', 'SimSun', 'DengXian', 'Aptos Narrow', 'Georgia', 'Tahoma', 'Consolas'
$sizes = 6, 8, 9, 10, 11, 12, 14, 16, 18, 20, 24, 28, 36, 48
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $out = [IO.StreamWriter]::new((Join-Path $Folder 'rows.tsv'), $false, [Text.UTF8Encoding]::new($false)); $out.NewLine = "`n"
  try {
    $out.WriteLine("build $($excel.Version).$($excel.Build)")
    foreach ($plain in @(@('Calibri', 11), @('Arial', 10), @('SimSun', 11), @('DengXian', 11))) {
      $book = $excel.Workbooks.Add(); $style = $book.Styles.Item('Normal'); $style.Font.Name = $plain[0]; $style.Font.Size = $plain[1]
      $sheet = $book.Worksheets.Item(1); $sheet.Columns.Item(1).ColumnWidth = 60; $row = 0
      $cases = foreach ($font in $fonts) { foreach ($size in $sizes) { , @($font, $size, '', 0, -4107, 0) } }
      # Two fonts in one row, then fixed heights with every vertical alignment.
      $cases += foreach ($pair in @(@('Arial', 20, 'Segoe UI', 14), @('Calibri', 8, 'Courier New', 20), @('SimSun', 16, 'Calibri', 16), @('Microsoft YaHei', 10, 'Arial', 14))) { , @($pair[0], $pair[1], $pair[2], $pair[3], -4107, 0) }
      $cases += foreach ($down in -4160, -4108, -4107) { foreach ($height in 10, 30, 60) { foreach ($size in 11, 24) { , @('Calibri', $size, '', 0, $down, $height) } } }
      foreach ($case in $cases) {
        $row++; $cell = $sheet.Cells.Item($row, 1); $cell.Formula = "Hg$row"; $cell.Font.Name = $case[0]; $cell.Font.Size = [double]$case[1]; $cell.VerticalAlignment = $case[4]
        if ($case[2] -ne '') { $second = $sheet.Cells.Item($row, 2); $second.Formula = "x$row"; $second.Font.Name = $case[2]; $second.Font.Size = [double]$case[3] }
        if ($case[5]) { $sheet.Rows.Item($row).RowHeight = [double]$case[5] }
        $cell.Interior.Color = $(if ($row % 2) { 0xF0F0F0 } else { 0xE0FFE0 })
      }
      $name = "rows-$($plain[0] -replace ' ', '')-$($plain[1])"
      $sheet.PageSetup.Zoom = 100
      for ($r = 1; $r -le $row; $r++) { $case = $cases[$r - 1]; $out.WriteLine("$name`t$($plain[0])`t$($plain[1])`t$r`t$($case -join "`t")`t$($sheet.Rows.Item($r).RowHeight)") }
      $book.SaveAs((Join-Path $Folder "$name.xlsx"), 51); $book.ExportAsFixedFormat(0, (Join-Path $Folder "$name.pdf")); $book.Close($false)
    }
  } finally { $out.Dispose() }
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
