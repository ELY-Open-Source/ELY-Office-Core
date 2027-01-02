# Notes what a slicer shows for renamed items when its reports differ in them, and after the worksheet of
# its only report is deleted. Copies go to the output folder. The source is tests/fixtures/objects/pivot_slicer.xlsx.
param([string]$Source, [string]$Out)
$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory -Force $Out | Out-Null
$no = [Type]::Missing
$log = [System.Collections.Generic.List[string]]::new()
function Add-State($book, [string]$step) {
  foreach ($c in $book.SlicerCaches) { $log.Add("$step | $($c.Name) '$($c.SourceName)' | $(($c.SlicerItems | ForEach-Object { "$($_.Name)/$($_.Caption)[$(if ($_.Selected) {'s'} else {'-'})$(if ($_.HasData) {'d'} else {'-'})]" }) -join ' ')") }
}
function Add-Slicer($book, $p, [string]$field) { $c = $book.SlicerCaches.Add2($p, $field); [void]$c.Slicers.Add($book.Worksheets.Item('Sheet1'), $no, $no, $field, 10, 600, 144, 190); $c }
$app = New-Object -ComObject Excel.Application
try {
  $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.AskToUpdateLinks = $false
  $log.Add("build $($app.Version).$($app.Build)")
  $rename = { param($p, $item, $text) $f = $p.PivotFields('Region'); $f.Orientation = 1; $f.PivotItems($item).Caption = $text }
  $second = { param($wb, $p) $s = $wb.Worksheets.Add(); $s.Name = 'Two'; $q = $p.PivotCache().CreatePivotTable($s.Range('A3'), 'Second'); $q.PivotFields('Region').Orientation = 1; [void]$q.AddDataField($q.PivotFields('Amount')); $q }
  $cases = [ordered]@{
    'renamed'        = { param($wb, $p) & $rename $p 'North' 'Zone'; $c = Add-Slicer $wb $p 'Region'; Add-State $wb 'renamed, with report'; $wb.Worksheets.Item('Report').Delete() }
    'renamed group'  = { param($wb, $p) $f = $p.PivotFields('Region'); $f.Orientation = 1; $f.Position = 1; [void]$app.Union($f.PivotItems('North').LabelRange, $f.PivotItems('South').LabelRange).Group(); $p.PivotFields('Region2').PivotItems('Group1').Caption = 'Both'; $c = Add-Slicer $wb $p 'Region2'; Add-State $wb 'renamed group, with report'; $wb.Worksheets.Item('Report').Delete() }
    'two, first'     = { param($wb, $p) & $rename $p 'North' 'Zone'; $q = & $second $wb $p; & $rename $q 'North' 'Alpha'; & $rename $q 'South' 'Beta'; $c = Add-Slicer $wb $p 'Region'; Add-State $wb 'two, first alone'; $c.PivotTables.AddPivotTable($q); Add-State $wb 'two, first connected' }
    'two, second'    = { param($wb, $p) & $rename $p 'North' 'Zone'; $q = & $second $wb $p; & $rename $q 'North' 'Alpha'; & $rename $q 'South' 'Beta'; $c = Add-Slicer $wb $q 'Region'; Add-State $wb 'two, second alone'; $c.PivotTables.AddPivotTable($p); Add-State $wb 'two, second connected' }
    'two, one gone'  = { param($wb, $p) & $rename $p 'North' 'Zone'; $q = & $second $wb $p; & $rename $q 'South' 'Beta'; $c = Add-Slicer $wb $p 'Region'; $c.PivotTables.AddPivotTable($q); Add-State $wb 'two, one gone, before'; $wb.Worksheets.Item('Report').Delete() }
  }
  $number = 0
  foreach ($name in $cases.Keys) {
    $number++
    $file = Join-Path $Out ("c{0:00}.xlsx" -f $number)
    $wb = $app.Workbooks.Open($Source, 0, $true)
    try {
      foreach ($c in @($wb.SlicerCaches)) { $c.ClearManualFilter(); $c.Delete() }
      $p = $wb.Worksheets.Item('Report').PivotTables(1)
      try { [void](& $cases[$name] $wb $p) } catch { $log.Add("$name | REFUSED $($_.Exception.Message)") }
      Add-State $wb $name
      $wb.RemovePersonalInformation = $true; $wb.SaveAs($file, 51)
    } catch { $log.Add("$name | ERROR $($_.Exception.Message) line $($_.InvocationInfo.ScriptLineNumber)") }
    $wb.Close($false)
    try { $wb = $app.Workbooks.Open($file, 0, $true); Add-State $wb "$name, reopened"; $wb.Close($false) } catch { $log.Add("$name, reopened | ERROR $($_.Exception.Message)") }
  }
} catch { $log.Add("ERROR $($_.Exception.Message) line $($_.InvocationInfo.ScriptLineNumber)") }
finally { $app.Quit(); [void][Runtime.InteropServices.Marshal]::ReleaseComObject($app) }
$log | Set-Content (Join-Path $Out 'answers.txt')
