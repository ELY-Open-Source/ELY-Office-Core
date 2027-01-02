# What charts keep when the cells of their series go in different ways. Every case starts from a new workbook.
param([string]$Out)
$xl = New-Object -ComObject Excel.Application
$M = [Type]::Missing
function New-Book {
  $wb = $xl.Workbooks.Add(); while ($wb.Worksheets.Count -gt 1) { [void]$wb.Worksheets.Item(2).Delete() }
  $w = $wb.Worksheets.Item(1); $w.Name = 'Data'
  $rows = @('K','North','South','West','Plus','Title'), @('Q1',4,2,3,0.5,''), @('Q2',5,3,1,0.4,''), @('Q3',2,6,4,0.3,''), @('Q4',7,1,5,0.2,'')
  for ($r = 0; $r -lt 5; $r++) { for ($c = 0; $c -lt 6; $c++) { if ("$($rows[$r][$c])" -ne '') { $w.Cells.Item($r + 1, $c + 1).Formula = "$($rows[$r][$c])" } } }
  $v = $wb.Worksheets.Add($M, $w); $v.Name = 'View'; $i = 0
  foreach ($kind in 51, 4, -4169, 5, -4120, 52) {
    $o = $v.ChartObjects().Add(10 + 330 * ($i % 3), 10 + 230 * [math]::Floor($i / 3), 320, 220); $o.Name = "k$kind"; $c = $o.Chart; $c.ChartType = $kind
    while ($c.SeriesCollection().Count) { [void]$c.SeriesCollection(1).Delete() }
    foreach ($col in 'B', 'C', 'D') {
      if ($kind -eq 5 -and $col -ne 'B') { continue }
      $s = $c.SeriesCollection().NewSeries(); $s.Name = "=Data!`$$col`$1"; $s.Values = $w.Range("${col}2:${col}5")
      if ($kind -eq -4169) { $s.XValues = $w.Range('E2:E5') } else { $s.XValues = $w.Range('A2:A5') }
    }
    if ($kind -eq 51) { [void]$c.SeriesCollection(1).ErrorBar(1, 1, -4114, '=Data!$E$2:$E$5', '=Data!$E$2:$E$5'); $c.HasTitle = $true; $c.ChartTitle.Formula = '=Data!$F$1' }
    $i++
  }
  $wb
}
$edits = [ordered]@{
  'none' = { }
  'first-series' = { param($w) [void]$w.Columns.Item(2).Delete() }
  'middle-series' = { param($w) [void]$w.Columns.Item(3).Delete() }
  'two-series' = { param($w) [void]$w.Range('B:C').Delete() }
  'all-series' = { param($w) [void]$w.Range('B:D').Delete() }
  'categories' = { param($w) [void]$w.Columns.Item(1).Delete() }
  'names' = { param($w) [void]$w.Rows.Item(1).Delete() }
  'points' = { param($w) [void]$w.Rows.Item('2:5').Delete() }
  'amounts' = { param($w) [void]$w.Columns.Item(5).Delete() }
  'title' = { param($w) [void]$w.Columns.Item(6).Delete() }
  'everything' = { param($w) [void]$w.Range('A:F').Delete() }
  'cut-one-point' = { param($w, $n) [void]$w.Range('B3').Cut($n.Range('B2')) }
  'cut-half' = { param($w, $n) [void]$w.Range('A1:C3').Cut($n.Range('B2')) }
  'cut-end' = { param($w, $n) [void]$w.Range('A4:C5').Cut($n.Range('B2')) }
  'cut-series' = { param($w, $n) [void]$w.Range('B1:B5').Cut($n.Range('B2')) }
  'cut-all' = { param($w, $n) [void]$w.Range('A1:F5').Cut($n.Range('B2')) }
  'cut-over-series' = { param($w, $n) $w.Range('H1:H5').Formula = "9"; [void]$w.Range('H1:H5').Cut($w.Range('C1')) }
  'cut-over-half' = { param($w, $n) $w.Range('H1:H3').Formula = "9"; [void]$w.Range('H1:H3').Cut($w.Range('C1')) }
  'cut-over-middle' = { param($w, $n) $w.Range('H1:H2').Formula = "9"; [void]$w.Range('H1:H2').Cut($w.Range('C3')) }
  'cells-left' = { param($w) [void]$w.Range('B1:B5').Delete(-4159) }
}
try {
  $xl.Visible = $false; $xl.DisplayAlerts = $false; $xl.AutomationSecurity = 3
  "Excel $($xl.Version).$($xl.Build)"
  foreach ($n in $edits.Keys) {
    $wb = $null
    try {
      $wb = New-Book; $w = $wb.Worksheets.Item('Data'); $new = $wb.Worksheets.Add($M, $wb.Worksheets.Item(2)); $new.Name = 'New'
      $done = try { & $edits[$n] $w $new; 'allowed' } catch { "refused: $($_.Exception.Message)" }
      $f = Join-Path $Out "$n.xlsx"
      if ($n -in 'none', 'first-series', 'categories', 'names', 'points', 'all-series', 'cut-over-middle') { $wb.Worksheets.Item('View').Activate(); foreach ($o in $wb.Worksheets.Item('View').ChartObjects()) { [void]$o.Activate(); [void]$o.Chart.Export((Join-Path $Out "$n.$($o.Name).png")) } }
      $wb.SaveAs($f, 51); $wb.Close($false)
      $wb = $xl.Workbooks.Open($f, 0, $true, 5, '', '', $true, 2, ',', $false, $false, 0, $false, $false, 0); "$n | $done | reopened"
    } catch { "$n | error $($_.Exception.Message) $($_.InvocationInfo.ScriptLineNumber)" } finally { if ($wb) { $wb.Close($false) } }
  }
} finally { $xl.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($xl); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
