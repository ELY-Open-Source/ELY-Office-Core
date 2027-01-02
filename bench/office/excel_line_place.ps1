# Baselines in rows with lines of every weight above and below, for three vertical alignments. Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $lines = @("normal`tsize`trow`tabove`tbelow`twrap`theight")
  foreach ($normal in @(@('Arial', 10), @('Calibri', 11))) {
    $book = $excel.Workbooks.Add(); $sheet = $book.Worksheets.Item(1); $font = $book.Styles.Item('Normal').Font; $font.Name = $normal[0]; $font.Size = [double]$normal[1]; $row = 0
    # Columns A to C are aligned to the top, the middle and the bottom. The lines stand in column E only, D has a fill that shows the edges.
    foreach ($wrap in $false, $true) { foreach ($above in 0, 2, -4138, 4) { foreach ($below in 0, 2, -4138, 4) {
      $row += 2
      foreach ($column in 1, 2, 3) { $cell = $sheet.Cells.Item($row, $column); $cell.Formula = "R$row"; $cell.VerticalAlignment = @(-4160, -4108, -4107)[$column - 1]; if ($wrap) { $cell.WrapText = $true } }
      $sheet.Cells.Item($row, 4).Interior.Color = [double]65535
      foreach ($side in @(8, $above), @(9, $below)) { if ($side[1]) { $line = $sheet.Cells.Item($row, 5).Borders.Item($side[0]); $line.LineStyle = 1; $line.Weight = $side[1] } }
      $sheet.Cells.Item($row, 5).Formula = "E$row"
      $lines += "$($normal[0])`t$($normal[1])`t$row`t$above`t$below`t$wrap`t$($sheet.Rows.Item($row).RowHeight)"
    } } }
    $name = "line_place_$($normal[0])"; $sheet.PageSetup.PaperSize = 9; $book.SaveAs((Join-Path $Folder "$name.xlsx"), 51)
    foreach ($zoom in 100, 60) { $sheet.PageSetup.Zoom = [int]$zoom; $book.ExportAsFixedFormat(0, (Join-Path $Folder "$name-$zoom.pdf")) }
    $book.Close($false)
  }
  [IO.File]::WriteAllLines((Join-Path $Folder 'line_place.tsv'), $lines)
} finally { $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
