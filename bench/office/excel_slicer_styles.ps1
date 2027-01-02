# Makes slicer and timeline styles of the workbook itself, and prints slicers in them. Also saves a web page,
# in which Excel draws the slicer as a picture. The source is tests/fixtures/objects/pivot_slicer.xlsx.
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
  $region = $wb.SlicerCaches.Item('Slicer_Region').Slicers.Item(1); $time = $wb.SlicerCaches.Item('NativeTimeline_Date').Slicers.Item(1)
  $s = $wb.TableStyles.Add('Mine full'); $s.ShowAsAvailableSlicerStyle = $true; $s.ShowAsAvailableTableStyle = $false
  $e = $s.TableStyleElements.Item(0); $e.Interior.Color = Get-Rgb 255 242 204; $e.Font.Color = Get-Rgb 128 0 0; foreach ($b in 7,8,9,10) { $e.Borders.Item($b).LineStyle = 1; $e.Borders.Item($b).Weight = -4138; $e.Borders.Item($b).Color = Get-Rgb 0 128 0 }
  $e = $s.TableStyleElements.Item(1); $e.Interior.Color = Get-Rgb 0 64 128; $e.Font.Color = Get-Rgb 255 255 0; $e.Font.Italic = $true; $e.Borders.Item(9).LineStyle = 1; $e.Borders.Item(9).Color = Get-Rgb 255 0 0
  $fill = @{ 28 = @(220, 230, 241); 29 = @(240, 240, 240); 30 = @(255, 192, 0); 31 = @(255, 230, 153) }
  foreach ($i in 28..31) { $e = $s.TableStyleElements.Item($i); $f = $fill[$i]; $e.Interior.Color = Get-Rgb $f[0] $f[1] $f[2]; $e.Font.Color = Get-Rgb (10 * ($i - 27)) 20 200; $e.Font.Bold = ($i -eq 30); foreach ($b in 7,8,9,10) { $e.Borders.Item($b).LineStyle = 1; $e.Borders.Item($b).Color = Get-Rgb 100 (40 * ($i - 27)) 0 } }
  $s = $wb.TableStyles.Add('Mine bare'); $s.ShowAsAvailableSlicerStyle = $true; $s.ShowAsAvailableTableStyle = $false
  $s.TableStyleElements.Item(30).Interior.Color = Get-Rgb 0 176 80
  $s = $wb.TableStyles.Item('SlicerStyleDark2').Duplicate('Mine copy')
  foreach ($name in 'Mine full', 'Mine bare', 'Mine copy', 'SlicerStyleLight1') {
    $region.Style = $name; $log.Add("$name | slicer style=$($region.Style.Name)")
    $wb.ExportAsFixedFormat(0, (Join-Path $Out "$($name.Replace(' ', '-')).pdf"), 0, $false, $true)
    $wb.SaveCopyAs((Join-Path $Out "$($name.Replace(' ', '-')).xlsx"))
  }
  $region.Style = 'SlicerStyleLight1'
  $wb.SaveAs((Join-Path $Out 'page.htm'), 44); $wb.Close($false)
} catch { $log.Add("FAILED $($_.Exception.Message) line $($_.InvocationInfo.ScriptLineNumber)") } finally {
  foreach ($w in @($app.Workbooks)) { $w.Close($false) }
  $app.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($app); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
  $log | Set-Content (Join-Path $Out 'answers.txt')
}
