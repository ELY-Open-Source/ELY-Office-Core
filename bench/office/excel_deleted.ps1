# What names and formulas become in Excel when a row and then a whole sheet of their cells is deleted.
# Writes deleted.xlsx, the state after both, and excel-deleted.tsv: moment, name or cell, place, formula, shown text.
param([string]$Dir)
$ErrorActionPreference = 'Stop'
$Dir = $Dir.Replace('/', '\'); $file = "$Dir\deleted.xlsx"; Remove-Item $file -ErrorAction SilentlyContinue
$r = [Collections.Generic.List[string]]::new()
function List($book, $moment) {
  foreach ($n in $book.Names) { $r.Add("$moment`tname`t$($n.Name)`t$($n.RefersTo)") }
  foreach ($c in $book.Worksheets.Item('Keep').Range('A1:A7').Cells) { $r.Add("$moment`tcell`t$($c.Address($false, $false))`t$($c.Formula2)`t$($c.Text)") }
}
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.AskToUpdateLinks = $false
  $b = $excel.Workbooks.Add(); $b.RemovePersonalInformation = $true; $k = $b.Worksheets.Item(1); $k.Name = 'Keep'
  $a = $b.Worksheets.Add([Type]::Missing, $k); $a.Name = 'Gone'
  $c = $b.Worksheets.Add([Type]::Missing, $a); $c.Name = 'My S'
  $z = $b.Worksheets.Add([Type]::Missing, $c); $z.Name = 'Last'
  $names = [ordered]@{ one = '=Gone!$B$2'; area = '=Gone!$B$2:$C$4'; column = '=Gone!$B:$B'; sum = '=SUM(Gone!$B$2:$B$3)+Keep!$C$1'; row = "='My S'!`$B`$5"; rows = "='My S'!`$B`$5:`$C`$5"; mixed = "='My S'!`$B`$5+Gone!`$B`$2"; whole = '=Gone:Last!$B$2' }
  foreach ($n in $names.Keys) { [void]$b.Names.Add("n_$n", $names[$n]) }
  $i = 1; foreach ($f in '=Gone!B2', '=SUM(Gone!B2:C4)', "='My S'!B5", "=SUM('My S'!B5:C5)+'My S'!B6", '=SUM(Gone:Last!B2)', '=n_one', '=Gone!$B:$B Gone!$2:$2') { $k.Range("A$i").Formula2 = $f; $i++ }
  List $b 'before'
  [void]$c.Rows.Item(5).Delete(); List $b 'row'
  [void]$a.Delete(); List $b 'sheet'
  $b.SaveAs($file, 51); $b.Close($false)
  $b = $excel.Workbooks.Open($file, 0, $true); List $b 'reopened'; $b.Close($false)
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
[IO.File]::WriteAllLines("$Dir\excel-deleted.tsv", $r)
