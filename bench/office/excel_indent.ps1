# Indents and wrapped numbers on paper under several Normal fonts, as Excel prints them. Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $lines = @("book`tnormal`tsize`trow`tkind`talign`tindent`twrap"); $n = 0
  foreach ($face in @('Arial', 10), @('Arial', 8), @('Arial', 12), @('Calibri', 11), @('Aptos Narrow', 11), @('Times New Roman', 12), @('Courier New', 10), @('Segoe UI', 9)) {
    $book = $excel.Workbooks.Add(); $font = $book.Styles.Item('Normal').Font; $font.Name = $face[0]; $font.Size = [double]$face[1]
    $sheet = $book.Worksheets.Item(1); $sheet.PageSetup.Zoom = 100; $row = 0
    $sheet.Columns.Item(1).ColumnWidth = [double]5; $sheet.Columns.Item(2).ColumnWidth = [double]30; $sheet.Columns.Item(3).ColumnWidth = [double]5
    foreach ($case in @('word', -4131, 0, 0), @('word', -4131, 1, 0), @('word', -4131, 2, 0), @('word', -4131, 3, 0), @('word', -4131, 5, 0), @('word', -4152, 1, 0), @('word', -4152, 3, 0),
        @('number', 1, 0, 0), @('number', 1, 0, 1), @('number', -4131, 0, 1), @('number', -4152, 0, 1), @('percent', 1, 0, 1), @('date', 1, 0, 1), @('sum', 1, 0, 1), @('whole', 1, 0, 1), @('whole', 1, 0, 0)) {
      $kind, $align, $indent, $wrap = $case
      $row++; $cell = $sheet.Cells.Item($row, 2)
      switch ($kind) {
        'word' { $cell.Formula = 'hello' }
        'number' { $cell.Formula = '1234.5' }
        'percent' { $cell.Formula = '0.25'; $cell.NumberFormat = '0%' }
        'date' { $cell.Formula = '45000'; $cell.NumberFormat = 'yyyy\-mm\-dd' }
        'sum' { $cell.Formula = '=1000+234' }
        'whole' { $cell.Formula = '7' }
      }
      if ($wrap) { $cell.WrapText = $true }
      if ($align -ne 1) { $cell.HorizontalAlignment = $align }
      if ($indent) { $cell.IndentLevel = $indent }
      $lines += "$n`t$($face[0])`t$($face[1])`t$row`t$kind`t$align`t$indent`t$wrap"
    }
    $edge = $sheet.Range("B1:B$row").Borders; $edge.LineStyle = 1; $edge.Color = 12632256
    $sheet.Range("B1:B$row").RowHeight = [double]30
    $book.SaveAs((Join-Path $Folder "indent$n.xlsx"), 51); $book.ExportAsFixedFormat(0, (Join-Path $Folder "indent$n.pdf")); $book.Close($false); $n++
  }
  [IO.File]::WriteAllLines((Join-Path $Folder 'indent.tsv'), $lines)
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
