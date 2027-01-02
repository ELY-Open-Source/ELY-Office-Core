# Saves web pages with slicers and timelines whose captions need other fonts. The height of the header is
# read from the pictures. Source: tests/fixtures/objects/pivot_slicer.xlsx.
param([string]$Source, [string]$Out)
$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory -Force $Out | Out-Null
$log = [System.Collections.Generic.List[string]]::new()
$zh = [string][char]0x65E5 + [char]0x671F; $ja = [string][char]0x3072 + [char]0x3065 + [char]0x3051; $ko = [string][char]0xB0A0 + [char]0xC9DC
$cases = [ordered]@{ 'latin' = 'Date'; 'tall' = (([string][char]0xC5) + 'jgy'); 'chinese' = $zh; 'mixed' = "Date $zh"; 'kana' = $ja; 'korean' = $ko; 'empty' = '' }
$app = New-Object -ComObject Excel.Application
try {
  $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.AskToUpdateLinks = $false
  $log.Add("build $($app.Version).$($app.Build)")
  foreach ($font in '', 'Calibri', 'Arial') {
    foreach ($name in $cases.Keys) {
      $wb = $app.Workbooks.Open($Source, 0, $true)
      try {
        if ($font) { $wb.Styles.Item('Normal').Font.Name = $font }
        $r = $wb.SlicerCaches.Item('Slicer_Region').Slicers.Item(1); $t = $wb.SlicerCaches.Item('NativeTimeline_Date').Slicers.Item(1)
        $r.Caption = $cases[$name]; $t.Caption = $cases[$name]
        $file = "$(if ($font) { $font } else { 'own' })-$name"; $log.Add("$file | normal $($wb.Styles.Item('Normal').Font.Name) $($wb.Styles.Item('Normal').Font.Size) | slicer $($r.Width) x $($r.Height) | timeline $($t.Width) x $($t.Height)")
        $wb.ExportAsFixedFormat(0, (Join-Path $Out "$file.pdf"), 0, $false, $true, 1, 1)
        $wb.SaveAs((Join-Path $Out "$file.htm"), 44)
      } catch { $log.Add("$font $name FAILED $($_.Exception.Message)") }
      $wb.Close($false)
    }
  }
} catch { $log.Add("FAILED $($_.Exception.Message) line $($_.InvocationInfo.ScriptLineNumber)") } finally {
  $app.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($app); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
  $log | Set-Content (Join-Path $Out 'answers.txt')
}
