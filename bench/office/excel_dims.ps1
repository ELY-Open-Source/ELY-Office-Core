# Notes after every step which items of pivot slicers Excel shows as chosen and with data. Saves nothing.
# The source is tests/fixtures/objects/pivot_slicer.xlsx. The answers stand in crates/eoc/tests/sheet_objects/pivots.rs.
param([string]$Source, [string]$Out)
$ErrorActionPreference = 'Stop'
$log = [System.Collections.Generic.List[string]]::new()
function Add-State($book, [string]$step) {
  foreach ($c in $book.SlicerCaches) { if ($c.SlicerCacheType -ne 2) { $log.Add("$step | $($c.Name): " + (($c.SlicerItems | ForEach-Object { "$($_.Name)[$(if ($_.Selected) {'s'} else {'-'})$(if ($_.HasData) {'d'} else {'-'})]" }) -join ' ')) } }
  $log.Add("$step | pivot " + (($book.Worksheets.Item('Report').PivotTables(1).TableRange1.Value2 | ForEach-Object { "$_" }) -join '|'))
}
$app = New-Object -ComObject Excel.Application
try {
  $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.AskToUpdateLinks = $false
  $log.Add("build $($app.Version).$($app.Build)")
  foreach ($mode in 'plain','product first') {
    $wb = $app.Workbooks.Open($Source, 0, $true)
    $pivot = $wb.Worksheets.Item('Report').PivotTables(1)
    $time = $wb.SlicerCaches.Item('NativeTimeline_Date'); $region = $wb.SlicerCaches.Item('Slicer_Region')
    Add-State $wb "$mode 1 opened"
    if ($mode -ne 'plain') {
      $cache = $wb.SlicerCaches.Add2($pivot, 'Product'); [void]$cache.Slicers.Add($wb.Worksheets.Item('Report'), [Type]::Missing, 'P', 'Product', 10, 500, 144, 190)
      Add-State $wb "$mode 2 product added"
    }
    $time.TimelineState.SetFilterDateRange('3/1/2024', '3/31/2024'); Add-State $wb "$mode 3 March"
    $time.ClearDateFilter(); Add-State $wb "$mode 4 all days"
    $time.TimelineState.SetFilterDateRange('3/1/2024', '3/31/2024'); Add-State $wb "$mode 5 March again"
    $region.SlicerItems.Item('South').Selected = $false; Add-State $wb "$mode 6 South off"
    $region.ClearManualFilter(); Add-State $wb "$mode 7 all regions"
    [void]$pivot.RefreshTable(); Add-State $wb "$mode 8 refreshed"
    $time.ClearDateFilter(); Add-State $wb "$mode 9 all days"
    $time.TimelineState.SetFilterDateRange('7/1/2024', '8/31/2024'); Add-State $wb "$mode 10 July and August"
    [void]$pivot.RefreshTable(); Add-State $wb "$mode 11 refreshed"
    $wb.Close($false)
  }
  $steps = [ordered]@{
    'label filter'   = { param($wb, $p) $p.PivotFields('Product').PivotItems('Ink').Visible = $false }
    'label filter cleared' = { param($wb, $p) $p.PivotFields('Product').PivotItems('Ink').Visible = $false; $p.PivotFields('Product').ClearAllFilters() }
    'region sort'    = { param($wb, $p) $wb.SlicerCaches.Item('Slicer_Region').SortItems = 3 }
    'region marks'   = { param($wb, $p) $wb.SlicerCaches.Item('Slicer_Region').CrossFilterType = 3 }
    'region marks none' = { param($wb, $p) $wb.SlicerCaches.Item('Slicer_Region').CrossFilterType = 1 }
    'region marks none and back' = { param($wb, $p) $wb.SlicerCaches.Item('Slicer_Region').CrossFilterType = 1; $wb.SlicerCaches.Item('Slicer_Region').CrossFilterType = 2 }
    'timeline removed' = { param($wb, $p) $wb.SlicerCaches.Item('NativeTimeline_Date').Delete() }
    'product clicked' = { param($wb, $p) $wb.SlicerCaches.Item('Slicer_Product').SlicerItems.Item('Ink').Selected = $false }
    'product cleared' = { param($wb, $p) $c = $wb.SlicerCaches.Item('Slicer_Product'); $c.SlicerItems.Item('Ink').Selected = $false; $c.ClearManualFilter() }
    'product clear without choice' = { param($wb, $p) $wb.SlicerCaches.Item('Slicer_Product').ClearManualFilter() }
    'product removed' = { param($wb, $p) $wb.SlicerCaches.Item('Slicer_Product').Delete() }
    'region caption' = { param($wb, $p) $wb.SlicerCaches.Item('Slicer_Region').Slicers.Item(1).Caption = 'X' }
    'field moved'    = { param($wb, $p) $p.PivotFields('Region').Orientation = 2 }
  }
  foreach ($name in $steps.Keys) {
    $wb = $app.Workbooks.Open($Source, 0, $true)
    try {
      $pivot = $wb.Worksheets.Item('Report').PivotTables(1)
      $cache = $wb.SlicerCaches.Add2($pivot, 'Product'); [void]$cache.Slicers.Add($wb.Worksheets.Item('Report'), [Type]::Missing, 'P', 'Product', 10, 500, 144, 190)
      [void]$wb.SlicerCaches.Item('NativeTimeline_Date').TimelineState.SetFilterDateRange('3/1/2024', '3/31/2024')
      [void](& $steps[$name] $wb $pivot); Add-State $wb $name
    } catch { $log.Add("$name ERROR $($_.Exception.Message)") }
    $wb.Close($false)
  }
} catch { $log.Add("ERROR $($_.Exception.Message) line $($_.InvocationInfo.ScriptLineNumber)") }
finally { $app.Quit(); [void][Runtime.InteropServices.Marshal]::ReleaseComObject($app) }
$log | Set-Content $Out
