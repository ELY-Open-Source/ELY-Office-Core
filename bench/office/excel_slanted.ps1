# Borders and fills of cells turned by an angle, for excel_slanted.py. Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
$red, $blue, $green, $pink, $yellow, $gray = 255, 16711680, 65280, 16711935, 65535, 14277081
function Set-Side($cell, $edge, $color) { $line = $cell.Borders.Item($edge); $line.LineStyle = 1; $line.Weight = 2; $line.Color = [double]$color }
function Set-Box($cell, $sides) { if ($sides -match 'l') { Set-Side $cell 7 $red }; if ($sides -match 't') { Set-Side $cell 8 $green }; if ($sides -match 'b') { Set-Side $cell 9 $pink }; if ($sides -match 'r') { Set-Side $cell 10 $blue } }
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $book = $excel.Workbooks.Add(); $font = $book.Styles.Item('Normal').Font; $font.Name = 'Arial'; $font.Size = [double]10
  while ($book.Worksheets.Count -lt 4) { [void]$book.Worksheets.Add([Type]::Missing, $book.Worksheets.Item($book.Worksheets.Count)) }
  $angles = 15, 30, 45, 60, 75, -15, -30, -45, -60, -75
  # Sheet 1: single cells with text at the bottom, in the middle and at the top. Sheet 2: only a fill, one side, or two.
  $kinds = @(@('ltbr', -4107, $true), @('ltbr', -4108, $true), @('ltbr', -4160, $true)), @(@('', -4107, $true), @('l', -4107, $true), @('b', -4107, $true), @('tr', -4107, $false))
  foreach ($page in 1, 2) {
    $sheet = $book.Worksheets.Item($page); $row = 0
    foreach ($angle in $angles) {
      $row += 2; $column = 0
      foreach ($kind in $kinds[$page - 1]) {
        $column += 3; $cell = $sheet.Cells.Item($row, $column); $cell.Value2 = "T$row$column"; $cell.VerticalAlignment = $kind[1]; $cell.Orientation = $angle
        if ($kind[2]) { $cell.Interior.Color = [double]$yellow }; Set-Box $cell $kind[0]
      }
      $sheet.Rows.Item($row).RowHeight = [double]30
    }
  }
  # Sheet 3: three headings over a row of straight cells, in rows of 30 and 60 points. Sheet 4: the same with a filled neighbor on both sides.
  foreach ($page in 3, 4) {
    $sheet = $book.Worksheets.Item($page); $row = 0
    foreach ($angle in 45, -45, 60, -60, 30) {
      $row += 2; $sheet.Rows.Item($row).RowHeight = [double]$(if ($row % 4 -eq 0) { 60 } else { 30 })
      foreach ($column in 4, 5, 6) {
        $cell = $sheet.Cells.Item($row, $column); $cell.Value2 = "H$row$column"; $cell.Orientation = $angle; Set-Box $cell 'ltbr'; if ($column -ne 5) { $cell.Interior.Color = [double]$yellow }
        $cell = $sheet.Cells.Item($row + 1, $column); $cell.Value2 = [double]$column; Set-Box $cell 'ltbr'
      }
      if ($page -eq 4) { foreach ($column in 3, 7) { $cell = $sheet.Cells.Item($row, $column); $cell.Value2 = "N$row$column"; $cell.Interior.Color = [double]$gray; Set-Box $cell 'ltbr' } }
    }
  }
  foreach ($page in 1, 2, 3, 4) { $sheet = $book.Worksheets.Item($page); $sheet.Range('A:K').ColumnWidth = [double]8; $sheet.Range('A1').Borders.LineStyle = 1; $sheet.Range('K30').Value2 = '.' }
  $book.SaveAs((Join-Path $Folder 'slanted.xlsx'), 51); $book.ExportAsFixedFormat(0, (Join-Path $Folder 'slanted.pdf')); $book.Close($false)
} finally { $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
