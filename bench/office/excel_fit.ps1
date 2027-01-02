# Widths that Excel gives to columns fitted to one text, in points of a screen with 144 pixels per inch. Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $lines = @("build $($excel.Version).$($excel.Build)", "default`tsize`tfont`tsize`tbold`ttext`twidth")
  foreach ($default in @(@('Arial', 10), @('Calibri', 11), @('Verdana', 14))) {
    $book = $excel.Workbooks.Add(); $sheet = $book.Worksheets.Item(1)
    $font = $book.Styles.Item('Normal').Font; $font.Name = $default[0]; $font.Size = [double]$default[1]
    $sheet.Cells.NumberFormat = '@'
    $column = 0
    foreach ($family in 'Arial', 'Calibri', 'Times New Roman', 'Verdana', 'Courier New') {
      foreach ($size in 8, 10, 11, 14, 20) {
        foreach ($bold in $false, $true) {
          foreach ($text in '00123', '2', '7', 'HHHHHHHHHH') {
            $column++; $cell = $sheet.Cells.Item(1, $column)
            $cell.Font.Name = $family; $cell.Font.Size = [double]$size; $cell.Font.Bold = $bold; $cell.Value2 = $text
            [void]$sheet.Columns.Item($column).AutoFit()
            $lines += "$($default[0])`t$($default[1])`t$family`t$size`t$bold`t$text`t$($sheet.Columns.Item($column).Width)"
          }
        }
      }
    }
    $book.Close($false)
  }
  [IO.File]::WriteAllLines((Join-Path $Folder 'fit.tsv'), $lines)
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
