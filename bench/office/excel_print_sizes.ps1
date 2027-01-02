# Type sizes that Excel prints at many scales, for excel_print_sizes.py. Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $book = $excel.Workbooks.Add(); $sheet = $book.Worksheets.Item(1); $sheet.Name = 'Sizes'
  $row = 0
  for ($half = 8; $half -le 60; $half++) { $row++; $i = 0
    foreach ($name in 'Times New Roman', 'Arial', 'Calibri') { $i++; $cell = $sheet.Cells.Item($row, $i); $cell.Value2 = 'nx'; $cell.Font.Name = $name; $cell.Font.Size = [double]($half / 2) } }
  $sheet.PageSetup.LeftMargin = [double]10; $sheet.PageSetup.TopMargin = [double]10; $sheet.PageSetup.BottomMargin = [double]10
  foreach ($zoom in 10, 15, 25, 33, 37, 42, 45, 50, 55, 57, 60, 63, 66, 69, 70, 72, 75, 78, 80, 81, 84, 85, 87, 90, 93, 95, 96, 99, 100, 102, 105, 111, 117, 120, 125, 135, 147, 150, 165, 175, 190, 200) {
    $sheet.PageSetup.Zoom = [int]$zoom; $sheet.ExportAsFixedFormat(0, (Join-Path $Folder "z$zoom.pdf")) }
  $book.Close($false)
} finally { $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
