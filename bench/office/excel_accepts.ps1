# Opens the files of crates/eoc-worker/examples/excel_accepts.rs in Excel and lets it calculate them again.
# GOOD: as we wrote it, in the same place, with the cell below a report untouched. OTHER: it opens, but shows other
# numbers, rows or order afterwards, or has moved.
# A shape also has filled cells all around it, which must stay.
# REFUSED and REPAIRED: a fault of the worst kind. With -Of 2 and -Part 0 or 1 the files are split into two runs.
param([string]$In, [int]$Part = 0, [int]$Of = 1)
$ErrorActionPreference = 'Stop'; $app = New-Object -ComObject Excel.Application
function Numbers($wb) { foreach ($ws in $wb.Worksheets) { foreach ($pt in $ws.PivotTables()) { foreach ($c in $pt.TableRange2.Cells) { $v = $c.Value2; if ($v -is [double]) { "$($c.Address($false,$false))=$v" } } } } }
function Stays($wb) { $c = $wb.Worksheets.Item('Report').UsedRange; foreach ($x in $c.Cells) { if ($x.Value2 -is [string] -and $x.Value2 -eq 'stay') { $x.Address($false, $false) } } }
try { $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.AskToUpdateLinks = $false; "build $($app.Version).$($app.Build)"
  $i = 0
  foreach ($f in Get-ChildItem $In -Filter *.xlsx | Sort-Object Name) { if ($i++ % $Of -ne $Part) { continue }
    $n = $f.BaseName
    try { $wb = $app.Workbooks.Open($f.FullName, 0, $false) } catch { "REFUSED $n"; continue }
    try {
      $title = $wb.Windows.Item(1).Caption; $ok = $true; $note = ''; if ($title -match '\[') { "REPAIRED $n $title"; $wb.Close($false); continue }
      if ($n -match '^(pivot|group)_') { $r = @($wb.Worksheets | ForEach-Object { $_.PivotTables() } | Where-Object { $_ }); $a = @(Numbers $wb); $where = if ($r.Count) { $r[0].TableRange2.Address($false, $false) }; $low = if ($r.Count) { $r[0].TableRange2.Row + $r[0].TableRange2.Rows.Count }; $stay = if ($r.Count) { $r[0].Parent.Cells.Item($low, 1).Value2 }; if ($r.Count -ne 1) { $ok = $false; $note += ' no report' } else { try { [void]$r[0].PivotCache().Refresh() } catch { $ok = $false; $note += " refresh: $($_.Exception.Message)" }; $b = @(Numbers $wb); $now = $r[0].TableRange2.Address($false, $false); if ($now -ne $where) { $ok = $false; $note += " moved $where to $now" }; if ($stay -eq 'stay' -and $r[0].Parent.Cells.Item($low, 1).Value2 -ne 'stay') { $ok = $false; $note += ' cell below lost' }; if ($n -match '_(value|hidden)$' -and $stay -ne 'stay') { $ok = $false; $note += ' no cell below' }; if (@(Compare-Object $a $b).Count) { $ok = $false; $note += " cells: $($a -join ' ') | $($b -join ' ')" } } }
      if ($n -match '^shape_') { $pt = $wb.Worksheets.Item('Report').PivotTables(1); $a = @(Stays $wb); $was = $pt.TableRange2.Address($false, $false), $pt.TableRange1.Address($false, $false); try { [void]$pt.PivotCache().Refresh() } catch { $ok = $false; $note += " refresh: $($_.Exception.Message.Split([char]10)[0])" }; $b = @(Stays $wb); $is = $pt.TableRange2.Address($false, $false), $pt.TableRange1.Address($false, $false)
        $lost = @($a | Where-Object { $_ -notin $b }); if (-not $a.Count) { $ok = $false; $note += ' no cells around' }; if ($lost.Count) { $ok = $false; $note += " lost $($lost -join ',')" }; if ("$was" -ne "$is") { $ok = $false; $note += " moved $($was -join '/') to $($is -join '/')" }; $note += " head $((1..[Math]::Min(6, $pt.TableRange2.Rows.Count) | ForEach-Object { $r = $_; (1..[Math]::Min(6, $pt.TableRange2.Columns.Count) | ForEach-Object { $pt.TableRange2.Cells.Item($r, $_).Text }) -join ',' }) -join ' / ')" }
      if ($n -match '^(table_|filter_.*_table)') { $t = @($wb.Worksheets | ForEach-Object { $_.ListObjects } | Where-Object { $_ }); if ($t.Count -ne 1) { $ok = $false; $note += ' no table' } }
      if ($n -match '^filter_') { $ws = $wb.Worksheets.Item('Data'); $af = if ($n -match '_table$') { $ws.ListObjects.Item(1).AutoFilter } else { $ws.AutoFilter }; if (-not $af -or -not $af.Filters.Item(1).On) { $ok = $false; $note += ' no filter' } else { $a = @(2..8 | Where-Object { -not $ws.Rows.Item($_).Hidden }) -join ','; $af.ApplyFilter(); $b = @(2..8 | Where-Object { -not $ws.Rows.Item($_).Hidden }) -join ','; if ($a -ne $b) { $ok = $false; $note += " rows $a | $b" } } }
      "$(if ($ok) { 'GOOD' } else { 'OTHER' }) $n$note" } catch { "OTHER $n $($_.Exception.Message)" }
    $wb.Close($false) }
} finally { $app.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($app) }
