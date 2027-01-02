# Sizes that Excel gives the workbooks of excel_missing_normal.py on screen, and their printed pages. Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $lines = @("book`tnormal`tstandard height`tstandard width`tcolumn A`tcolumn B`trow 1`trow 9`tcorner x`tcorner y")
  $count = @(Get-ChildItem -LiteralPath $Folder -Filter 'missing*.xlsx').Count
  for ($n = 0; $n -lt $count; $n++) {
    $book = $excel.Workbooks.Open((Join-Path $Folder "missing$n.xlsx"), 0, $true); $sheet = $book.Worksheets.Item(1)
    $pane = $book.Windows.Item(1).ActivePane
    $values = $sheet.StandardHeight, $sheet.StandardWidth, $sheet.Columns.Item(1).Width, $sheet.Columns.Item(2).Width, $sheet.Rows.Item(1).Height, $sheet.Rows.Item(9).Height, $pane.PointsToScreenPixelsX(0), $pane.PointsToScreenPixelsY(0)
    $lines += "$n`t$($book.Styles.Item('Normal').Font.Name)`t" + (($values | ForEach-Object { ([double]$_).ToString([cultureinfo]::InvariantCulture) }) -join "`t")
    $sheet.ExportAsFixedFormat(0, (Join-Path $Folder "missing$n.pdf")); $book.Close($false)
  }
  [IO.File]::WriteAllLines((Join-Path $Folder 'screen.tsv'), $lines)
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
