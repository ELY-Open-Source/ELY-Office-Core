# Number formats in pivot tables before (-Before) and after the source changes. Values and formats Excel shows are the expected answers.
param([string]$Out, [string[]]$Only, [switch]$Before)
$ErrorActionPreference = 'Stop'
$app = New-Object -ComObject Excel.Application
try {
  $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.AskToUpdateLinks = $false
  "build $($app.Version).$($app.Build)"
  $regions = 'North', 'South', 'East', 'West'; $products = 'Pen', 'Ink', 'Cap'
  function Report($wb, [string[]]$rows, [string[]]$columns, $dates = 'yyyy-mm-dd', $units = 'General') {
    $ws = $wb.Worksheets.Item(1); $ws.Name = 'Data'; $c = 1
    foreach ($h in 'Region', 'Product', 'Date', 'Units') { $ws.Cells.Item(1, $c).Formula = $h; $c++ }
    for ($i = 0; $i -lt 12; $i++) {
      $line = $regions[($i * 7) % 4], $products[($i * 5) % 3], (45000 + ($i % 4) * 23), (1.5 + ($i * 11) % 17)
      for ($c = 0; $c -lt 4; $c++) { $ws.Cells.Item($i + 2, $c + 1).Formula = [Convert]::ToString($line[$c], [cultureinfo]::InvariantCulture) }
    }
    $ws.Range('C2:C13').NumberFormat = $dates; $ws.Range('D2:D13').NumberFormat = $units
    $wb.Worksheets.Add().Name = 'Report'
    $pt = $wb.PivotCaches().Create(1, "'Data'!R1C1:R13C4").CreatePivotTable("'Report'!R1C1", 'Totals')
    foreach ($f in $rows) { $pt.PivotFields($f).Orientation = 1 }
    foreach ($f in $columns) { if ($f) { $pt.PivotFields($f).Orientation = 2 } }
    return $pt
  }
  function Sum($pt, $format, $caption = 'Sum') { $d = $pt.AddDataField($pt.PivotFields('Units'), $caption, -4157); if ($format) { $d.NumberFormat = $format } }
  function Change($pt, $cells) { if ($Before) { return }; $ws = $pt.Parent.Parent.Worksheets.Item('Data'); foreach ($c in $cells) { $ws.Range($c[0]).Formula = $c[1] }; [void]$pt.RefreshTable() }
  function Case($name, [scriptblock]$body) {
    if ($Only -and $name -notin $Only) { return }
    $wb = $app.Workbooks.Add()
    try {
      $pt = & $body $wb; $ws = $pt.Parent
      for ($r = 1; $r -le 10; $r++) { "  $((1..7 | ForEach-Object { $c = $ws.Cells.Item($r, $_); if ($null -ne $c.Value2 -or $c.NumberFormat -ne 'General') { "$($c.Text)<$($c.NumberFormat)>" } else { '_' } }) -join ' | ')" }
      $wb.RemovePersonalInformation = $true
      $wb.SaveAs((Join-Path $Out "$name.xlsx"), 51); "saved $name"
    } catch { "FAILED $name : $($_.Exception.Message)" }
    $wb.Close($false)
  }
  $more = @(,@('A2', 'Centre')); $less = @(@('A3', 'East'), @('A7', 'East'), @('A11', 'East'))
  Case 'format_grow' { param($wb) $pt = Report $wb 'Region' 'Product'; Sum $pt '#,##0.00'; Change $pt $more; $pt }
  Case 'format_shrink' { param($wb) $pt = Report $wb 'Region' 'Product'; Sum $pt '#,##0.00'; Change $pt $less; $pt }
  Case 'format_two' { param($wb) $pt = Report $wb 'Region' @(); Sum $pt '0.0'; Sum $pt $null 'Plain'; Sum $pt '0%' 'Share'; Change $pt $more; $pt }
  Case 'format_source' { param($wb) $pt = Report $wb 'Region' @() 'yyyy-mm-dd' '$#,##0.00'; Sum $pt $null; Change $pt $more; $pt }
  Case 'format_dates' { param($wb) $pt = Report $wb 'Date' @(); Sum $pt $null; Change $pt @(,@('C2', '45100')); $pt }
  Case 'format_dates_own' { param($wb) $pt = Report $wb 'Date' @(); Sum $pt $null; $pt.PivotFields('Date').NumberFormat = 'd mmm yyyy'; Change $pt @(,@('C2', '45100')); $pt }
  Case 'format_dates_column' { param($wb) $pt = Report $wb 'Region' 'Date'; Sum $pt '0.00'; Change $pt @(,@('C2', '45100')); $pt }
  Case 'format_dates_inner' { param($wb) $pt = Report $wb 'Region', 'Date' @(); Sum $pt $null; $pt.RowAxisLayout(1); Change $pt @(,@('C2', '45100')); $pt }
  Case 'format_dates_total' { param($wb) $pt = Report $wb 'Date', 'Region' @(); Sum $pt $null; $pt.RowAxisLayout(1); Change $pt @(,@('C2', '45100')); $pt }
  Case 'format_dates_page' { param($wb) $pt = Report $wb 'Region' @(); Sum $pt $null; $pt.PivotFields('Date').Orientation = 3; $pt.PivotFields('Date').CurrentPage = $pt.PivotFields('Date').PivotItems(2).Name; Change $pt $more; $pt }
  Case 'format_cell' { param($wb) $pt = Report $wb 'Region' 'Product'; Sum $pt $null; $pt.Parent.Range('C4').NumberFormat = '0.000'; $pt.Parent.Range('C4').Interior.Color = 65535; Change $pt $more; $pt }
  Case 'format_column' { param($wb) $pt = Report $wb 'Region' 'Product'; Sum $pt $null; $pt.Parent.Range('B3:E7').NumberFormat = '0.000'; Change $pt $more; $pt }
} finally { $app.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($app); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
