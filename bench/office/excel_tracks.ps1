# What inserted rows and columns take over in Excel, and what is left of merged areas when their first row or column goes.
param([Parameter(Mandatory)][string]$Out)
$ErrorActionPreference = 'Stop'
$xl = New-Object -ComObject Excel.Application
try {
  $xl.Visible = $false; $xl.DisplayAlerts = $false; $xl.AutomationSecurity = 3
  $base = Join-Path $Out 'base.xlsx'
  $wb = $xl.Workbooks.Add(); $ws = $wb.Worksheets.Item(1)
  foreach ($r in 1..12) { foreach ($c in 1..8) { $ws.Cells.Item($r, $c).Value2 = $r * 10 + $c } }
  $ws.Range('D5').NumberFormat = '#,##0.00'; $ws.Range('D5').Font.Bold = $true; $ws.Range('D5').Interior.Color = 65535
  $ws.Range('D5').Borders.Item(9).LineStyle = 1
  $ws.Range('F5').ClearContents(); $ws.Range('F5').Interior.Color = 255
  $ws.Range('J5').Interior.Color = 255
  $ws.Rows.Item(5).RowHeight = 33; $ws.Columns.Item(4).ColumnWidth = 20
  $ws.Rows.Item(7).Interior.Color = 12611584; $ws.Columns.Item(6).NumberFormat = '0.000'
  $ws.Rows.Item(9).Hidden = $true; $ws.Columns.Item(8).Hidden = $true
  $ws.Rows.Item(11).OutlineLevel = 2; $ws.Rows.Item(12).OutlineLevel = 2
  [void]$ws.Range('C3:C5').Validation.Add(1, 1, 1, '1', '999')
  [void]$ws.Range('D2:D5').FormatConditions.Add(1, 5, '=10')
  [void]$ws.Range('D5:D7').FormatConditions.Add(1, 6, '=1000')
  [void]$ws.Range('B2:D2').Validation.Add(1, 1, 1, '1', '999')
  [void]$ws.Range('B3:D3').FormatConditions.Add(1, 5, '=10')
  $ws.Range('L5:M6').Merge(); $ws.Range('L5').Value2 = 'first'; $ws.Range('L10:M12').Merge(); $ws.Range('L10').Value2 = 'tall'
  $ws.Range('O3:P3').Merge(); $ws.Range('O3').Value2 = 'wide'
  $ws.Range('N5').Formula = '=L5&"x"'
  $wb.SaveAs($base, 51); $wb.Close($false)
  $cases = [ordered]@{
    'rows-after-5' = { param($s) [void]$s.Range('6:7').Insert() }
    'rows-after-7' = { param($s) [void]$s.Range('8:8').Insert() }
    'rows-after-9' = { param($s) [void]$s.Range('10:10').Insert() }
    'rows-after-11' = { param($s) [void]$s.Range('12:12').Insert() }
    'rows-after-12' = { param($s) [void]$s.Range('13:13').Insert() }
    'rows-before-5' = { param($s) [void]$s.Range('5:5').Insert() }
    'rows-before-6' = { param($s) [void]$s.Range('6:6').Insert() }
    'rows-first' = { param($s) [void]$s.Range('1:1').Insert() }
    'columns-after-d' = { param($s) [void]$s.Range('E:F').Insert() }
    'columns-after-f' = { param($s) [void]$s.Range('G:G').Insert() }
    'columns-after-h' = { param($s) [void]$s.Range('I:I').Insert() }
    'columns-before-d' = { param($s) [void]$s.Range('D:D').Insert() }
    'columns-first' = { param($s) [void]$s.Range('A:A').Insert() }
    'gone-merge-first' = { param($s) [void]$s.Range('5:5').Delete() }
    'gone-merge-second' = { param($s) [void]$s.Range('6:6').Delete() }
    'gone-merge-tall' = { param($s) [void]$s.Range('10:11').Delete() }
    'gone-merge-all' = { param($s) [void]$s.Range('5:6').Delete() }
    'gone-merge-column' = { param($s) [void]$s.Range('L:L').Delete() }
    'gone-merge-wide' = { param($s) [void]$s.Range('O:O').Delete() }
  }
  foreach ($name in $cases.Keys) {
    $wb = $xl.Workbooks.Open($base, 0, $false)
    & $cases[$name] $wb.Worksheets.Item(1)
    $wb.SaveAs((Join-Path $Out "$name.xlsx"), 51); $wb.Close($false)
  }
  $wb = $xl.Workbooks.Add(); $ws = $wb.Worksheets.Item(1)
  # Edges before and behind: l, t, r, b thin and L, T, R, B thick. Every second track, so that the cells do not touch.
  $pairs = 'ltrb/', 'ltrb/ltrb', '/ltrb', 'lr/', 'lr/lr', '/lr', 'b/', '/t', 'B/t', 'b/T', 'tb/tb', 'tb/', '/tb', 'l/r', 'L/l', 'ltrb/LTRB', 't/', 't/t', 'b/b', 'l/l', 'ltrb/lr', 'lr/ltrb'
  $edges = @{ l = 7; t = 8; b = 9; r = 10 }
  function Set-Edges($cell, [string]$text, [bool]$turn) {
    foreach ($ch in $text.ToCharArray()) {
      $k = ([string]$ch).ToLower(); if ($turn) { $k = @{ l = 't'; t = 'l'; r = 'b'; b = 'r' }[$k] }
      $e = $cell.Borders.Item($edges[$k]); $e.LineStyle = 1; $e.Weight = if ([char]::IsUpper($ch)) { 4 } else { 2 }
    }
  }
  $i = 0
  foreach ($p in $pairs) {
    $i += 2; $a, $b = $p -split '/'
    $ws.Cells.Item(5, $i + 20).Interior.Color = 65535; $ws.Cells.Item($i + 20, 5).Interior.Color = 65535
    Set-Edges $ws.Cells.Item(5, $i + 20) $a $false; Set-Edges $ws.Cells.Item(6, $i + 20) $b $false
    Set-Edges $ws.Cells.Item($i + 20, 5) $a $true; Set-Edges $ws.Cells.Item($i + 20, 6) $b $true
  }
  $base = Join-Path $Out 'borders.xlsx'; $wb.SaveAs($base, 51); $wb.Close($false)
  foreach ($n in 'rows', 'columns') {
    $wb = $xl.Workbooks.Open($base, 0, $false); $ws = $wb.Worksheets.Item(1)
    if ($n -eq 'rows') { [void]$ws.Range('6:7').Insert() } else { [void]$ws.Range('F:G').Insert() }
    $wb.SaveAs((Join-Path $Out "borders-$n.xlsx"), 51); $wb.Close($false)
  }
} finally { $xl.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($xl); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
