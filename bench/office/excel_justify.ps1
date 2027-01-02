# Wrapped texts with every pair of alignments in three fonts, for excel_justify.py. Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $book = $excel.Workbooks.Add(); $sheet = $book.Worksheets.Item(1); $font = $book.Styles.Item('Normal').Font; $font.Name = 'Arial'; $font.Size = [double]10; $row = 1
  $lines = @("row`tfont`tsize`ttext`tvertical")
  foreach ($kind in @(@('Arial', 10), @('Calibri', 11), @('Times New Roman', 14))) { foreach ($text in 'Aaaaa bbbbb Cccc dd', 'Aaaaa bbbbb Ccccc ddddd Eee ff', "Aaa bb`nCcc  ", 'Aaaa') { foreach ($vertical in -4160, -4108, -4107, -4130, -4117) {
    $row++; $column = 1
    foreach ($horizontal in -4131, -4108, -4152, -4130, -4117) {
      $column++; $cell = $sheet.Cells.Item($row, $column); $cell.Formula = $text; $cell.Font.Name = $kind[0]; $cell.Font.Size = [double]$kind[1]; $cell.HorizontalAlignment = $horizontal; $cell.VerticalAlignment = $vertical; $cell.WrapText = $true
    }
    $sheet.Cells.Item($row, 1).Interior.Color = [double]65535; $lines += "$row`t$($kind[0])`t$($kind[1])`t$($text -replace "`n", '|')`t$vertical"
  } } }
  $sheet.Range("A2:A$row").RowHeight = [double]75; $sheet.Range('A:A').ColumnWidth = [double]2; $sheet.Range('B:F').ColumnWidth = [double]13; $sheet.Range('B1:F1').Interior.Color = [double]65280
  $sheet.PageSetup.PaperSize = 9; $sheet.PageSetup.PrintTitleRows = '$1:$1'
  foreach ($column in 3, 5) { $sheet.Cells.Item(1, $column).Interior.Color = [double]16711680 }
  $book.SaveAs((Join-Path $Folder 'justify.xlsx'), 51); [IO.File]::WriteAllLines((Join-Path $Folder 'justify.tsv'), $lines)
  foreach ($zoom in 100, 60) { $sheet.PageSetup.Zoom = [int]$zoom; $book.ExportAsFixedFormat(0, (Join-Path $Folder "justify-$zoom.pdf")) }
  $book.Close($false)
} finally { $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
