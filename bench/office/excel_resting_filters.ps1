# Notes which selections of a pivot field count while the field lies on no axis, and how Excel names
# new slicer caches. Copies go to the output folder. The source is tests/fixtures/objects/pivot_slicer.xlsx.
param([string]$Source, [string]$Out)
$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory -Force $Out | Out-Null
$no = [Type]::Missing
$log = [System.Collections.Generic.List[string]]::new()
function Add-State($p, [string]$step) { $log.Add("$step | $(($p.TableRange1.Value2 | ForEach-Object { "$_" }) -join '|')") }
function Add-Slicer($book, $p, [string]$field) { $c = $book.SlicerCaches.Add2($p, $field); [void]$c.Slicers.Add($book.Worksheets.Item('Report'), $no, $no, $field, 10, 600, 144, 190); $c }
$app = New-Object -ComObject Excel.Application
try {
  $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.AskToUpdateLinks = $false
  $log.Add("build $($app.Version).$($app.Build)")
  $free = { param($wb, $p) foreach ($c in @($wb.SlicerCaches)) { $c.ClearManualFilter(); $c.Delete() }; $p.ClearAllFilters() }
  $hand = { param($p) $p.PivotFields('Region').Orientation = 1; $p.PivotFields('Region').Position = 1; $f = $p.PivotFields('Region'); [void]$app.Union($f.PivotItems('North').LabelRange, $f.PivotItems('South').LabelRange).Group() }
  $cases = [ordered]@{
    'objects deleted'        = { param($wb, $p) Add-State $p 'with objects'; foreach ($c in @($wb.SlicerCaches)) { $c.Delete() }; Add-State $p 'without objects'; [void]$p.RefreshTable() }
    'item, field off'        = { param($wb, $p) & $free $wb $p; $p.PivotFields('Region').Orientation = 1; $p.PivotFields('Region').PivotItems('South').Visible = $false; Add-State $p 'item hidden'; $p.PivotFields('Region').Orientation = 0 }
    'base item, base off'    = { param($wb, $p) & $free $wb $p; & $hand $p; $p.PivotFields('Region').PivotItems('South').Visible = $false; Add-State $p 'base item hidden'; $p.PivotFields('Region').Orientation = 0 }
    'group item, group off'  = { param($wb, $p) & $free $wb $p; & $hand $p; $p.PivotFields('Region2').PivotItems('West').Visible = $false; Add-State $p 'group item hidden'; $p.PivotFields('Region2').Orientation = 0 }
    'item off, slicer new'   = { param($wb, $p) & $free $wb $p; $p.PivotFields('Region').Orientation = 1; $p.PivotFields('Region').PivotItems('South').Visible = $false; $p.PivotFields('Region').Orientation = 0; $c = Add-Slicer $wb $p 'Region'; $log.Add("slicer | $(($c.SlicerItems | ForEach-Object { "$($_.Caption)[$(if ($_.Selected) {'s'} else {'-'})$(if ($_.HasData) {'d'} else {'-'})]" }) -join ' ')") }
    'dates off, slicer on dates' = { param($wb, $p) foreach ($c in @($wb.SlicerCaches)) { $c.Delete() }; $c = Add-Slicer $wb $p 'Date' }
    'dates off, timeline new' = { param($wb, $p) foreach ($c in @($wb.SlicerCaches)) { $c.Delete() }; $c = $wb.SlicerCaches.Add2($p, 'Date', $no, 2); [void]$c.Slicers.Add($wb.Worksheets.Item('Report'), $no, $no, 'Date', 10, 600, 300, 130); $log.Add("timeline | $($c.TimelineState.StartDate) to $($c.TimelineState.EndDate) $($c.FilterCleared)") }
  }
  $number = 0
  foreach ($name in $cases.Keys) {
    $number++
    $wb = $app.Workbooks.Open($Source, 0, $true)
    try {
      $p = $wb.Worksheets.Item('Report').PivotTables(1)
      try { [void](& $cases[$name] $wb $p) } catch { $log.Add("$name | REFUSED $($_.Exception.Message)") }
      Add-State $p $name; [void]$p.RefreshTable(); Add-State $p "$name, refreshed"
      $wb.RemovePersonalInformation = $true; $wb.SaveAs((Join-Path $Out ("r{0:00}.xlsx" -f $number)), 51)
    } catch { $log.Add("$name | ERROR $($_.Exception.Message) line $($_.InvocationInfo.ScriptLineNumber)") }
    $wb.Close($false)
  }
  foreach ($title in 'Net (%)', '(Net) x', 'Net %%', 'Net.Sum', 'Net_', '1st', 'A-B', "N`u{e4}me) 2)", 'Net ') {
    $wb = $app.Workbooks.Open($Source, 0, $true)
    try {
      foreach ($c in @($wb.SlicerCaches)) { $c.Delete() }
      $wb.Worksheets.Item('Sheet1').Range('A1').Value2 = $title
      $p = $wb.Worksheets.Item('Report').PivotTables(1); [void]$p.RefreshTable()
      $c = Add-Slicer $wb $p $title; $log.Add("name '$title' -> $($c.Name) / $($c.Slicers.Item(1).Name)")
    } catch { $log.Add("name '$title' | ERROR $($_.Exception.Message)") }
    $wb.Close($false)
  }
} catch { $log.Add("ERROR $($_.Exception.Message) line $($_.InvocationInfo.ScriptLineNumber)") }
finally { $app.Quit(); [void][Runtime.InteropServices.Marshal]::ReleaseComObject($app) }
$log | Set-Content (Join-Path $Out 'answers.txt')
