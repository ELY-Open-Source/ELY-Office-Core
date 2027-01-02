# Pivot charts that lose several series at one refresh: items that no record has any more, and values whose columns are deleted
param([string]$Out)
$xl = New-Object -ComObject Excel.Application
try {
  $xl.Visible = $false; $xl.DisplayAlerts = $false; $xl.AutomationSecurity = 3
  "Excel $($xl.Version).$($xl.Build)"
  $wb = $xl.Workbooks.Add(); while ($wb.Worksheets.Count -gt 1) { [void]$wb.Worksheets.Item(2).Delete() }
  $items = $wb.Worksheets.Item(1); $items.Name = 'Items'; $values = $wb.Worksheets.Add([Type]::Missing, $items); $values.Name = 'Values'
  $rows = @(('Region', 'Product', 'Units', 'Price', 'Cost'), ('North', 'Pen', 4, 2, 1), ('North', 'Ink', 3, 5, 2), ('South', 'Cap', 7, 4, 3), ('South', 'Pen', 1, 2, 1), ('East', 'Box', 6, 9, 5), ('East', 'Ink', 2, 5, 2))
  foreach ($d in $items, $values) { for ($r = 0; $r -lt 7; $r++) { for ($c = 0; $c -lt 5; $c++) { $d.Cells.Item($r + 1, $c + 1).Formula = "$($rows[$r][$c])" } } }
  $last = $values; $reports = @()
  foreach ($source in $items, $values) { foreach ($type in 51, 4, 5) {
    $r = $wb.Worksheets.Add([Type]::Missing, $last); $last = $r; $r.Name = "$($source.Name)-$(@{ 51 = 'columns'; 4 = 'lines'; 5 = 'pie' }[$type])"
    $p = $wb.PivotCaches().Create(1, "$($source.Name)!R1C1:R7C5").CreatePivotTable($r.Range('A3'), "Totals $($r.Name)")
    $p.PivotFields('Region').Orientation = 1
    if ($source.Name -eq 'Items') { $p.PivotFields('Product').Orientation = 2; [void]$p.AddDataField($p.PivotFields('Units'), 'Sum', -4157) }
    else { foreach ($f in 'Units', 'Price', 'Cost') { [void]$p.AddDataField($p.PivotFields($f), "Sum $f", -4157) } }
    $c = $r.Shapes.AddChart2(-1, $type, 300, 20, 400, 250).Chart; $c.SetSourceData($p.TableRange1)
    for ($i = 1; $i -le $c.FullSeriesCollection().Count; $i++) {
      $s = $c.FullSeriesCollection($i); if ($type -eq 4) { $s.Format.Line.ForeColor.RGB = 1000 * $i } else { $s.Format.Fill.ForeColor.RGB = 1000 * $i }
      if ($i % 2) { $s.HasDataLabels = $true }
    }
    $reports += $p
  } }
  $wb.SaveAs((Join-Path $Out 'pivot-series-before.xlsx'), 51)
  foreach ($row in 3, 4, 7) { $items.Cells.Item($row, 2).Formula = 'Pen' }
  [void]$values.Range('C:D').Delete()
  foreach ($p in $reports) { [void]$p.PivotCache().Refresh(); "$($p.Name) $($p.TableRange1.Address($false, $false))" }
  $wb.SaveAs((Join-Path $Out 'pivot-series-after.xlsx'), 51); 'saved'
} catch { "error $($_.Exception.Message) $($_.InvocationInfo.ScriptLineNumber)" } finally { if ($wb) { $wb.Close($false) }; $xl.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($xl); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
