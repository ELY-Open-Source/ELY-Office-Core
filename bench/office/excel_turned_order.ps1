# Texts of both directions in turned cells with every reading order, as Excel prints them. Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
$arabic = -join [char[]](0x0633, 0x0644, 0x0627, 0x0645); $hebrew = -join [char[]](0x05E9, 0x05DC, 0x05D5, 0x05DD)
$texts = [ordered]@{ latin = 'hello.'; hebrew = "$hebrew."; latin_first = "hello $hebrew"; hebrew_first = "$hebrew hello"; digits_first = "123 $hebrew"; arabic_first = "$arabic hello" }
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $book = $excel.Workbooks.Add(); $sheet = $book.Worksheets.Item(1); $sheet.Name = 'Turned'; $lines = @("row`tcolumn`ttext`tturn`torder`tvertical`twrap")
  $font = $sheet.Cells.Font; $font.Name = 'Arial'; $font.Size = 10; $row = 0
  # 90 runs upwards, -90 downwards, -4166 stands for upright letters below each other.
  foreach ($turn in 90, -90, 45, -30, -4166, 0) { foreach ($order in -5002, -5003, -5004) { foreach ($vertical in -4107, -4160) {
    $row++; $column = 0
    foreach ($name in $texts.Keys) {
      $column++; $cell = $sheet.Cells.Item($row, $column); $cell.Value2 = [string]$texts[$name]
      $cell.Orientation = $turn; $cell.ReadingOrder = $order; $cell.VerticalAlignment = $vertical
      $lines += "$row`t$column`t$name`t$turn`t$order`t$vertical`tFalse"
    }
  } } }
  $area = $sheet.Range($sheet.Cells.Item(1, 1), $sheet.Cells.Item($row, 6)); $area.Borders.LineStyle = 1; $area.Borders.Color = 12632256; $area.RowHeight = [double]100
  $sheet.Range('A:F').ColumnWidth = [double]12
  # Saved before the export, which would add the settings of the printer.
  $book.SaveAs((Join-Path $Folder 'turned.xlsx'), 51); $book.ExportAsFixedFormat(0, (Join-Path $Folder 'turned.pdf'))
  $book.SaveAs((Join-Path $Folder 'turned.ods'), 60); $book.Close($false)
  [IO.File]::WriteAllLines((Join-Path $Folder 'turned.tsv'), $lines)
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
