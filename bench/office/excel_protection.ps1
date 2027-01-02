# List Locked, FormulaHidden and the formula that the user sees for each filled cell. Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Out, [Parameter(Mandatory)][string]$Books)
$ErrorActionPreference = 'Stop'
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $lines = @("build $($excel.Version).$($excel.Build)")
  foreach ($path in $Books -split ';') {
    $book = $excel.Workbooks.Open($path, 0, $true)
    foreach ($sheet in $book.Worksheets) {
      foreach ($cell in $sheet.UsedRange.Cells) {
        if ($null -eq $cell.Value2) { continue }
        $lines += "$([IO.Path]::GetFileName($path))`t$($sheet.Name)`t$($cell.Row)`t$($cell.Column)`t$($sheet.ProtectContents)`t$($cell.Locked)`t$($cell.FormulaHidden)`t$($cell.Formula)"
      }
    }
    $book.Close($false)
  }
  [IO.File]::WriteAllLines($Out, $lines)
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
