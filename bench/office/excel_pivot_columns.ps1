# A refresh after a column came or went inside the source of a pivot table
param([string]$From, [string]$Out)
$xl = New-Object -ComObject Excel.Application
function Show($p) {
  $fields = foreach ($f in $p.PivotFields()) { "$($f.SourceName):$($f.Orientation)" }
  $data = foreach ($f in $p.DataFields()) { $f.Name }
  "$($p.TableRange2.Address($false, $false)) fields [$($fields -join ', ')] values [$($data -join ', ')] source $($p.SourceData)"
}
try {
  $xl.Visible = $false; $xl.DisplayAlerts = $false; $xl.AutomationSecurity = 3
  "Excel $($xl.Version).$($xl.Build)"
  foreach ($name in 'form_compact', 'source_table', 'source_name', 'format_dates', 'calculated_field', 'page_over') {
    $file = Join-Path $From "$name.xlsx"; if (-not (Test-Path $file)) { "$name missing"; continue }
    $columns = 0
    for ($c = 0; $c -le 8; $c++) { foreach ($how in 'delete', 'insert', 'insert-named') {
      if ($c -eq 0 -and $how -ne 'delete') { continue }
      $wb = $null
      try {
        $wb = $xl.Workbooks.Open($file, 0, $false); $d = $wb.Worksheets.Item('Data'); $p = $wb.Worksheets.Item('Report').PivotTables(1)
        $columns = $d.UsedRange.Columns.Count; if ($c -gt $columns) { continue }
        if ($c -eq 0) { "$name | start | $(Show $p) | head $((1..$columns | ForEach-Object { $d.UsedRange.Cells.Item(1, $_).Text }) -join ',') at $($d.UsedRange.Address($false, $false))"; continue }
        $at = $d.UsedRange.Column + $c - 1; $top = $d.UsedRange.Row; $head = $d.Cells.Item($top, $at).Text
        $did = try { if ($how -eq 'delete') { [void]$d.Columns.Item($at).Delete() } else { [void]$d.Columns.Item($at).Insert(); if ($how -eq 'insert-named') { $d.Cells.Item($top, $at).Value2 = 'Extra' } }; 'allowed' } catch { "refused $($_.Exception.Message)" }
        "$name | $how $c ($head) | $did | $(Show $p)"
        $wb.SaveAs((Join-Path $Out "$name.$how-$c.xlsx"), 51)
        $again = try { [void]$p.PivotCache().Refresh(); 'refreshed' } catch { "refresh refused: $($_.Exception.Message)" }
        "    $again | $(try { Show $p } catch { $_.Exception.Message })"
        $wb.SaveAs((Join-Path $Out "$name.$how-$c.refreshed.xlsx"), 51)
      } catch { "$name | $how $c | error $($_.Exception.Message) $($_.InvocationInfo.ScriptLineNumber)" } finally { if ($wb) { $wb.Close($false) } }
    } }
  }
} finally { $xl.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($xl); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
