# Notes what Excel does when pivot tables are connected to one slicer or timeline and released again.
# The source is tests/fixtures/objects/pivot_slicer.xlsx. Copies with the connections go to the output folder.
param([string]$Source, [string]$Out)
$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory -Force $Out | Out-Null
$no = [Type]::Missing
$log = [System.Collections.Generic.List[string]]::new()
function Get-Report($p) { ($p.TableRange1.Value2 | ForEach-Object { "$_" }) -join '|' }
function Add-State($book, [string]$step) {
  foreach ($c in $book.SlicerCaches) {
    $links = (1..[Math]::Max(1, $c.PivotTables.Count) | ForEach-Object { if ($c.PivotTables.Count) { $c.PivotTables.Item($_).Name } }) -join ','
    $state = if ($c.SlicerCacheType -eq 2) { "$($c.TimelineState.StartDate) to $($c.TimelineState.EndDate)" } else { ($c.SlicerItems | ForEach-Object { "$($_.Name)[$(if ($_.Selected) {'s'} else {'-'})$(if ($_.HasData) {'d'} else {'-'})]" }) -join ' ' }
    $log.Add("$step | $($c.Name) -> $links | $state")
  }
  foreach ($ws in $book.Worksheets) { foreach ($p in $ws.PivotTables()) { $log.Add("$step | $($ws.Name)!$($p.Name) | $(Get-Report $p)") } }
}
function New-Report($book, $cache, [string]$sheet, [string]$name, [string]$row) {
  $ws = $book.Worksheets.Add($no, $book.Worksheets.Item($book.Worksheets.Count)); $ws.Name = $sheet
  $p = $cache.CreatePivotTable($ws.Range('A3'), $name)
  $p.PivotFields($row).Orientation = 1; [void]$p.AddDataField($p.PivotFields('Amount'), "Total $name", -4157)
  $p
}
$app = New-Object -ComObject Excel.Application
try {
  $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.AskToUpdateLinks = $false
  $log.Add("build $($app.Version).$($app.Build)")
  $cases = [ordered]@{
    'plain'         = { param($wb, $one, $two) $wb.SlicerCaches.Item('Slicer_Region').PivotTables.AddPivotTable($two) }
    'own filter'    = { param($wb, $one, $two) $two.PivotFields('Region').Orientation = 3; $two.PivotFields('Region').CurrentPage = 'East'; $wb.SlicerCaches.Item('Slicer_Region').PivotTables.AddPivotTable($two) }
    'field on rows' = { param($wb, $one, $two) $two.PivotFields('Region').Orientation = 1; $wb.SlicerCaches.Item('Slicer_Region').PivotTables.AddPivotTable($two) }
    'timeline'      = { param($wb, $one, $two) $wb.SlicerCaches.Item('NativeTimeline_Date').PivotTables.AddPivotTable($two) }
    'both'          = { param($wb, $one, $two) foreach ($n in 'Slicer_Region','NativeTimeline_Date') { $wb.SlicerCaches.Item($n).PivotTables.AddPivotTable($two) } }
    'both, clicked' = { param($wb, $one, $two) foreach ($n in 'Slicer_Region','NativeTimeline_Date') { $wb.SlicerCaches.Item($n).PivotTables.AddPivotTable($two) }; $wb.SlicerCaches.Item('Slicer_Region').SlicerItems.Item('South').Selected = $false }
    'released'      = { param($wb, $one, $two) $c = $wb.SlicerCaches.Item('Slicer_Region'); $c.PivotTables.AddPivotTable($two); $c.PivotTables.RemovePivotTable($two) }
    'first released' = { param($wb, $one, $two) $c = $wb.SlicerCaches.Item('Slicer_Region'); $c.PivotTables.AddPivotTable($two); $c.PivotTables.RemovePivotTable($one) }
    'all released'  = { param($wb, $one, $two) $wb.SlicerCaches.Item('Slicer_Region').PivotTables.RemovePivotTable($one) }
    'all released, connected again' = { param($wb, $one, $two) $c = $wb.SlicerCaches.Item('Slicer_Region'); $c.PivotTables.RemovePivotTable($one); $c.PivotTables.AddPivotTable($two) }
    'timeline released' = { param($wb, $one, $two) $c = $wb.SlicerCaches.Item('NativeTimeline_Date'); $c.PivotTables.AddPivotTable($two); $c.PivotTables.RemovePivotTable($two) }
    'slicer deleted' = { param($wb, $one, $two) $c = $wb.SlicerCaches.Item('Slicer_Region'); $c.PivotTables.AddPivotTable($two); $c.Delete() }
    'other cache'   = { param($wb, $one, $two) $d = $wb.PivotCaches().Create(1, "'" + $wb.Worksheets.Item(2).Name + "'!" + $wb.Worksheets.Item(2).UsedRange.Address($true, $true, -4150)); $three = New-Report $wb $d 'Third' 'Three' 'Product'; $log.Add("other cache | index $($one.CacheIndex) $($three.CacheIndex)"); $wb.SlicerCaches.Item('Slicer_Region').PivotTables.AddPivotTable($three) }
    'second slicer' = { param($wb, $one, $two) $wb.SlicerCaches.Item('Slicer_Region').PivotTables.AddPivotTable($two); $c = $wb.SlicerCaches.Add2($two, 'Region'); $log.Add("second slicer | cache $($c.Name)"); [void]$c.Slicers.Add($wb.Worksheets.Item('Second'), $no, $no, 'Region', 10, 300, 144, 190) }
    'protected'     = { param($wb, $one, $two) $wb.SlicerCaches.Item('Slicer_Region').PivotTables.AddPivotTable($two); $wb.Worksheets.Item('Second').Protect(); $wb.SlicerCaches.Item('Slicer_Region').SlicerItems.Item('South').Selected = $false }
    'protected connect' = { param($wb, $one, $two) $wb.Worksheets.Item('Second').Protect(); $wb.SlicerCaches.Item('Slicer_Region').PivotTables.AddPivotTable($two) }
    'sheet deleted' = { param($wb, $one, $two) $wb.SlicerCaches.Item('Slicer_Region').PivotTables.AddPivotTable($two); $wb.Worksheets.Item('Second').Delete() }
    'slicer sheet left' = { param($wb, $one, $two) $c = $wb.SlicerCaches.Item('Slicer_Region'); $c.PivotTables.AddPivotTable($two); [void]$c.Slicers.Add($wb.Worksheets.Item('Second'), $no, 'R2', 'Region', 10, 300, 144, 190); $wb.Worksheets.Item('Report').Delete() }
    'only pivot sheet deleted' = { param($wb, $one, $two) [void]$wb.SlicerCaches.Item('Slicer_Region').Slicers.Add($wb.Worksheets.Item('Second'), $no, 'R2', 'Region', 10, 300, 144, 190); $wb.Worksheets.Item('Report').Delete() }
    'two periods, refreshed' = { param($wb, $one, $two) $wb.SlicerCaches.Item('Slicer_Region').PivotTables.AddPivotTable($two); [void]$one.RefreshTable() }
    'field on rows, released' = { param($wb, $one, $two) $two.PivotFields('Region').Orientation = 1; $c = $wb.SlicerCaches.Item('Slicer_Region'); $c.PivotTables.AddPivotTable($two); $c.PivotTables.RemovePivotTable($two) }
    'product slicer, region connected' = { param($wb, $one, $two) $c = $wb.SlicerCaches.Add2($two, 'Product'); [void]$c.Slicers.Add($wb.Worksheets.Item('Second'), $no, $no, 'Product', 10, 300, 144, 190); [void]$wb.SlicerCaches.Item('NativeTimeline_Date').PivotTables.AddPivotTable($two); Add-State $wb 'product slicer, timeline connected'; $wb.SlicerCaches.Item('Slicer_Region').PivotTables.AddPivotTable($two) }
    'product slicer, region released' = { param($wb, $one, $two) $c = $wb.SlicerCaches.Add2($two, 'Product'); [void]$c.Slicers.Add($wb.Worksheets.Item('Second'), $no, $no, 'Product', 10, 300, 144, 190); foreach ($n in 'NativeTimeline_Date','Slicer_Region') { $wb.SlicerCaches.Item($n).PivotTables.AddPivotTable($two) }; $wb.SlicerCaches.Item('Slicer_Region').PivotTables.RemovePivotTable($two) }
    'product slicer, timeline released' = { param($wb, $one, $two) $c = $wb.SlicerCaches.Add2($two, 'Product'); [void]$c.Slicers.Add($wb.Worksheets.Item('Second'), $no, $no, 'Product', 10, 300, 144, 190); foreach ($n in 'NativeTimeline_Date','Slicer_Region') { $wb.SlicerCaches.Item($n).PivotTables.AddPivotTable($two) }; $wb.SlicerCaches.Item('NativeTimeline_Date').PivotTables.RemovePivotTable($two) }
    'second renamed' = { param($wb, $one, $two) $wb.SlicerCaches.Item('Slicer_Region').PivotTables.AddPivotTable($two); $two.Name = 'Other' }
    'source of the second changed' = { param($wb, $one, $two) $wb.SlicerCaches.Item('Slicer_Region').PivotTables.AddPivotTable($two); $d = $wb.Worksheets.Item(2); $log.Add("source | $($two.SourceData)"); $two.ChangePivotCache($wb.PivotCaches().Create(1, "'$($d.Name)'!R1C1:R7C4")) }
    'source of the only one changed' = { param($wb, $one, $two) $d = $wb.Worksheets.Item(2); $wb.SlicerCaches.Item('NativeTimeline_Date').Delete(); $one.ChangePivotCache($wb.PivotCaches().Create(1, "'$($d.Name)'!R1C1:R7C4")) }
    'source of both changed' = { param($wb, $one, $two) $wb.SlicerCaches.Item('Slicer_Region').PivotTables.AddPivotTable($two); $d = $wb.Worksheets.Item(2); $c = $wb.PivotCaches().Create(1, "'$($d.Name)'!R1C1:R7C4"); $two.ChangePivotCache($c); $one.ChangePivotCache($two.PivotCache()) }
    'region grouped in the first' = { param($wb, $one, $two) $wb.SlicerCaches.Item('Slicer_Region').PivotTables.AddPivotTable($two); $one.PivotFields('Region').Orientation = 1; $wb.SlicerCaches.Item('Slicer_Region').ClearManualFilter(); $f = $one.PivotFields('Region'); $ws = $one.Parent; $a = $f.PivotItems('North').LabelRange; $b = $f.PivotItems('South').LabelRange; [void]$app.Union($a, $b).Group(); $log.Add("grouped | first $(($one.PivotFields() | ForEach-Object { $_.Name }) -join ',') second $(($two.PivotFields() | ForEach-Object { $_.Name }) -join ',')") }
    'two cleared' = { param($wb, $one, $two) $wb.SlicerCaches.Item('Slicer_Region').PivotTables.AddPivotTable($two); $wb.SlicerCaches.Item('Slicer_Region').ClearManualFilter() }
    'labels of the second' = { param($wb, $one, $two) $wb.SlicerCaches.Item('Slicer_Region').PivotTables.AddPivotTable($two); $two.PivotFields('Region').Orientation = 1; $two.PivotFields('Region').PivotItems('South').Visible = $false }
  }
  $number = 0
  foreach ($name in $cases.Keys) {
    $number++
    $wb = $app.Workbooks.Open($Source, 0, $true)
    try {
      $one = $wb.Worksheets.Item('Report').PivotTables(1)
      $two = New-Report $wb $one.PivotCache() 'Second' 'Two' 'Product'
      if ($name -eq 'plain') { Add-State $wb 'start' }
      try { [void](& $cases[$name] $wb $one $two) } catch { $log.Add("$name | REFUSED $($_.Exception.Message)") }
      Add-State $wb $name
      $file = Join-Path $Out ("c{0:00}.xlsx" -f $number); $log.Add("$name | file c$('{0:00}' -f $number)")
      $wb.RemovePersonalInformation = $true; $wb.SaveAs($file, 51)
    } catch { $log.Add("$name | ERROR $($_.Exception.Message) line $($_.InvocationInfo.ScriptLineNumber)") }
    $wb.Close($false)
  }
} catch { $log.Add("ERROR $($_.Exception.Message) line $($_.InvocationInfo.ScriptLineNumber)") }
finally { $app.Quit(); [void][Runtime.InteropServices.Marshal]::ReleaseComObject($app) }
$log | Set-Content (Join-Path $Out 'answers.txt')
