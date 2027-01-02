# A refresh after a heading in the source of a pivot table changed, or after one column went and another came
param([string]$From, [string]$Out)
$xl = New-Object -ComObject Excel.Application
function Show($p) {
  $fields = foreach ($f in $p.PivotFields()) { "$($f.SourceName):$($f.Orientation)" }
  $data = foreach ($f in $p.DataFields()) { $f.Name }
  "$($p.TableRange2.Address($false, $false)) fields [$($fields -join ', ')] values [$($data -join ', ')]"
}
try {
  $xl.Visible = $false; $xl.DisplayAlerts = $false; $xl.AutomationSecurity = 3
  "Excel $($xl.Version).$($xl.Build)"
  foreach ($name in 'form_compact', 'source_table', 'source_name', 'format_dates', 'calculated_field', 'page_over') {
    $file = Join-Path $From "$name.xlsx"
    $columns = 1
    for ($c = 1; $c -le $columns; $c++) { foreach ($how in 'rename', 'swap', 'empty') {
      $wb = $null
      try {
        $wb = $xl.Workbooks.Open($file, 0, $false); $d = $wb.Worksheets.Item('Data'); $p = $wb.Worksheets.Item('Report').PivotTables(1)
        $columns = $d.UsedRange.Columns.Count; if ($c -gt $columns) { continue }
        $at = $d.UsedRange.Column + $c - 1; $top = $d.UsedRange.Row; $head = $d.Cells.Item($top, $at).Text
        # The new column of a swap stands inside the source, before the last column or after the first one.
        if ($how -eq 'rename') { $d.Cells.Item($top, $at).Formula = 'Extra' }
        elseif ($how -eq 'empty') { [void]$d.Cells.Item($top, $at).ClearContents() }
        else {
          [void]$d.Columns.Item($at).Delete(); $new = $d.UsedRange.Column + 1
          [void]$d.Columns.Item($new).Insert(); $d.Cells.Item($top, $new).Formula = 'Extra'
        }
        $again = try { [void]$p.PivotCache().Refresh(); 'refreshed' } catch { "refused: $($_.Exception.Message)" }
        "$name | $how $c ($head) | $again | $(try { Show $p } catch { $_.Exception.Message })"
        $wb.SaveAs((Join-Path $Out "$name.$how-$c.xlsx"), 51)
      } catch { "$name | $how $c | error $($_.Exception.Message) $($_.InvocationInfo.ScriptLineNumber)" } finally { if ($wb) { $wb.Close($false) } }
    } }
  }
} finally { $xl.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($xl); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
