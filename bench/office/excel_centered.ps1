# Tables in the middle of the page with and without headings and gridlines, at several scales. Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $book = $excel.Workbooks.Add(); $font = $book.Styles.Item('Normal').Font; $font.Name = 'Arial'; $font.Size = [double]10
  $sheet = $null; $lines = @("sheet`tscale`theadings`tgrid`tcolumns`tback"); $n = 0
  foreach ($scale in 100, 90, 50, 150) { foreach ($kind in @(0, 0), @(1, 1), @(0, 1)) { foreach ($columns in 3, 4) { foreach ($back in 0, 1) {
    if ($back -and ($scale -ne 100)) { continue }
    $sheet = if ($sheet) { $book.Worksheets.Add([Type]::Missing, $sheet) } else { $book.Worksheets.Item(1) }
    $sheet.Name = "S$n"; $sheet.DisplayRightToLeft = [bool]$back; $setup = $sheet.PageSetup
    $sheet.Range($sheet.Cells.Item(1, 1), $sheet.Cells.Item($columns + 2, $columns)).Formula = 'x'
    $setup.PrintHeadings = [bool]$kind[0]; $setup.PrintGridlines = [bool]$kind[1]; $setup.Zoom = $scale
    $setup.CenterHorizontally = $true; $setup.CenterVertically = $true
    $lines += "$n`t$scale`t$($kind[0])`t$($kind[1])`t$columns`t$back"; $n++
  } } } }
  $book.SaveAs((Join-Path $Folder 'centered.xlsx'), 51); $book.ExportAsFixedFormat(0, (Join-Path $Folder 'centered.pdf')); $book.Close($false)
  [IO.File]::WriteAllLines((Join-Path $Folder 'centered.tsv'), $lines)
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
