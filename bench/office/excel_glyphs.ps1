# Print every ASCII character and some Chinese ones twelve times in a row, in several fonts and sizes. excel_glyphs.py reads the widths.
# Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
$fonts = 'Calibri', 'Arial', 'Times New Roman', 'Verdana', 'Courier New', 'Segoe UI', 'SimHei', 'KaiTi', 'SimSun', 'DengXian'
$sizes = 8, 9, 10, 11, 12, 14, 18, 24
$marks = @(33..126 | ForEach-Object { [string][char]$_ }) + @([string][char]0x4E2D, [string][char]0x56FD)
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false; $excel.ScreenUpdating = $false
  $lines = @("build $($excel.Version).$($excel.Build)")
  foreach ($name in $fonts) {
    $book = $excel.Workbooks.Add(); $sheet = $book.Worksheets.Item(1)
    $normal = $book.Styles.Item('Normal').Font; $normal.Name = 'Arial'; $normal.Size = [double]10
    $sheet.Columns.Item(1).NumberFormat = '@'; $sheet.Columns.Item(1).ColumnWidth = [double]90
    $values = [object[,]]::new($sizes.Count * $marks.Count, 1); $row = 0
    foreach ($size in $sizes) {
      $first = $row + 1
      foreach ($mark in $marks) { $values[$row, 0] = $mark * 13; $row++ }
      $font = $sheet.Range("A${first}:A$row").Font; $font.Name = $name; $font.Size = [double]$size
    }
    $sheet.Range("A1:A$row").Value2 = $values
    $book.ExportAsFixedFormat(0, (Join-Path $Folder "$($name -replace ' ', '').pdf")); $book.Close($false)
    $lines += $name
  }
  [IO.File]::WriteAllLines((Join-Path $Folder 'glyphs.txt'), $lines)
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
