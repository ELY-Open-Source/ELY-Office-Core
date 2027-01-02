# The block of filled cells around a cell: .\excel_region.ps1 -Out crates\eoc-table\tests\excel
# Run it through .tools\office.py excel. Each line has a worksheet of 9 by 9 cells, rows split by |, where x is filled, f is a formula
# with an empty text and m is a format alone. Then follow cells with the block that Excel finds around them.
param([Parameter(Mandatory)][string]$Out)
$ErrorActionPreference = 'Stop'
$log = [System.Collections.Generic.List[string]]::new()
$app = New-Object -ComObject Excel.Application
try {
  $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.AskToUpdateLinks = $false
  $log.Add("# Excel $($app.Version).$($app.Build), written by bench/office/excel_region.ps1")
  $book = $app.Workbooks.Add(); $sheet = $book.Worksheets.Item(1); $random = [Random]::new(7)
  $plans = [System.Collections.Generic.List[string]]::new()
  foreach ($fixed in '.........|.xxx.....|.xxx.....|.........|....x....|.........|.........|.........|x.......x', 'x........|.x.......|..x......|...x.....|....x....|.....x...|......x..|.......x.|........x',
    'xxxxxxxxx|x.......x|x.......x|x...x...x|x.......x|x.......x|x.......x|x.......x|xxxxxxxxx', '.........|.........|.........|.........|.........|.........|.........|.........|.........',
    'xf.......|ff.......|.........|..mm.....|..mm.....|.........|.....ff..|......f..|.........') { $plans.Add($fixed) }
  foreach ($share in 8, 15, 22, 30, 45) { foreach ($n in 1..8) { $plans.Add((@(1..9 | ForEach-Object { -join @(1..9 | ForEach-Object { if ($random.Next(100) -lt $share) { 'x' } else { '.' } }) }) -join '|')) } }
  foreach ($plan in $plans) {
    [void]$sheet.Cells.Clear(); $r = 0
    foreach ($row in $plan.Split('|')) { $r++; for ($c = 1; $c -le 9; $c++) { switch ($row[$c - 1]) { 'x' { $sheet.Cells.Item($r, $c).Value2 = 'x' } 'f' { $sheet.Cells.Item($r, $c).Formula = '=""' } 'm' { $sheet.Cells.Item($r, $c).Interior.Color = 255 } } } }
    $found = foreach ($cell in 'A1', 'C3', 'E5', 'B8', 'I9', 'G2', 'D7', 'K12') { "$cell=$($sheet.Range($cell).CurrentRegion.Address($false, $false))" }
    $log.Add("$plan`t$($found -join "`t")")
  }
  $book.Close($false)
  [IO.File]::WriteAllText((Join-Path $Out 'region.tsv'), ($log -join "`n") + "`n")
} finally {
  foreach ($open in @($app.Workbooks)) { $open.Close($false) }
  $app.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($app); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
