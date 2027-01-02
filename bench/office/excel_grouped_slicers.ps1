# Notes how slicers and timelines behave on grouped pivot fields. Copies go to the output folder.
# The source is tests/fixtures/objects/pivot_slicer.xlsx.
param([string]$Source, [string]$Out)
$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory -Force $Out | Out-Null
$no = [Type]::Missing
$log = [System.Collections.Generic.List[string]]::new()
function Add-State($book, $p, [string]$step) {
  $log.Add("$step | fields $(($p.PivotFields() | ForEach-Object { $_.Name }) -join ',')")
  foreach ($c in $book.SlicerCaches) {
    $state = if ($c.SlicerCacheType -eq 2) { "$($c.TimelineState.StartDate) to $($c.TimelineState.EndDate)" } else { ($c.SlicerItems | ForEach-Object { "$($_.Caption)[$(if ($_.Selected) {'s'} else {'-'})$(if ($_.HasData) {'d'} else {'-'})]" }) -join ' ' }
    $log.Add("$step | $($c.Name) source '$($c.SourceName)' caption '$($c.Slicers.Item(1).Caption)' | $state")
  }
  $log.Add("$step | pivot $(($p.TableRange1.Value2 | ForEach-Object { "$_" }) -join '|')")
}
function Add-Slicer($book, $p, [string]$field) { $c = $book.SlicerCaches.Add2($p, $field); [void]$c.Slicers.Add($book.Worksheets.Item('Report'), $no, $no, $field, 10, 600, 144, 190); $c }
$app = New-Object -ComObject Excel.Application
try {
  $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.AskToUpdateLinks = $false
  $log.Add("build $($app.Version).$($app.Build)")
  $hand = { param($p) $p.PivotFields('Region').Orientation = 1; $p.PivotFields('Region').Position = 1; $f = $p.PivotFields('Region'); [void]$app.Union($f.PivotItems('North').LabelRange, $f.PivotItems('South').LabelRange).Group() }
  $months = { param($p, $parts) $p.PivotFields('Date').Orientation = 1; $p.PivotFields('Date').Position = 1; [void]$p.PivotFields('Date').DataRange.Cells.Item(1).Group($true, $true, 1, $parts) }
  $numbers = { param($p) $p.PivotFields('Amount').Orientation = 1; $p.PivotFields('Amount').Position = 1; [void]$p.PivotFields('Amount').DataRange.Cells.Item(1).Group(0, 80, 20) }
  $m = @($false, $false, $false, $false, $true, $false, $false); $mq = @($false, $false, $false, $false, $true, $true, $false); $myd = @($false, $false, $false, $true, $true, $false, $true)
  $cases = [ordered]@{
    'hand, group field'   = { param($wb, $p) & $hand $p; $c = Add-Slicer $wb $p 'Region2'; Add-State $wb $p 'hand, group field, new'; $c.SlicerItems.Item('Group1').Selected = $false }
    'hand, base field'    = { param($wb, $p) & $hand $p; $c = Add-Slicer $wb $p 'Region'; Add-State $wb $p 'hand, base field, new'; $c.SlicerItems.Item('North').Selected = $false }
    'hand, both'          = { param($wb, $p) & $hand $p; $a = Add-Slicer $wb $p 'Region2'; $b = Add-Slicer $wb $p 'Region'; $a.SlicerItems.Item('Group1').Selected = $false; Add-State $wb $p 'hand, both, group off'; $b.SlicerItems.Item('East').Selected = $false }
    'months'              = { param($wb, $p) & $months $p $m; $c = Add-Slicer $wb $p 'Months (Date)'; Add-State $wb $p 'months, new'; $c.SlicerItems.Item(3).Selected = $false }
    'months and quarters, outer' = { param($wb, $p) & $months $p $mq; $log.Add("months and quarters | $(($p.PivotFields() | ForEach-Object { $_.Name }) -join ',')"); $c = Add-Slicer $wb $p 'Quarters (Date)'; Add-State $wb $p 'months and quarters, outer, new'; $c.SlicerItems.Item(1).Selected = $false }
    'months and quarters, inner' = { param($wb, $p) & $months $p $mq; $c = Add-Slicer $wb $p 'Months (Date)'; [void](Add-Slicer $wb $p 'Quarters (Date)'); Add-State $wb $p 'months and quarters, inner, new'; $c.SlicerItems.Item(3).Selected = $false }
    'days, months, years' = { param($wb, $p) & $months $p $myd; foreach ($f in 'Date','Days (Date)','Months (Date)','Years (Date)') { try { [void](Add-Slicer $wb $p $f) } catch { $log.Add("$f REFUSED $($_.Exception.Message)") } } }
    'numbers'             = { param($wb, $p) & $numbers $p; $c = Add-Slicer $wb $p 'Amount'; Add-State $wb $p 'numbers, new'; $c.SlicerItems.Item(2).Selected = $false }
    'timeline on months'  = { param($wb, $p) & $months $p $m; $c = $wb.SlicerCaches.Add2($p, 'Date', $no, 2); [void]$c.Slicers.Add($wb.Worksheets.Item('Report'), $no, $no, 'Date', 10, 600, 300, 130); [void]$c.TimelineState.SetFilterDateRange('3/1/2024', '5/31/2024') }
    'group under a slicer' = { param($wb, $p) $c = Add-Slicer $wb $p 'Region'; $c.SlicerItems.Item('East').Selected = $false; & $hand $p; Add-State $wb $p 'group under a slicer'; foreach ($i in $p.PivotFields('Region2').PivotItems()) { $log.Add("item $($i.Name) $($i.Visible)") } }
    'months under a slicer' = { param($wb, $p) $c = Add-Slicer $wb $p 'Date'; Add-State $wb $p 'dates, new'; & $months $p $m }
    'ungrouped'           = { param($wb, $p) & $hand $p; $c = Add-Slicer $wb $p 'Region2'; $c.SlicerItems.Item('West').Selected = $false; [void]$p.PivotFields('Region2').PivotItems('Group1').LabelRange.Ungroup() }
    'group off the report' = { param($wb, $p) & $hand $p; $c = Add-Slicer $wb $p 'Region2'; $c.SlicerItems.Item('Group1').Selected = $false; $p.PivotFields('Region2').Orientation = 0 }
    'group renamed'       = { param($wb, $p) & $hand $p; $c = Add-Slicer $wb $p 'Region2'; $p.PivotFields('Region2').PivotItems('Group1').Caption = 'Both'; $p.PivotFields('Region2').Caption = 'Area' }
    'numbers, order'      = { param($wb, $p) & $numbers $p; $c = Add-Slicer $wb $p 'Amount'; $c.CrossFilterType = 3; Add-State $wb $p 'numbers, in place'; $c.SortItems = 2; Add-State $wb $p 'numbers, descending'; $c.CrossFilterType = 2 }
    'months, order'       = { param($wb, $p) & $months $p $m; $c = Add-Slicer $wb $p 'Months (Date)'; $c.CrossFilterType = 3; Add-State $wb $p 'months, in place'; $c.SortItems = 2; Add-State $wb $p 'months, descending'; $c.CrossFilterType = 2 }
    'group on no axis'    = { param($wb, $p) & $hand $p; $p.PivotFields('Region2').Orientation = 0; $c = Add-Slicer $wb $p 'Region2'; Add-State $wb $p 'group on no axis, new'; $c.SlicerItems.Item('Group1').Selected = $false }
    'numbers on no axis'  = { param($wb, $p) & $numbers $p; $p.PivotFields('Amount').Orientation = 0; $c = Add-Slicer $wb $p 'Amount'; Add-State $wb $p 'numbers on no axis, new'; $c.SlicerItems.Item(2).Selected = $false }
    'months on no axis'   = { param($wb, $p) & $months $p $m; $p.PivotFields('Months (Date)').Orientation = 0; $c = Add-Slicer $wb $p 'Months (Date)'; Add-State $wb $p 'months on no axis, new'; $c.SlicerItems.Item(3).Selected = $false }
    'two reports'         = { param($wb, $p) & $hand $p; $s = $wb.Worksheets.Add(); $q = $p.PivotCache().CreatePivotTable($s.Range('A3'), 'Second'); $q.PivotFields('Product').Orientation = 1; [void]$q.AddDataField($q.PivotFields('Amount')); $c = Add-Slicer $wb $p 'Region2'; [void]$c.PivotTables.AddPivotTable($q); $c.SlicerItems.Item('Group1').Selected = $false; $log.Add("second $(($q.TableRange1.Value2 | ForEach-Object { "$_" }) -join '|')") }
    'refresh'             = { param($wb, $p) & $hand $p; $c = Add-Slicer $wb $p 'Region2'; $c.SlicerItems.Item('Group1').Selected = $false; $wb.Worksheets.Item('Sheet1').Range('A9').Value2 = 'Far'; [void]$p.RefreshTable() }
  }
  $number = 0
  foreach ($name in $cases.Keys) {
    $number++
    $wb = $app.Workbooks.Open($Source, 0, $true)
    try {
      foreach ($c in @($wb.SlicerCaches)) { $c.Delete() }
      $p = $wb.Worksheets.Item('Report').PivotTables(1)
      try { [void](& $cases[$name] $wb $p) } catch { $log.Add("$name | REFUSED $($_.Exception.Message)") }
      Add-State $wb $p $name
      $file = "g{0:00}" -f $number; $log.Add("$name | file $file"); $wb.RemovePersonalInformation = $true; $wb.SaveAs((Join-Path $Out "$file.xlsx"), 51)
    } catch { $log.Add("$name | ERROR $($_.Exception.Message) line $($_.InvocationInfo.ScriptLineNumber)") }
    $wb.Close($false)
  }
} catch { $log.Add("ERROR $($_.Exception.Message) line $($_.InvocationInfo.ScriptLineNumber)") }
finally { $app.Quit(); [void][Runtime.InteropServices.Marshal]::ReleaseComObject($app) }
$log | Set-Content (Join-Path $Out 'answers.txt')
