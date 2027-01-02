# The thirteen borders of a cell on paper at twelve scales, for excel_line_styles.py. Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $book = $excel.Workbooks.Add(); $sheet = $book.Worksheets.Item(1)
  $font = $book.Styles.Item('Normal').Font; $font.Name = 'Arial'; $font.Size = [double]10
  # Line style and weight of the thirteen borders of a cell; the sides stand in column A, the diagonals in C.
  $kinds = @(@(1, 1), @(-4118, 2), @(5, 2), @(4, 2), @(-4115, 2), @(1, 2), @(5, -4138), @(13, -4138), @(4, -4138), @(-4115, -4138), @(1, -4138), @(1, 4), @(-4119, 4))
  $row = 2
  foreach ($kind in $kinds) {
    foreach ($edge in 7, 8, 9, 10) { $line = $sheet.Cells.Item($row, 1).Borders.Item($edge); $line.LineStyle = $kind[0]; $line.Weight = $kind[1] }
    foreach ($edge in 5, 6) { $line = $sheet.Cells.Item($row, 3).Borders.Item($edge); $line.LineStyle = $kind[0]; $line.Weight = $kind[1] }
    $row += 2
  }
  $sheet.Range('A1:A30').RowHeight = [double]20; $sheet.Range('E28').Value2 = 'x'
  foreach ($zoom in 50, 60, 63, 70, 75, 85, 90, 100, 110, 130, 150, 175) { $sheet.PageSetup.Zoom = [int]$zoom; $sheet.ExportAsFixedFormat(0, (Join-Path $Folder "styles-$zoom.pdf")) }
  $sheet.PageSetup.Zoom = 100; $book.SaveAs((Join-Path $Folder 'styles.xlsx'), 51); $book.Close($false)
} finally { $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
