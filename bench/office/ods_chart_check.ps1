param([Parameter(Mandatory)][string]$Dir)
# Lists which cells the charts of ODS workbooks show in Excel, and where the charts stand.
$ErrorActionPreference = 'Stop'
$app = New-Object -ComObject Excel.Application
try {
  $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.Visible = $false
  "# Excel $($app.Version).$($app.Build)"
  foreach ($file in Get-ChildItem $Dir -Filter *.ods | Sort-Object Name) {
    try { $book = $app.Workbooks.Open($file.FullName, 0, $true) } catch { "WITNESS`t$($file.BaseName)`tcannot be opened: $($_.Exception.Message)"; continue }
    try {
      foreach ($sheet in $book.Worksheets) { foreach ($holder in $sheet.ChartObjects()) {
        foreach ($series in $holder.Chart.SeriesCollection()) { "WITNESS`t$($file.BaseName)`t$($sheet.Name)`t$($holder.Name)`t$($holder.TopLeftCell.Address($false, $false)) to $($holder.BottomRightCell.Address($false, $false)) size $([Math]::Round($holder.Width, 1))x$([Math]::Round($holder.Height, 1))`t$($series.Formula)`t$($series.Values -join ',')" }
      } }
    } finally { $book.Close($false) }
  }
} finally { $app.Quit() }
