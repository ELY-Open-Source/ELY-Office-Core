# Workbooks whose first sheet and whose list of sheets Excel protects with invented test keys.
# Writes new-<key>.xlsx as Excel stores a key today, and old-<key>.xlsx with the short hash that it keeps from an XLS.
# clean_package.py then takes the save folder and the names of people out.
param([string]$Out)
$ErrorActionPreference = 'Stop'
$keys = [ordered]@{ ascii = 'Test-only 1'; wide = 'Pr' + [char]0xFC + 'fung' + [char]0x4E2D + [char]0x6587; long = 'twenty-letters-long!' }
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  Write-Output "Excel $($excel.Version).$($excel.Build)"
  foreach ($name in $keys.Keys) {
    $book = $excel.Workbooks.Add(); $book.RemovePersonalInformation = $true
    $sheet = $book.Worksheets.Item(1); $sheet.Range('A1').Value2 = 'locked'
    $sheet.Protect($keys[$name]); $book.Protect($keys[$name], $true)
    $book.SaveAs((Join-Path $Out "new-$name.xlsx"), 51); $book.Close($false)
    $book = $excel.Workbooks.Add(); $book.RemovePersonalInformation = $true
    $sheet = $book.Worksheets.Item(1); $sheet.Range('A1').Value2 = 'locked'
    $xls = Join-Path $Out "old-$name.xls"
    $book.SaveAs($xls, 56); $sheet.Protect($keys[$name]); $book.Protect($keys[$name], $true); $book.Save(); $book.Close($false)
    $book = $excel.Workbooks.Open($xls); $book.SaveAs((Join-Path $Out "old-$name.xlsx"), 51); $book.Close($false)
    Remove-Item $xls
  }
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
