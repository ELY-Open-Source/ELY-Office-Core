# What newer charts keep when the cells of their series go. tests/fixtures/charts/lost_newer.xlsx is ex121.none.xlsx
# without the name of the user and the folder it was saved in.
param([string]$Out)
$xl = New-Object -ComObject Excel.Application
$M = [Type]::Missing
$edits = [ordered]@{
  'none' = { }; 'first' = { param($w) [void]$w.Columns.Item(2).Delete() }; 'middle' = { param($w) [void]$w.Columns.Item(3).Delete() }; 'all' = { param($w) [void]$w.Range('B:D').Delete() }
  'categories' = { param($w) [void]$w.Columns.Item(1).Delete() }; 'names' = { param($w) [void]$w.Rows.Item(1).Delete() }; 'cut-half' = { param($w, $n) [void]$w.Range('A1:C3').Cut($n.Range('B2')) }; 'cut-series' = { param($w, $n) [void]$w.Range('B1:B7').Cut($n.Range('B2')) }
}
try {
  $xl.Visible = $false; $xl.DisplayAlerts = $false; $xl.AutomationSecurity = 3; "Excel $($xl.Version).$($xl.Build)"
  foreach ($kind in 121, 119, 123) { foreach ($n in $edits.Keys) {
    $wb = $null
    try {
      $wb = $xl.Workbooks.Add(); while ($wb.Worksheets.Count -gt 1) { [void]$wb.Worksheets.Item(2).Delete() }
      $w = $wb.Worksheets.Item(1); $w.Name = 'Data'
      $w.Range('B1').Formula = 'North'; $w.Range('C1').Formula = 'South'; $w.Range('D1').Formula = 'West'
      for ($r = 2; $r -le 7; $r++) { $w.Cells.Item($r, 1).Formula = "$('Q', 'R')[$r % 2]" ; foreach ($c in 2, 3, 4) { $w.Cells.Item($r, $c).Formula = "$((7 * $r + 3 * $c) % 11 + 1)" } }
      $v = $wb.Worksheets.Add($M, $w); $v.Name = 'View'; $new = $wb.Worksheets.Add($M, $v); $new.Name = 'New'
      [void]$w.Activate(); $src = if ($kind -eq 121) { $w.Range('A1:D7') } else { $w.Range('A1:B7') }; [void]$src.Select()
      $s = $w.Shapes.AddChart2(-1, $kind, 400, 10, 320, 220)
      $done = try { & $edits[$n] $w $new; 'allowed' } catch { "refused: $($_.Exception.Message)" }
      $f = Join-Path $Out "ex$kind.$n.xlsx"; $wb.SaveAs($f, 51); $wb.Close($false)
      $wb = $xl.Workbooks.Open($f, 0, $true); "$kind $n | $done | reopened"
    } catch { "$kind $n | error $($_.Exception.Message) $($_.InvocationInfo.ScriptLineNumber)" } finally { if ($wb) { $wb.Close($false) } }
  } }
} finally { $xl.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($xl); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
