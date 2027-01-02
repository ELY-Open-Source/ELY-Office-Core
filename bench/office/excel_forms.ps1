# How Excel stores a formula and what it makes of a plain one. -Step write: forms.xlsx with the formulas of -List in column H.
# -Step read: opens -Source, recalculates and writes read.tsv: row, formula as Excel shows it, value.
# -Step verify: -List has row, column and formula for cells of -Source. verify.tsv: row, column, formula, then formula and
# value as opened, value calculated anew, and formula and value after the same formula was typed there.
param([string]$Out, [string]$Step, [string]$List, [string]$Source)
$ErrorActionPreference = 'Stop'
function Show($v) {
  if ($null -eq $v) { '-' } elseif ($v -is [double]) { 'n:' + $v.ToString('R', [Globalization.CultureInfo]::InvariantCulture) }
  elseif ($v -is [int]) { "e:$($v + 2146828288)" } else { "t:$v" }
}
# Excel turns calls down while it is busy with a file it has just opened.
function Sheet($book, $key) {
  for ($i = 0; $i -lt 100; $i++) {
    try { $sheet = $book.Worksheets.Item($key); if ($sheet) { return $sheet } } catch [Runtime.InteropServices.COMException], [Management.Automation.RuntimeException] { }
    Start-Sleep -Milliseconds 200
  }
  throw "Excel does not answer for $Source"
}
$lines = [Collections.Generic.List[string]]::new()
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.AskToUpdateLinks = $false; $excel.EnableEvents = $false
  if ($Step -eq 'write') {
    $book = $excel.Workbooks.Add(); $book.RemovePersonalInformation = $true
    $s = $book.Worksheets.Item(1); $s.Name = 'Forms'
    for ($r = 1; $r -le 3; $r++) { $s.Cells.Item($r, 1).Value2 = $r; $s.Cells.Item($r, 2).Value2 = $r * 10; $s.Cells.Item($r, 3).Value2 = "t$r" }
    $s.Range('D1').Formula2 = '=SEQUENCE(2)'; $s.Range('E1').Value2 = 'n'; $s.Range('F1').Value2 = 'm'; $s.Range('E2').Value2 = 5; $s.Range('E3').Value2 = 6; $s.Range('F2').Value2 = 7; $s.Range('F3').Value2 = 8
    $t = $s.ListObjects.Add(1, $s.Range('E1:F3'), $null, 1); $t.Name = 'Rows'
    [void]$book.Names.Add('Area', '=Forms!$A$1:$A$3'); [void]$book.Names.Add('One', '=Forms!$A$2'); [void]$book.Names.Add('Plus', '=LAMBDA(a,b,a+b)'); [void]$book.Names.Add('Pair', '={1,2}')
    $row = 0
    foreach ($formula in [IO.File]::ReadAllLines($List)) {
      $row += 5
      try { $s.Cells.Item($row, 8).Formula2 = $formula; $lines.Add("$row`t$formula`t$($s.Cells.Item($row, 8).Formula2)`t$(Show $s.Cells.Item($row, 8).Value2)") } catch { $lines.Add("$row`t$formula`trefused`t-") }
    }
    $book.SaveAs((Join-Path $Out 'forms.xlsx'), 51); $book.Close($false)
  } elseif ($Step -eq 'verify') {
    $idle = $excel.Workbooks.Add(); $excel.Calculation = -4135; $excel.CalculateBeforeSave = $false
    $book = $excel.Workbooks.Open($Source, 0, $true); $s = Sheet $book 1
    $cells = foreach ($line in [IO.File]::ReadAllLines($List)) { $f = $line.Split("`t"); [pscustomobject]@{ Cell = $s.Cells.Item([int]$f[0], [int]$f[1]); Place = "$($f[0])`t$($f[1])"; Formula = $f[2]; Out = '' } }
    foreach ($c in $cells) { $c.Out = "$($c.Cell.Formula2)`t$(Show $c.Cell.Value2)" }
    $excel.CalculateFull()
    foreach ($c in $cells) { $c.Out += "`t$(Show $c.Cell.Value2)" }
    foreach ($c in $cells) { try { $c.Cell.Formula2 = $c.Formula } catch { $c.Out += "`trefused`t-"; $c.Cell = $null } }
    $excel.CalculateFull()
    foreach ($c in $cells) { if ($c.Cell) { $c.Out += "`t$($c.Cell.Formula2)`t$(Show $c.Cell.Value2)" }; $lines.Add("$($c.Place)`t$($c.Formula)`t$($c.Out)") }
    $book.Close($false); $idle.Close($false)
  } else {
    $book = $excel.Workbooks.Open($Source, 0, $true); $s = Sheet $book 'Forms'; $excel.CalculateFull()
    $last = $s.UsedRange.Row + $s.UsedRange.Rows.Count
    for ($row = 5; $row -le $last; $row += 5) { $c = $s.Cells.Item($row, 8); if ($c.HasFormula) { $lines.Add("$row`t$($c.Formula2)`t$(Show $c.Value2)") } }
    $book.Close($false)
  }
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
[IO.File]::WriteAllLines((Join-Path $Out "$Step.tsv"), $lines)
