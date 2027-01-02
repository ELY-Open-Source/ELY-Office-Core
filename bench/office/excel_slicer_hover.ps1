# Copies every built-in slicer style, because the file then holds its colors under the pointer, and prints a
# slicer whose style sets the font of the whole only. The source is tests/fixtures/objects/pivot_slicer.xlsx.
param([string]$Source, [string]$Out)
$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory -Force $Out | Out-Null
$log = [System.Collections.Generic.List[string]]::new()
$app = New-Object -ComObject Excel.Application
try {
  $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.AskToUpdateLinks = $false
  $log.Add("build $($app.Version).$($app.Build)")
  $wb = $app.Workbooks.Open($Source, 0, $true)
  $region = $wb.SlicerCaches.Item('Slicer_Region').Slicers.Item(1)
  $names = (1..6 | ForEach-Object { "SlicerStyleLight$_" }) + (1..2 | ForEach-Object { "SlicerStyleOther$_" }) + (1..6 | ForEach-Object { "SlicerStyleDark$_" })
  foreach ($name in $names) { try { [void]$wb.TableStyles.Item($name).Duplicate("Copy $name") } catch { $log.Add("$name | REFUSED $($_.Exception.Message)") } }
  $s = $wb.TableStyles.Add('Whole font'); $s.ShowAsAvailableSlicerStyle = $true; $s.ShowAsAvailableTableStyle = $false
  $e = $s.TableStyleElements.Item(0); $e.Font.Bold = $true; $e.Font.Italic = $true; $e.Font.Color = 200
  $s.TableStyleElements.Item(30).Interior.Color = 65535
  $e = $s.TableStyleElements.Item(28); $e.Font.Bold = $false; $e.Font.Italic = $false
  $region.Style = 'Whole font'; $wb.ExportAsFixedFormat(0, (Join-Path $Out 'whole.pdf'), 0, $false, $true)
  $wb.RemovePersonalInformation = $true; $wb.SaveAs((Join-Path $Out 'hover.xlsx'), 51); $wb.Close($false)
  $log.Add('saved')
} catch { $log.Add("FAILED $($_.Exception.Message) line $($_.InvocationInfo.ScriptLineNumber)") } finally {
  foreach ($w in @($app.Workbooks)) { $w.Close($false) }
  $app.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($app); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
  $log | Set-Content (Join-Path $Out 'answers.txt')
}
