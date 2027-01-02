# Pivot tables whose source worksheet was deleted (-Before), and after changes that need only their records.
param([string]$Out, [switch]$Before)
$ErrorActionPreference = 'Stop'
$app = New-Object -ComObject Excel.Application
try {
  $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.AskToUpdateLinks = $false
  "build $($app.Version).$($app.Build)"
  $regions = 'North', 'South', 'East', 'West'; $products = 'Pen', 'Ink', 'Cap'
  foreach ($kind in 'range', 'table', 'name') {
    $wb = $app.Workbooks.Add()
    try {
      $ws = $wb.Worksheets.Item(1); $ws.Name = 'Data'; $c = 1
      foreach ($h in 'Region', 'Product', 'Date', 'Units') { $ws.Cells.Item(1, $c).Formula = $h; $c++ }
      for ($i = 0; $i -lt 12; $i++) {
        $line = $regions[($i * 7) % 4], $products[($i * 5) % 3], (45000 + $i * 37), (1 + ($i * 11) % 17)
        for ($c = 0; $c -lt 4; $c++) { $ws.Cells.Item($i + 2, $c + 1).Formula = [Convert]::ToString($line[$c], [cultureinfo]::InvariantCulture) }
      }
      $ws.Range('C2:C13').NumberFormat = 'yyyy-mm-dd'
      $source = switch ($kind) {
        'range' { "'Data'!R1C1:R13C4" }
        'table' { $list = $ws.ListObjects.Add(1, $ws.Range('A1:D13'), $null, 1); $list.Name = 'Sales'; 'Sales' }
        'name' { [void]$wb.Names.Add('Lines', '=Data!$A$1:$D$13'); 'Lines' }
      }
      $wb.Worksheets.Add().Name = 'Report'
      $pt = $wb.PivotCaches().Create(1, $source).CreatePivotTable("'Report'!R1C1", 'Totals')
      $pt.PivotFields('Region').Orientation = 1; $pt.PivotFields('Product').Orientation = 1
      [void]$pt.AddDataField($pt.PivotFields('Units'), 'Sum', -4157)
      [void]$wb.Worksheets.Item('Data').Delete()
      if (-not $Before) { $pt.PivotFields('Region').PivotItems('East').Visible = $false; $pt.PivotFields('Product').Orientation = 2 }
      "$kind source $(try { $pt.SourceData } catch { 'none' }) area $($pt.TableRange1.Address($false, $false))"
      $wb.RemovePersonalInformation = $true
      $wb.SaveAs((Join-Path $Out "gone_$kind.xlsx"), 51)
    } catch { "FAILED $kind : $($_.Exception.Message)" }
    $wb.Close($false)
  }
} finally { $app.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($app); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
