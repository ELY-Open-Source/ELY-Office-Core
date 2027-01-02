# The patterns of cells on paper at several scales, for excel_patterns.py. Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $book = $excel.Workbooks.Add(); $sheet = $book.Worksheets.Item(1)
  $font = $book.Styles.Item('Normal').Font; $font.Name = 'Arial'; $font.Size = [double]10
  # darkGray, mediumGray, lightGray, gray125, gray0625, dark horizontal to trellis, then the light ones.
  $row = 1
  foreach ($kind in -4126, -4125, -4124, 17, 18, -4128, -4166, -4121, -4162, 9, 10, 11, 12, 13, 14, 15, 16) {
    $row++; $fill = $sheet.Cells.Item($row, 2).Interior; $fill.Pattern = $kind; $fill.PatternColor = [double]0; $fill.Color = [double]16777215
  }
  $sheet.Range('A1:A18').RowHeight = [double]30
  $book.SaveAs((Join-Path $Folder 'patterns.xlsx'), 51)
  foreach ($zoom in 60, 75, 100, 110, 150) { $sheet.PageSetup.Zoom = [int]$zoom; $sheet.ExportAsFixedFormat(0, (Join-Path $Folder "patterns-$zoom.pdf")) }
  $book.Close($false)
} finally { $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
