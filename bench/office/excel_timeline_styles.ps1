# Makes timeline styles of the workbook itself and prints a timeline in each. The source is
# tests/fixtures/objects/pivot_slicer.xlsx.
param([string]$Source, [string]$Out)
$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory -Force $Out | Out-Null
$log = [System.Collections.Generic.List[string]]::new()
function Get-Rgb([int]$r, [int]$g, [int]$b) { $r + 256 * $g + 65536 * $b }
$app = New-Object -ComObject Excel.Application
try {
  $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.AskToUpdateLinks = $false
  $log.Add("build $($app.Version).$($app.Build)")
  $wb = $app.Workbooks.Open($Source, 0, $true); $ws = $wb.Worksheets.Item('Report')
  $cache = $wb.SlicerCaches.Item('NativeTimeline_Date'); $time = $cache.Slicers.Item(1)
  [void]$cache.TimelineState.SetFilterDateRange('2/1/2024', '4/30/2024')
  $new = { param($name) $s = $wb.TableStyles.Add($name); $s.ShowAsAvailableTimelineStyle = $true; $s.ShowAsAvailableTableStyle = $false; $s }
  $s = & $new 'Time full'
  $e = $s.TableStyleElements.Item(0); $e.Interior.Color = Get-Rgb 255 242 204; $e.Font.Color = Get-Rgb 128 0 0; foreach ($b in 7,8,9,10) { $e.Borders.Item($b).LineStyle = 1; $e.Borders.Item($b).Weight = -4138; $e.Borders.Item($b).Color = Get-Rgb 0 128 0 }
  $e = $s.TableStyleElements.Item(1); $e.Interior.Color = Get-Rgb 0 64 128; $e.Font.Color = Get-Rgb 255 255 0; $e.Font.Italic = $true; $e.Borders.Item(9).LineStyle = 1; $e.Borders.Item(9).Color = Get-Rgb 255 0 0
  foreach ($i in 36..42) {
    $e = $s.TableStyleElements.Item($i); $k = $i - 35
    $e.Interior.Color = Get-Rgb 250 (30 * $k) 60
    foreach ($b in 7,8,9,10) { $e.Borders.Item($b).LineStyle = 1; $e.Borders.Item($b).Color = Get-Rgb 0 (30 * $k) 0 }
    $e.Font.Color = Get-Rgb (30 * $k) 20 200; $e.Font.Bold = ($i % 2 -eq 0); $e.Font.Italic = ($i -eq 37)
  }
  $s = & $new 'Time bare'; $s.TableStyleElements.Item(40).Interior.Color = Get-Rgb 0 176 80
  $s = & $new 'Time empty'
  $s = & $new 'Time lines'; foreach ($i in 40, 41) { $e = $s.TableStyleElements.Item($i); foreach ($b in 7,8,9,10) { $e.Borders.Item($b).LineStyle = 1; $e.Borders.Item($b).Weight = -4138; $e.Borders.Item($b).Color = Get-Rgb (255 * ($i - 40)) 0 200 } }; foreach ($i in 36..39) { $s.TableStyleElements.Item($i).Font.Bold = $true }
  $s = & $new 'Time whole'; $e = $s.TableStyleElements.Item(0); $e.Interior.Color = Get-Rgb 220 240 255; foreach ($b in 7,8,9,10) { $e.Borders.Item($b).LineStyle = 1; $e.Borders.Item($b).Color = Get-Rgb 200 0 200 }; $e.Font.Color = Get-Rgb 0 100 0; $e.Font.Bold = $true
  $s = & $new 'Time head'; $e = $s.TableStyleElements.Item(1); $e.Font.Bold = $true; $e.Borders.Item(9).LineStyle = 1; $e.Borders.Item(9).Weight = -4138; $e.Borders.Item(9).Color = Get-Rgb 255 0 0; $s.TableStyleElements.Item(42).Interior.Color = Get-Rgb 255 200 0
  $s = $wb.TableStyles.Item('TimeSlicerStyleDark2').Duplicate('Time copy')
  foreach ($name in 'Time full', 'Time bare', 'Time empty', 'Time lines', 'Time whole', 'Time head', 'Time copy', 'TimeSlicerStyleDark2', 'TimeSlicerStyleLight1') {
    try {
      $time.Style = $name; $log.Add("$name | style=$($time.Style.Name)")
      $wb.ExportAsFixedFormat(0, (Join-Path $Out "$($name.Replace(' ', '-')).pdf"), 0, $false, $true)
    } catch { $log.Add("$name | REFUSED $($_.Exception.Message)") }
  }
  foreach ($name in 'Time empty', 'Time lines') { $time.Style = $name; foreach ($level in 0..3) { $time.TimelineViewState.Level = $level; $wb.ExportAsFixedFormat(0, (Join-Path $Out "$($name.Replace(' ', '-'))-$level.pdf"), 0, $false, $true) }; $time.TimelineViewState.Level = 2 }
  $time.Style = 'Time full'; $wb.RemovePersonalInformation = $true; $wb.SaveAs((Join-Path $Out 'timeline_styles.xlsx'), 51)
  foreach ($name in 'Time full', 'Time bare', 'Time empty', 'Time lines', 'Time whole', 'Time head') { $time.Style = $name; $page = Join-Path $Out "$($name.Replace(' ', '-')).htm"; $wb.SaveAs($page, 44) }
  $wb.Close($false)
} catch { $log.Add("FAILED $($_.Exception.Message) line $($_.InvocationInfo.ScriptLineNumber)") } finally {
  foreach ($w in @($app.Workbooks)) { $w.Close($false) }
  $app.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($app); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
  $log | Set-Content (Join-Path $Out 'answers.txt')
}
