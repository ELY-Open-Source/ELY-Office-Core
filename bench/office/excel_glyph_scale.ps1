# Print characters and wrapped texts at several page scales. excel_glyph_scale.py reads the widths and the lines.
# Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
$marks = 33..126 | ForEach-Object { [string][char]$_ }
$text = 'The quick brown fox jumps over the lazy dog, and then it runs back home to sleep until the next morning; 1,234.50 and 67.8% follow.'
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false; $excel.ScreenUpdating = $false
  $book = $excel.Workbooks.Add(); $glyphs = $book.Worksheets.Item(1); $glyphs.Name = 'Glyphs'
  $normal = $book.Styles.Item('Normal').Font; $normal.Name = 'Arial'; $normal.Size = [double]10
  $wraps = $book.Worksheets.Add([Type]::Missing, $glyphs); $wraps.Name = 'Wraps'
  $fonts = 'Calibri', 'Arial', 'Times New Roman'; $sizes = 10, 11, 16
  $values = [object[,]]::new($fonts.Count * $sizes.Count * $marks.Count, 1); $row = 0
  $glyphs.Columns.Item(1).NumberFormat = '@'; $glyphs.Columns.Item(1).ColumnWidth = [double]70
  foreach ($name in $fonts) { foreach ($size in $sizes) {
    $first = $row + 1
    foreach ($mark in $marks) { $values[$row, 0] = $mark * 13; $row++ }
    $font = $glyphs.Range("A${first}:A$row").Font; $font.Name = $name; $font.Size = [double]$size
  } }
  $glyphs.Range("A1:A$row").Value2 = $values
  $r = 0
  foreach ($name in $fonts) { foreach ($size in $sizes) { foreach ($width in 14, 17, 21, 26, 33, 41, 50, 62) {
    $r++; $cell = $wraps.Cells.Item($r, 1 + [array]::IndexOf((14, 17, 21, 26, 33, 41, 50, 62), $width))
    $cell.Font.Name = $name; $cell.Font.Size = [double]$size; $cell.WrapText = $true; $cell.Value2 = $text
  } } }
  $c = 0; foreach ($width in 14, 17, 21, 26, 33, 41, 50, 62) { $c++; $wraps.Columns.Item($c).ColumnWidth = [double]$width }
  [void]$wraps.Rows.AutoFit()
  $lines = @("build $($excel.Version).$($excel.Build)")
  foreach ($zoom in 100, 50, 63, 75, 90, 110, 130) {
    foreach ($sheet in $glyphs, $wraps) {
      $sheet.PageSetup.Zoom = [int]$zoom
      $sheet.ExportAsFixedFormat(0, (Join-Path $Folder "$($sheet.Name.ToLower())-$zoom.pdf"))
    }
    $lines += "$zoom"
  }
  $book.SaveAs((Join-Path $Folder 'scale.xlsx'), 51); $book.Close($false)
  [IO.File]::WriteAllLines((Join-Path $Folder 'scale.txt'), $lines)
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
