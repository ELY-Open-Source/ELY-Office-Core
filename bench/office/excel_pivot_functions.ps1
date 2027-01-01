# All eleven summary functions over decimals, in groups of two levels, plus short and extreme groups.
param([string]$Out)
$ErrorActionPreference = 'Stop'
$log = [System.Collections.Generic.List[string]]::new()
$app = New-Object -ComObject Excel.Application
try {
  $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.AskToUpdateLinks = $false
  $log.Add("build $($app.Version).$($app.Build)")
  foreach ($case in 'decimals', 'extremes') {
    $wb = $app.Workbooks.Add()
    try {
      $ws = $wb.Worksheets.Item(1); $ws.Name = 'Data'
      $lines = [System.Collections.Generic.List[object]]::new()
      if ($case -eq 'decimals') {
        for ($i = 0; $i -lt 120; $i++) { $lines.Add(@(('A', 'B', 'C')[($i * 7) % 3], ('x', 'y', 'z', 'w')[($i * 5) % 4], [string]::Format([cultureinfo]::InvariantCulture, '{0}', [decimal]((($i * 7919) % 20011) - 6000) / 100))) }
      } else {
        foreach ($l in @('big', 'p', '1E+16'), @('big', 'p', '1'), @('big', 'q', '-1E+16'), @('big', 'q', '1'), @('one', 'p', '0.1'), @('same', 'p', '0.1'), @('same', 'p', '0.1'), @('same', 'p', '0.1'),
          @('text', 'p', 'word'), @('mixed', 'p', '0.3'), @('mixed', 'p', 'word'), @('mixed', 'q', 'TRUE'), @('mixed', 'q', '0.7'), @('blank', 'p', '')) { $lines.Add($l) }
      }
      $ws.Range('A1').Formula = 'Group'; $ws.Range('B1').Formula = 'Part'; $ws.Range('C1').Formula = 'Value'
      for ($r = 0; $r -lt $lines.Count; $r++) { for ($c = 0; $c -lt 3; $c++) { $ws.Cells.Item($r + 2, $c + 1).Formula = [string]$lines[$r][$c] } }
      $ps = $wb.Worksheets.Add(); $ps.Name = 'Report'
      $pt = $wb.PivotCaches().Create(1, "'Data'!R1C1:R$($lines.Count + 1)C3").CreatePivotTable("'Report'!R6C1", 'Totals')
      $pt.PivotFields('Group').Orientation = 1; $pt.PivotFields('Part').Orientation = 1
      $n = 0
      foreach ($f in -4157, -4112, -4113, -4106, -4139, -4136, -4149, -4155, -4156, -4164, -4165) { $n++; [void]$pt.AddDataField($pt.PivotFields('Value'), "F$n", $f) }
      $wb.RemovePersonalInformation = $true
      $path = Join-Path $Out "function_$case.xlsx"
      if (Test-Path $path) { Remove-Item $path }
      $wb.SaveAs($path, 51); $log.Add("saved $case")
    } catch { $log.Add("FAILED $case : $($_.Exception.Message)") }
    $wb.Close($false)
  }
} finally {
  $app.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($app); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
  $log | Set-Content (Join-Path $Out 'digits.txt') -Encoding utf8
}
