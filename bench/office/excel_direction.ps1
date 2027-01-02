# Texts of both directions in cells with every alignment and reading order, as Excel prints them. Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
$arabic = -join [char[]](0x0633, 0x0644, 0x0627, 0x0645); $hebrew = -join [char[]](0x05E9, 0x05DC, 0x05D5, 0x05DD)
$texts = [ordered]@{
  latin = 'hello'; arabic = $arabic; hebrew = $hebrew; latin_first = "hello $arabic"; arabic_first = "$arabic hello"
  arabic_first_long = "$arabic hello world again"; digits_first = "123 $arabic"; digits_last = "$arabic 123"; digits = '12 34'
  point_first = "- $arabic"; point_last = "$arabic."; latin_last_point = 'hello.'; points = '(...)'
  many_arabic = "a $arabic $arabic $arabic"; two_lines = "hello`n$arabic"; two_lines_back = "$arabic`nhello"
  bracket = "($arabic)"; space = " $arabic"; range = "12-34 $arabic"; money = "`$5 $arabic"; percent = "5% $arabic"; comma = "1,5 $arabic"
  arabic_digits = "$([char]0x0661)$([char]0x0662) hello"; digits_latin = '123 hello'
  digits_both = "123 hello $arabic"; digit_bracket = "1) $arabic"; digit_point = "1. $arabic"; quote = "`"$arabic`""; han = "$([char]0x4E2D) $arabic"
  comma_arabic = "$([char]0x060C) hello"; slash = "/$arabic"; hash = "#1 $arabic"; digits_space = "1 2 3 $arabic"
  paragraphs = "hello $arabic`n$arabic hello"; paragraphs_back = "$arabic hello`nhello $arabic"; paragraphs_digits = "1 $arabic`n$arabic 1 a"
}
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $book = $excel.Workbooks.Add(); $lines = @("sheet`trow`ttext`talign`torder`twrap")
  foreach ($back in 0, 1) {
    $sheet = if ($back) { $book.Worksheets.Add([Type]::Missing, $sheet) } else { $book.Worksheets.Item(1) }
    $sheet.Name = "Side$back"; $sheet.DisplayRightToLeft = [bool]$back
    $font = $sheet.Cells.Font; $font.Name = 'Arial'; $font.Size = 10
    $sheet.Columns.Item(1).ColumnWidth = [double]12; $sheet.Columns.Item(2).ColumnWidth = [double]30; $sheet.Columns.Item(3).ColumnWidth = [double]12
    $row = 0
    foreach ($name in $texts.Keys) {
      # General, left, right, center; context, left to right, right to left.
      foreach ($align in 1, -4131, -4152, -4108) { foreach ($order in -5002, -5003, -5004) { foreach ($wrap in $false, $true) {
        if ($align -eq -4108 -and $wrap) { continue }
        $row++; $cell = $sheet.Cells.Item($row, 2)
        $cell.Value2 = [string]$texts[$name]; $cell.HorizontalAlignment = $align; $cell.ReadingOrder = $order; $cell.WrapText = $wrap
        $lines += "$back`t$row`t$name`t$align`t$order`t$wrap"
      } } }
    }
    $edge = $sheet.Range("B1:B$row").Borders; $edge.LineStyle = 1; $edge.Color = 12632256
    $sheet.Range("B1:B$row").RowHeight = [double]30
  }
  $book.SaveAs((Join-Path $Folder 'direction.xlsx'), 51)
  $book.ExportAsFixedFormat(0, (Join-Path $Folder 'direction.pdf'))
  $book.Close($false)
  [IO.File]::WriteAllLines((Join-Path $Folder 'direction.tsv'), $lines)
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
