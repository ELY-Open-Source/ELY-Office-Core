# List the column widths and row heights that Excel uses on screen and export each workbook as PDF.
# Run through .tools/office.py. $Jobs is a JSON array of { path, pdf, out, columns, rows }.
param([Parameter(Mandatory)][string]$Jobs)
$ErrorActionPreference = 'Stop'
$list = Get-Content -Raw -LiteralPath $Jobs | ConvertFrom-Json
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  foreach ($job in $list) {
    $book = $excel.Workbooks.Open($job.path, 0, $true)
    $sheet = $book.Worksheets.Item(1)
    $fact = [ordered]@{ build = "$($excel.Version).$($excel.Build)"; printer = $excel.ActivePrinter; standard = $sheet.StandardWidth; height = $sheet.StandardHeight
      columns = @(foreach ($c in 1..$job.columns) { , @($sheet.Columns.Item($c).ColumnWidth, $sheet.Columns.Item($c).Width) })
      rows = @(foreach ($r in 1..$job.rows) { $sheet.Rows.Item($r).Height }) }
    ConvertTo-Json -Depth 5 $fact | Set-Content -LiteralPath $job.out -Encoding utf8NoBOM
    $sheet.ExportAsFixedFormat(0, $job.pdf)
    $book.Close($false)
  }
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
