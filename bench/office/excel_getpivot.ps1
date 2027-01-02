# GETPIVOTDATA on three pivot tables of one sheet. Writes getpivot.xlsx and excel-getpivot.tsv: formula, answer.
# $In holds one formula in each line.
param([string]$In, [string]$Dir)
$ErrorActionPreference = 'Stop'
$r = [Collections.Generic.List[string]]::new()
function Show($v) { if ($null -eq $v) { '-' } elseif ($v -is [double]) { 'n:' + $v.ToString('R', [Globalization.CultureInfo]::InvariantCulture) } elseif ($v -is [bool]) { "b:$v" } elseif ($v -is [int]) { "e:$($v + 2146828288)" } else { "t:$v" } }
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.AskToUpdateLinks = $false
  $book = $excel.Workbooks.Add(); $book.RemovePersonalInformation = $true; $s = $book.Worksheets.Item(1); $s.Name = 'Data'
  $rows = @('Region', 'Product', 'Year', 'Amount', 'Units'), @('North', 'Tea', 2024, 10, 1), @('North', 'Coffee', 2024, 20, 2), @('South', 'Tea', 2024, 30, 3), @('South', 'Coffee', 2025, 40, 4), @('North', 'Tea', 2025, 50, 5), @('West', 'Milk', 2025, 60, 6), @('South', 'Tea', 2025, 70, 7)
  for ($i = 0; $i -lt $rows.Count; $i++) { for ($j = 0; $j -lt 5; $j++) { $s.Cells.Item($i + 1, $j + 1).Formula = "$($rows[$i][$j])" } }
  $p = $book.Worksheets.Add([Type]::Missing, $s); $p.Name = 'P'
  $cache = $book.PivotCaches().Create(1, 'Data!R1C1:R8C5')
  $one = $cache.CreatePivotTable('P!R3C1', 'One')
  $one.PivotFields('Region').Orientation = 1; $one.PivotFields('Product').Orientation = 1; $one.PivotFields('Year').Orientation = 2
  [void]$one.AddDataField($one.PivotFields('Amount'), 'Sum of Amount', -4157)
  $two = $cache.CreatePivotTable('P!R3C10', 'Two')
  $two.PivotFields('Region').Orientation = 1
  [void]$two.AddDataField($two.PivotFields('Amount'), 'Money', -4157); [void]$two.AddDataField($two.PivotFields('Units'), 'Average of Units', -4106)
  $three = $cache.CreatePivotTable('P!R30C1', 'Three')
  $three.PivotFields('Region').Orientation = 1; $three.PivotFields('Year').Orientation = 3
  [void]$three.AddDataField($three.PivotFields('Amount'), 'Sum of Amount ', -4157); $three.ColumnGrand = $false
  $three.PivotFields('Year').CurrentPage = '2025'
  foreach ($f in [IO.File]::ReadAllLines($In)) {
    $c = $p.Range('Z50'); [void]$p.Range('Z50:AC55').Clear()
    try { $c.Formula2 = $f } catch { $r.Add("$f`tREFUSED"); continue }
    $area = if ($c.HasSpill) { $c.SpillingToRange } else { $c }
    $r.Add("$f`t$((@($area.Cells) | ForEach-Object { Show $_.Value2 }) -join '|')")
  }
  [void]$p.Range('Z50:AC55').Clear()
  $book.SaveAs((Join-Path $Dir 'getpivot.xlsx').Replace('/', '\'), 51)
  $book.Close($false)
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
[IO.File]::WriteAllLines((Join-Path $Dir 'excel-getpivot.tsv'), $r)
