# Pivot tables on a table, a name and whole columns, and two on one cache, before (-Before) and after the source changes.
param([string]$Out, [string[]]$Only, [switch]$Before)
$ErrorActionPreference = 'Stop'
$app = New-Object -ComObject Excel.Application
try {
  $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.AskToUpdateLinks = $false
  "build $($app.Version).$($app.Build)"
  $regions = 'North', 'South', 'East', 'West'; $products = 'Pen', 'Ink', 'Cap'
  function Fill($ws, $row, $i) {
    $line = $regions[($i * 7) % 4], $products[($i * 5) % 3], (1 + ($i * 11) % 17)
    for ($c = 0; $c -lt 3; $c++) { $ws.Cells.Item($row, $c + 1).Formula = [string]$line[$c] }
  }
  function Source($wb) {
    $ws = $wb.Worksheets.Item(1); $ws.Name = 'Data'; $c = 1
    foreach ($h in 'Region', 'Product', 'Units') { $ws.Cells.Item(1, $c).Formula = $h; $c++ }
    for ($i = 0; $i -lt 12; $i++) { Fill $ws ($i + 2) $i }
    $wb.Worksheets.Add().Name = 'Report'
    return $ws
  }
  function Pivot($wb, $cache, $at, $name, $row) {
    $pt = $cache.CreatePivotTable($at, $name); $pt.PivotFields($row).Orientation = 1
    [void]$pt.AddDataField($pt.PivotFields('Units'), 'Sum', -4157); return $pt
  }
  function Shown($pt) { ($pt.TableRange1.Value2 | ForEach-Object { if ($null -eq $_) { '_' } else { $_ } }) -join '|' }
  function Case($name, [scriptblock]$body) {
    if ($Only -and $name -notin $Only) { return }
    $wb = $app.Workbooks.Add()
    try {
      & $body $wb
      $wb.RemovePersonalInformation = $true
      $wb.SaveAs((Join-Path $Out "$name.xlsx"), 51); "saved $name"
    } catch { "FAILED $name : $($_.Exception.Message)" }
    $wb.Close($false)
  }
  Case 'source_table' { param($wb) $ws = Source $wb
    $lo = $ws.ListObjects.Add(1, $ws.Range('A1:C13'), [Type]::Missing, 1); $lo.Name = 'Sales'
    $pt = Pivot $wb ($wb.PivotCaches().Create(1, 'Sales')) "'Report'!R1C1" 'Totals' 'Region'; "  source $($pt.SourceData) first $(Shown $pt)"
    if (-not $Before) { [void]$lo.ListRows.Add(); Fill $ws 14 12; $ws.Range('A14').Formula = 'Centre'; [void]$pt.RefreshTable(); "  table $($lo.Range.Address()) refreshed $(Shown $pt)" } }
  Case 'source_name' { param($wb) $ws = Source $wb
    [void]$wb.Names.Add('Lines', "='Data'!`$A`$1:`$C`$13")
    $pt = Pivot $wb ($wb.PivotCaches().Create(1, 'Lines')) "'Report'!R1C1" 'Totals' 'Region'; "  source $($pt.SourceData) first $(Shown $pt)"
    if (-not $Before) { Fill $ws 14 12; $wb.Names.Item('Lines').RefersTo = "='Data'!`$A`$1:`$C`$14"; [void]$pt.RefreshTable(); "  refreshed $(Shown $pt)" } }
  Case 'source_columns' { param($wb) $ws = Source $wb
    $pt = Pivot $wb ($wb.PivotCaches().Create(1, $ws.Range('A:C'))) "'Report'!R1C1" 'Totals' 'Region'; "  source $($pt.SourceData) first $(Shown $pt)"
    if (-not $Before) { Fill $ws 14 12; [void]$pt.RefreshTable(); "  refreshed $(Shown $pt)" } }
  Case 'source_long' { param($wb) $ws = Source $wb
    $pt = Pivot $wb ($wb.PivotCaches().Create(1, "'Data'!R1C1:R30C3")) "'Report'!R1C1" 'Totals' 'Region'; "  records $($pt.PivotCache().RecordCount) first $(Shown $pt)"
    if (-not $Before) { $ws.Range('E25').Formula = '1'; [void]$pt.RefreshTable(); "  with E25 $($pt.PivotCache().RecordCount)"; $ws.Range('C20').Formula = '5'; [void]$pt.RefreshTable(); "  with C20 $($pt.PivotCache().RecordCount) $(Shown $pt)" } }
  Case 'source_renamed' { param($wb) $ws = Source $wb
    $lo = $ws.ListObjects.Add(1, $ws.Range('A1:C13'), [Type]::Missing, 1); $lo.Name = 'Sales'
    $pt = Pivot $wb ($wb.PivotCaches().Create(1, 'Sales')) "'Report'!R1C1" 'Totals' 'Region'
    if (-not $Before) { $lo.Name = 'Orders'; "  renamed: source $($pt.SourceData)"; $ws.Range('C3').Formula = '100'; [void]$pt.RefreshTable(); "  refreshed $(Shown $pt)" } }
  Case 'source_unlisted' { param($wb) $ws = Source $wb
    $lo = $ws.ListObjects.Add(1, $ws.Range('A1:C13'), [Type]::Missing, 1); $lo.Name = 'Sales'
    $pt = Pivot $wb ($wb.PivotCaches().Create(1, 'Sales')) "'Report'!R1C1" 'Totals' 'Region'
    if (-not $Before) { $lo.Unlist(); "  a range now: source $($pt.SourceData)"; $ws.Range('C3').Formula = '100'; try { [void]$pt.RefreshTable(); "  refreshed $(Shown $pt)" } catch { "  refused $($_.Exception.Message)" } } }
  Case 'source_totals' { param($wb) $ws = Source $wb
    $lo = $ws.ListObjects.Add(1, $ws.Range('A1:C13'), [Type]::Missing, 1); $lo.Name = 'Sales'; $lo.ShowTotals = $true
    $pt = Pivot $wb ($wb.PivotCaches().Create(1, 'Sales')) "'Report'!R1C1" 'Totals' 'Region'; "  records $($pt.PivotCache().RecordCount) $(Shown $pt)"
    if (-not $Before) { $c = $lo.ListColumns.Add(2); $c.Name = 'Extra'; [void]$pt.RefreshTable(); "  column added $($pt.PivotFields().Count) $(Shown $pt)" } }
  Case 'source_shared' { param($wb) $ws = Source $wb
    $cache = $wb.PivotCaches().Create(1, "'Data'!R1C1:R13C3"); $a = Pivot $wb $cache "'Report'!R1C1" 'First' 'Region'; $b = Pivot $wb $cache "'Report'!R1C6" 'Second' 'Product'
    "  caches $($wb.PivotCaches().Count) $(Shown $a) / $(Shown $b)"
    if (-not $Before) { $ws.Range('A2').Formula = 'Centre'; $ws.Range('C3').Formula = '100'; [void]$a.RefreshTable(); "  first refreshed $(Shown $a) / $(Shown $b)" } }
  Case 'source_shared_group' { param($wb) $ws = Source $wb
    $cache = $wb.PivotCaches().Create(1, "'Data'!R1C1:R13C3"); $both = foreach ($n in 'First', 'Second') { $pt = $cache.CreatePivotTable("'Report'!R1C$(1 + 5 * [int]($n -eq 'Second'))", $n); $pt.PivotFields('Units').Orientation = 1; [void]$pt.AddDataField($pt.PivotFields('Region'), 'Count', -4112); $pt }
    $a, $b = $both
    [void]$a.PivotFields('Units').DataRange.Cells.Item(1, 1).Group($true, $true, 5)
    "  caches $($wb.PivotCaches().Count) $(Shown $a) / $(Shown $b)"
    if (-not $Before) { $ws.Range('C3').Formula = '30'; [void]$a.RefreshTable(); "  first refreshed $(Shown $a) / $(Shown $b)" } }
  Case 'source_open' { param($wb) $ws = Source $wb
    $pt = Pivot $wb ($wb.PivotCaches().Create(1, "'Data'!R1C1:R13C3")) "'Report'!R1C1" 'Totals' 'Region'; $pt.PivotCache().RefreshOnFileOpen = $true; "  first $(Shown $pt)" }
  Case 'source_unsaved' { param($wb) $ws = Source $wb
    $pt = Pivot $wb ($wb.PivotCaches().Create(1, "'Data'!R1C1:R13C3")) "'Report'!R1C1" 'Totals' 'Region'; $pt.SaveData = $false; "  first $(Shown $pt)" }
} finally { $app.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($app); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
