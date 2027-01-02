# The color that Excel gives every value of a color scale. Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $book = $excel.Workbooks.Add(); $sheet = $book.Worksheets.Item(1); $sheet.Name = 'Scales'
  # Red, green and blue of each stop. The first is a ramp of gray, the next ones are presets of Excel.
  $scales = @(
    @(@(0, 0, 0), @(255, 255, 255)), @(@(255, 255, 255), @(0, 0, 0)), @(@(255, 113, 40), @(255, 239, 156)),
    @(@(248, 105, 107), @(255, 235, 132), @(99, 190, 123)), @(@(99, 190, 123), @(255, 235, 132), @(248, 105, 107)),
    @(@(90, 138, 198), @(252, 252, 255), @(248, 105, 107)), @(@(10, 200, 30), @(13, 190, 230)), @(@(1, 2, 3), @(250, 0, 101), @(7, 255, 0)))
  $lines = @("scale`tstops`tvalue`tcolor"); $count = 300
  for ($s = 0; $s -lt $scales.Count; $s++) {
    $stops = $scales[$s]; $range = $sheet.Range($sheet.Cells.Item(1, $s + 1), $sheet.Cells.Item($count, $s + 1))
    # From 0 to 1 in uneven steps, so that the shares have no common part.
    for ($r = 1; $r -le $count; $r++) { $sheet.Cells.Item($r, $s + 1).Value2 = [double][math]::Round([math]::Pow(($r - 1) / ($count - 1), 1.1) * 1000, 3) }
    $rule = $range.FormatConditions.AddColorScale($stops.Count)
    for ($i = 1; $i -le $stops.Count; $i++) {
      $c = $stops[$i - 1]; $at = $rule.ColorScaleCriteria.Item($i); $at.FormatColor.Color = [int]($c[0] + 256 * $c[1] + 65536 * $c[2])
      if ($stops.Count -eq 3 -and $i -eq 2) { $at.Type = 0; $at.Value = [double]400 }
    }
    $named = ($stops | ForEach-Object { '{0:X2}{1:X2}{2:X2}' -f $_[0], $_[1], $_[2] }) -join ' '
    for ($r = 1; $r -le $count; $r++) {
      $cell = $sheet.Cells.Item($r, $s + 1); $v = [int]$cell.DisplayFormat.Interior.Color
      $lines += "$s`t$named`t$($cell.Value2.ToString([cultureinfo]::InvariantCulture))`t$('{0:X2}{1:X2}{2:X2}' -f ($v -band 255), (($v -shr 8) -band 255), (($v -shr 16) -band 255))"
    }
  }
  $book.SaveAs((Join-Path $Folder 'color_scales.xlsx'), 51); $book.Close($false)
  [IO.File]::WriteAllLines((Join-Path $Folder 'color_scales.tsv'), $lines)
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
