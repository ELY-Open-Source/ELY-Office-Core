# Saves web pages in which Excel draws slicers and timelines as on its screen, one page for each state.
# The source is a workbook of excel_slicer_styles.ps1 with its own styles.
param([string]$Source, [string]$Out)
$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory -Force $Out | Out-Null
$log = [System.Collections.Generic.List[string]]::new()
$cases = [ordered]@{
  'plain' = { param($r, $t) }
  'cleared' = { param($r, $t) $r.SlicerCache.ClearManualFilter(); $t.SlicerCache.ClearDateFilter() }
  'bare' = { param($r, $t) $r.DisplayHeader = $false }
  'w110' = { param($r, $t) $r.Width = 110 }
  'w80' = { param($r, $t) $r.Width = 80 }
  'w60' = { param($r, $t) $r.Width = 60 }
  'w45' = { param($r, $t) $r.Width = 45 }
  'long' = { param($r, $t) $r.Caption = 'A very long caption of a slicer'; $t.Caption = 'A very long caption of a timeline that is wider than the timeline itself is' }
  'columns' = { param($r, $t) $r.NumberOfColumns = 2 }
  'low' = { param($r, $t) $r.Height = 80 }
  'full' = { param($r, $t) $r.Style = 'Mine full' }
  'own' = { param($r, $t) $r.Style = 'Mine bare' }
  'copy' = { param($r, $t) $r.Style = 'Mine copy' }
  'dark' = { param($r, $t) $r.Style = 'SlicerStyleDark1'; $t.Style = 'TimeSlicerStyleDark1' }
}
$app = New-Object -ComObject Excel.Application
try {
  $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.AskToUpdateLinks = $false
  $log.Add("build $($app.Version).$($app.Build)")
  foreach ($name in $cases.Keys) {
    $wb = $app.Workbooks.Open($Source, 0, $true)
    try {
      $r = $wb.SlicerCaches.Item('Slicer_Region').Slicers.Item(1); $t = $wb.SlicerCaches.Item('NativeTimeline_Date').Slicers.Item(1)
      if ($name -notin 'full', 'own', 'copy') { $r.Style = 'SlicerStyleLight1' }
      [void](& $cases[$name] $r $t)
      $log.Add("$name | slicer $($r.Width) x $($r.Height) style $($r.Style.Name) | timeline $($t.Width) x $($t.Height) style $($t.Style.Name)")
      $wb.SaveAs((Join-Path $Out "$name.htm"), 44)
    } catch { $log.Add("$name FAILED $($_.Exception.Message)") }
    $wb.Close($false)
  }
} catch { $log.Add("FAILED $($_.Exception.Message) line $($_.InvocationInfo.ScriptLineNumber)") } finally {
  $app.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($app); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
  $log | Set-Content (Join-Path $Out 'answers.txt')
}
