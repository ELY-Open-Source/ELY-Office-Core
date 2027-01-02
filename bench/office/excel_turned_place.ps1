# Turned cells with every alignment, as texts, numbers and two lines, for excel_turned_place.py. Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $book = $excel.Workbooks.Add(); $sheet = $book.Worksheets.Item(1); $font = $book.Styles.Item('Normal').Font; $font.Name = 'Arial'; $font.Size = [double]10
  $lines = @("row`tcolumn`ttext`tkind`tturn`thorizontal`tvertical"); $row = 1
  # General, left, center, right, justified, distributed, filled; then top, center, bottom, justified, distributed.
  foreach ($turn in 90, -90, 45, -45, 30, -60, -4166) { foreach ($vertical in -4160, -4108, -4107, -4130, -4117) { foreach ($kind in 'text', 'number', 'lines') {
    $row++; $column = 1
    foreach ($horizontal in 1, -4131, -4108, -4152, -4130, -4117, 5) {
      $column++; $cell = $sheet.Cells.Item($row, $column); $number = 10000 + 10 * $row + $column
      if ($kind -eq 'number') { $cell.Value2 = [double]$number } elseif ($kind -eq 'text') { $cell.Value2 = "T$number" } else { $cell.Value2 = "T$number`nend"; $cell.WrapText = $true }
      $cell.HorizontalAlignment = $horizontal; $cell.VerticalAlignment = $vertical; $cell.Orientation = $turn
      $lines += "$row`t$column`t$number`t$kind`t$turn`t$horizontal`t$vertical"
    }
  } } }
  # The edges of the cells show in the first row and the first column of each page.
  $sheet.Range("A1:A$row").Borders.LineStyle = 1; $sheet.Range('A1:H1').Borders.LineStyle = 1
  $sheet.Range("A2:A$row").RowHeight = [double]80; $sheet.Range('A:A').ColumnWidth = [double]3; $sheet.Range('B:H').ColumnWidth = [double]12
  $page = $sheet.PageSetup; $page.Orientation = 2; $page.PrintTitleRows = '$1:$1'; $page.PrintTitleColumns = '$A:$A'
  $book.SaveAs((Join-Path $Folder 'turned_place.xlsx'), 51); $book.ExportAsFixedFormat(0, (Join-Path $Folder 'turned_place.pdf'))
  $page.Zoom = 60; $book.ExportAsFixedFormat(0, (Join-Path $Folder 'turned_place60.pdf')); $book.Close($false)
  [IO.File]::WriteAllLines((Join-Path $Folder 'turned_place.tsv'), $lines)
} finally { $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
