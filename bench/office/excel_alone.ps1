# Notes what Excel does with a slicer and a timeline after the worksheet of their only pivot table is deleted.
# The source is tests/fixtures/objects/pivot_slicer.xlsx. Copies go to the output folder.
param([string]$Source, [string]$Out)
$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory -Force $Out | Out-Null
$no = [Type]::Missing
$log = [System.Collections.Generic.List[string]]::new()
function Add-State($book, [string]$step) {
  foreach ($c in $book.SlicerCaches) {
    $state = if ($c.SlicerCacheType -eq 2) { try { "$($c.TimelineState.StartDate) to $($c.TimelineState.EndDate) filter $($c.TimelineState.FilterType)" } catch { "no state: $($_.Exception.Message)" } } else { ($c.SlicerItems | ForEach-Object { "$($_.Name)[$(if ($_.Selected) {'s'} else {'-'})$(if ($_.HasData) {'d'} else {'-'})]" }) -join ' ' }
    $log.Add("$step | $($c.Name) -> $($c.PivotTables.Count) pivots, $($c.Slicers.Count) objects | $state")
  }
  foreach ($ws in $book.Worksheets) { foreach ($s in $ws.Shapes) { $log.Add("$step | $($ws.Name) | $($s.Name) $([Math]::Round($s.Left)) $([Math]::Round($s.Top)) $([Math]::Round($s.Width)) $([Math]::Round($s.Height))") }; foreach ($p in $ws.PivotTables()) { $log.Add("$step | $($ws.Name)!$($p.Name) | $(($p.TableRange1.Value2 | ForEach-Object { "$_" }) -join '|')") } }
}
$app = New-Object -ComObject Excel.Application
try {
  $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.AskToUpdateLinks = $false
  $log.Add("build $($app.Version).$($app.Build)")
  $cases = [ordered]@{
    'deleted' = { param($wb) }
    'item clicked' = { param($wb) $wb.SlicerCaches.Item('Slicer_Region').SlicerItems.Item('South').Selected = $false }
    'cleared' = { param($wb) $wb.SlicerCaches.Item('Slicer_Region').ClearManualFilter() }
    'march' = { param($wb) $wb.SlicerCaches.Item('NativeTimeline_Date').TimelineState.SetFilterDateRange('3/1/2024', '3/31/2024') }
    'all days' = { param($wb) $wb.SlicerCaches.Item('NativeTimeline_Date').ClearDateFilter() }
    'sorted down' = { param($wb) $wb.SlicerCaches.Item('Slicer_Region').SortItems = 3 }
    'caption' = { param($wb) $wb.SlicerCaches.Item('Slicer_Region').Slicers.Item(1).Caption = 'X'; $wb.SlicerCaches.Item('Slicer_Region').Slicers.Item(1).NumberOfColumns = 2 }
    'slicer removed' = { param($wb) $wb.SlicerCaches.Item('Slicer_Region').Delete() }
    'both removed' = { param($wb) $wb.SlicerCaches.Item('Slicer_Region').Delete(); $wb.SlicerCaches.Item('NativeTimeline_Date').Delete() }
    'refreshed' = { param($wb) $wb.Worksheets.Item('Sheet1').Range('A2').Value2 = 'Centre'; $wb.RefreshAll(); $log.Add("refreshed | caches $($wb.PivotCaches().Count)") }
    'new pivot, same cells' = { param($wb) $d = $wb.Worksheets.Item('Sheet1'); $c = $wb.PivotCaches().Create(1, "'Sheet1'!R1C1:R9C4"); $p = $c.CreatePivotTable($wb.Worksheets.Item('View').Range('L20'), 'New'); $p.PivotFields('Product').Orientation = 1; [void]$p.AddDataField($p.PivotFields('Amount'), 'Sum2', -4157); $log.Add("new pivot | index $($p.CacheIndex) caches $($wb.PivotCaches().Count)"); foreach ($n in 'Slicer_Region','NativeTimeline_Date') { $wb.SlicerCaches.Item($n).PivotTables.AddPivotTable($p) } }
    'pivot from the kept cache' = { param($wb) $log.Add("kept cache | caches $($wb.PivotCaches().Count)"); $c = $wb.PivotCaches().Item(1); $p = $c.CreatePivotTable($wb.Worksheets.Item('View').Range('L20'), 'New'); $p.PivotFields('Product').Orientation = 1; [void]$p.AddDataField($p.PivotFields('Amount'), 'Sum2', -4157); foreach ($n in 'Slicer_Region','NativeTimeline_Date') { $wb.SlicerCaches.Item($n).PivotTables.AddPivotTable($p) } }
    'data sheet deleted too' = { param($wb) $wb.Worksheets.Item('Sheet1').Delete() }
  }
  $number = 0
  foreach ($name in $cases.Keys) {
    $number++
    $wb = $app.Workbooks.Open($Source, 0, $true)
    try {
      $view = $wb.Worksheets.Add($no, $wb.Worksheets.Item($wb.Worksheets.Count)); $view.Name = 'View'
      [void]$wb.SlicerCaches.Item('Slicer_Region').Slicers.Add($view, $no, 'R2', 'Region', 20, 30, 144, 190)
      [void]$wb.SlicerCaches.Item('NativeTimeline_Date').Slicers.Add($view, $no, 'D2', 'Date', 20, 250, 300, 130)
      $wb.Worksheets.Item('Report').Delete()
      try { [void](& $cases[$name] $wb) } catch { $log.Add("$name | REFUSED $($_.Exception.Message)") }
      Add-State $wb $name
      $file = Join-Path $Out ("a{0:00}.xlsx" -f $number); $wb.RemovePersonalInformation = $true; $wb.SaveAs($file, 51); $wb.Close($false)
      $wb = $app.Workbooks.Open($file, 0, $true); Add-State $wb "$name, reopened"
    } catch { $log.Add("$name | ERROR $($_.Exception.Message) line $($_.InvocationInfo.ScriptLineNumber)") }
    $wb.Close($false)
  }
} catch { $log.Add("ERROR $($_.Exception.Message) line $($_.InvocationInfo.ScriptLineNumber)") }
finally { $app.Quit(); [void][Runtime.InteropServices.Marshal]::ReleaseComObject($app) }
$log | Set-Content (Join-Path $Out 'answers.txt')
