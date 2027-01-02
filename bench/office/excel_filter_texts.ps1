# Filters on empty cells and on texts over 255 characters, which Excel stores in a form of 2010.
param([string]$Out)
$ErrorActionPreference = 'Stop'
$Out = (Resolve-Path $Out).Path
$app = New-Object -ComObject Excel.Application
try {
  $app.Visible = $false; $app.DisplayAlerts = $false
  "build $($app.Version).$($app.Build)"
  $x = 'x' * 300; $z = 'z' * 300; $no = [Type]::Missing
  $cases = [ordered]@{
    filter_long_one = @($x, $no, $no); filter_long_or = @($x, 2, 'North'); filter_long_or_empty = @($x, 2, '=')
    filter_long_and = @(('>' + 'x' * 299), 1, "<$z"); filter_long_not = @("<>$x", $no, $no); filter_long_begins = @("$x*", $no, $no)
    filter_empty = @('=', $no, $no); filter_filled = @('<>', $no, $no)
  }
  foreach ($name in $cases.Keys) {
    $wb = $app.Workbooks.Add(); $ws = $wb.Worksheets.Item(1); $ws.Name = 'Data'; $r = 1
    foreach ($t in 'Flag', $x, 'North', ('z' * 255), '', 'South', $z) { if ($t) { $ws.Cells.Item($r, 1).Value2 = $t }; $ws.Cells.Item($r, 2).Formula = "$r"; $r++ }
    $a, $b, $c = $cases[$name]
    [void]$ws.Range('A1:B7').AutoFilter(1, $a, $(if ($b -is [int]) { $b } else { 1 }), $c)
    "$name | " + ((2..7 | Where-Object { -not $ws.Rows.Item($_).Hidden }) -join ',')
    $wb.RemovePersonalInformation = $true; $wb.SaveAs((Join-Path $Out "$name.xlsx"), 51); $wb.Close($false)
  }
} finally { $app.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($app) }
