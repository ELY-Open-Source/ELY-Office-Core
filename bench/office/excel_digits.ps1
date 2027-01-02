# Numbers, texts and headings in fonts whose digits differ in width, for excel_digits.py. Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $index = 0
  foreach ($name in 'Californian FB', 'Microsoft YaHei Light', 'Bradley Hand ITC', 'Colonna MT', 'Arial') {
    $book = $excel.Workbooks.Add(); $sheet = $book.Worksheets.Item(1); $font = $book.Styles.Item('Normal').Font; $font.Name = $name; $font.Size = [double]11
    $row = 0
    foreach ($value in 1, 11, 1111, 4444, 1234, 90817, 1.5, 11.25, -117) {
      $row++; $sheet.Cells.Item($row, 1).Value2 = [double]$value; $cell = $sheet.Cells.Item($row, 2); $cell.NumberFormat = '@'; $cell.Value2 = [string]$value
      $cell = $sheet.Cells.Item($row, 3); $cell.Value2 = [double]$value; $cell.HorizontalAlignment = -4108; $cell = $sheet.Cells.Item($row, 4); $cell.Value2 = [double]$value; $cell.NumberFormat = '#,##0.00'
    }
    $sheet.Range('A111').Value2 = [double]7; $sheet.PageSetup.PrintHeadings = $true; $sheet.PageSetup.PrintGridlines = $true; $sheet.Range('A:D').ColumnWidth = [double]12
    $book.SaveAs((Join-Path $Folder "digits$index.xlsx"), 51); $sheet.ExportAsFixedFormat(0, (Join-Path $Folder "digits$index.pdf")); $book.Close($false); $index++
  }
} finally { $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
