# Baselines of plain and wrapped cells with one and three lines at each vertical alignment, in high rows. Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $book = $excel.Workbooks.Add(); $sheet = $book.Worksheets.Item(1)
  $normal = $book.Styles.Item('Normal').Font; $normal.Name = 'Arial'; $normal.Size = [double]10
  $row = 0
  foreach ($name in 'Calibri', 'Arial', 'Times New Roman') { foreach ($size in 8, 10, 11, 14, 16) {
    $row++; $sheet.Rows.Item($row).RowHeight = [double]80; $column = 0
    foreach ($align in -4107, -4108, -4160) { foreach ($kind in 'plain', 'wrap1', 'wrap3') {
      $column++; $cell = $sheet.Cells.Item($row, $column); $cell.Font.Name = $name; $cell.Font.Size = [double]$size; $cell.VerticalAlignment = $align
      $cell.Value2 = $(if ($kind -eq 'wrap3') { "H`nH`nH" } else { 'H' }); $cell.WrapText = ($kind -ne 'plain')
    } }
  } }
  for ($c = 1; $c -le 9; $c++) { $sheet.Columns.Item($c).ColumnWidth = [double]6 }
  for ($r = 1; $r -le $row; $r++) { $sheet.Rows.Item($r).RowHeight = [double]80 }
  foreach ($zoom in 100, 50) { $sheet.PageSetup.Zoom = [int]$zoom; $sheet.ExportAsFixedFormat(0, (Join-Path $Folder "place-$zoom.pdf")) }
  $book.SaveAs((Join-Path $Folder 'place.xlsx'), 51); $book.Close($false)
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
