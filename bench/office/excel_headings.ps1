# Printed row and column headings and gridlines under several Normal fonts and page scales. Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $lines = @("book`tfont`tsize`tsheet`tscale`theadings`tgrid`tback`tfirst`tlast"); $n = 0
  foreach ($face in @('Arial', 10), @('Calibri', 11), @('Times New Roman', 14), @('Segoe UI', 9)) {
    $book = $excel.Workbooks.Add(); $font = $book.Styles.Item('Normal').Font; $font.Name = $face[0]; $font.Size = [double]$face[1]
    $sheet = $null; $s = 0
    # Scale, headings, gridlines, right to left, first and last row.
    foreach ($case in @(100, 1, 1, 0, 1, 5), @(100, 1, 0, 0, 1, 5), @(100, 0, 1, 0, 1, 5), @(90, 1, 1, 0, 1, 5), @(50, 1, 1, 0, 1, 5), @(150, 1, 1, 0, 1, 5), @(150, 0, 1, 0, 1, 5), @(50, 0, 1, 0, 1, 5),
        @(100, 1, 1, 0, 8, 12), @(100, 1, 1, 0, 98, 102), @(100, 1, 1, 0, 998, 1002), @(100, 1, 1, 0, 9998, 10002), @(100, 1, 1, 0, 99998, 100002), @(100, 1, 1, 1, 1, 5), @(90, 1, 1, 1, 98, 102)) {
      $scale, $heads, $grid, $back, $first, $last = $case
      $sheet = if ($s) { $book.Worksheets.Add([Type]::Missing, $sheet) } else { $book.Worksheets.Item(1) }
      $sheet.Name = "S$s"; $sheet.DisplayRightToLeft = [bool]$back
      foreach ($r in $first..$last) { $sheet.Cells.Item($r, 1).Formula = 'x' }
      $sheet.Cells.Item($first + 1, 2).Borders.LineStyle = 1; $sheet.Cells.Item($first + 2, 3).Interior.Color = 65535
      $setup = $sheet.PageSetup; $setup.PrintArea = "A${first}:D$last"; $setup.Zoom = $scale; $setup.PrintHeadings = [bool]$heads; $setup.PrintGridlines = [bool]$grid
      $lines += "$n`t$($face[0])`t$($face[1])`t$s`t$scale`t$heads`t$grid`t$back`t$first`t$last"; $s++
    }
    $book.SaveAs((Join-Path $Folder "headings$n.xlsx"), 51); $book.ExportAsFixedFormat(0, (Join-Path $Folder "headings$n.pdf")); $book.Close($false); $n++
  }
  [IO.File]::WriteAllLines((Join-Path $Folder 'headings.tsv'), $lines)
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
