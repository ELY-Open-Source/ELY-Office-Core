# Texts turned by 90 degrees at both edges of their cells in several fonts, sizes and scales. Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $book = $excel.Workbooks.Add(); $sheet = $book.Worksheets.Item(1); $font = $book.Styles.Item('Normal').Font; $font.Name = 'Arial'; $font.Size = [double]10
  $lines = @("row`tcolumn`ttext`tfont`tsize`tturn`thorizontal`tvertical"); $row = 1
  foreach ($name in 'Arial', 'Calibri', 'Times New Roman') { foreach ($size in 8, 10, 14, 20) { foreach ($turn in 90, -90) {
    $row++; $column = 1
    foreach ($place in @(-4131, -4160), @(-4152, -4107), @(-4108, -4108)) {
      $column++; $cell = $sheet.Cells.Item($row, $column); $text = "T$(1000 + 10 * $row + $column)"; $cell.Value2 = $text; $cell.Font.Name = $name; $cell.Font.Size = [double]$size
      $cell.Orientation = $turn; $cell.HorizontalAlignment = $place[0]; $cell.VerticalAlignment = $place[1]; $lines += "$row`t$column`t$text`t$name`t$size`t$turn`t$($place[0])`t$($place[1])"
    }
  } } }
  $sheet.Range("A1:A$row").Borders.LineStyle = 1; $sheet.Range('A1:D1').Borders.LineStyle = 1
  $sheet.Range("A2:A$row").RowHeight = [double]75; $sheet.Range('A:A').ColumnWidth = [double]3; $sheet.Range('B:D').ColumnWidth = [double]12
  $page = $sheet.PageSetup; $page.PrintTitleRows = '$1:$1'
  $book.SaveAs((Join-Path $Folder 'turned_scale.xlsx'), 51); [IO.File]::WriteAllLines((Join-Path $Folder 'turned_scale.tsv'), $lines)
  foreach ($zoom in 100, 50, 60, 75, 90, 110, 130, 150) { $page.Zoom = [int]$zoom; $book.ExportAsFixedFormat(0, (Join-Path $Folder "turned_scale-$zoom.pdf")) }
  $book.Close($false)
} finally { $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
