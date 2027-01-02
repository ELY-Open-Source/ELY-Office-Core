# Fills and borders of every weight at several page scales. Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $book = $excel.Workbooks.Add(); $sheet = $book.Worksheets.Item(1)
  $normal = $book.Styles.Item('Normal').Font; $normal.Name = 'Arial'; $normal.Size = [double]10
  # The fills stand in B2 to B5, and one cell for each weight of a border follows: hair, thin, medium, thick.
  $sheet.Range('B2').Interior.Color = [double]255; $sheet.Range('B4').Interior.Color = [double]65280
  $row = 6
  foreach ($weight in 1, 2, -4138, 4) {
    foreach ($edge in 7, 8, 9, 10) { $line = $sheet.Cells.Item($row, 2).Borders.Item($edge); $line.LineStyle = 1; $line.Weight = $weight }
    $row += 2
  }
  $sheet.Range('F20').Value2 = 'x'
  $lines = @("build $($excel.Version).$($excel.Build)")
  foreach ($zoom in 100, 50, 63, 75, 90, 110, 130) {
    $sheet.PageSetup.Zoom = [int]$zoom; $sheet.ExportAsFixedFormat(0, (Join-Path $Folder "lines-$zoom.pdf")); $lines += "$zoom"
  }
  $book.SaveAs((Join-Path $Folder 'lines.xlsx'), 51); $book.Close($false)
  [IO.File]::WriteAllLines((Join-Path $Folder 'lines.txt'), $lines)
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
