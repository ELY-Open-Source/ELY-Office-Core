# Sheets that Excel protects, and what their formulas show before and after an unlocked input changes.
# Writes plain.xlsx, keyed.xlsx (with a password) and answers.tsv: file, moment, cell, value.
param([string]$Out)
$ErrorActionPreference = 'Stop'
$lines = [Collections.Generic.List[string]]::new()
function Show($v) {
  if ($null -eq $v) { '-' } elseif ($v -is [double]) { 'n:' + $v.ToString('R', [Globalization.CultureInfo]::InvariantCulture) }
  elseif ($v -is [bool]) { "b:$v".ToUpper().Replace('B:', 'b:') } elseif ($v -is [int]) { "e:$($v + 2146828288)" } else { "t:$v" }
}
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.AskToUpdateLinks = $false; $excel.EnableEvents = $false
  foreach ($name in 'plain', 'keyed') {
    $book = $excel.Workbooks.Add(); $book.RemovePersonalInformation = $true
    $s = $book.Worksheets.Item(1); $s.Name = 'Locked'
    $d = $book.Worksheets.Add([Type]::Missing, $s); $d.Name = 'Data'
    $d.Range('A1').Formula = 'Kind'; $d.Range('B1').Formula = 'Count'
    $d.Range('A2').Formula = 'a'; $d.Range('B2').Formula = '1'; $d.Range('A3').Formula = 'b'; $d.Range('B3').Formula = '2'; $d.Range('A4').Formula = 'a'; $d.Range('B4').Formula = '4'
    $s.Range('A1').Formula = '2'; $s.Range('A1').Locked = $false
    $s.Range('B1').Formula2 = '=A1*3'; $s.Range('B2').Formula2 = '=B1+Data!B4'
    $s.Range('D1').Formula2 = '=SEQUENCE(3)*A1'; $s.Range('E1').Formula2 = '=SEQUENCE(A1)'; $s.Range('B3').Formula2 = '=SUM(D1#)'
    $s.Range('G1').Formula = 'n'; $s.Range('H1').Formula = 'm'; $s.Range('G2').Formula = '5'; $s.Range('G3').Formula = '6'
    $table = $s.ListObjects.Add(1, $s.Range('G1:H3'), $null, 1); $table.Name = 'Rows'
    $s.Range('H2').Formula2 = '=[@n]*$A$1'; $s.Range('H3').Formula2 = '=[@n]*$A$1'; $s.Range('B4').Formula2 = '=SUM(Rows[m])'
    $cache = $book.PivotCaches().Create(1, 'Data!R1C1:R4C2'); $pivot = $cache.CreatePivotTable('Locked!R1C11', 'Totals')
    $pivot.PivotFields('Kind').Orientation = 1; [void]$pivot.AddDataField($pivot.PivotFields('Count'), 'Sum of Count', -4157)
    $s.Range('B5').Formula2 = '=L2*A1'
    if ($name -eq 'keyed') { $s.Protect('eoc') } else { $s.Protect() }
    $book.SaveAs((Join-Path $Out "$name.xlsx"), 51)
    foreach ($moment in 'before', 'after') {
      if ($moment -eq 'after') { $s.Range('A1').Formula = '4' }
      foreach ($cell in 'B1', 'B2', 'B3', 'B4', 'B5', 'D1', 'D2', 'D3', 'E1', 'E2', 'E3', 'E4', 'E5', 'H2', 'H3', 'K2', 'L2', 'L4') { $lines.Add("$name`t$moment`t$cell`t$(Show $s.Range($cell).Value2)") }
    }
    foreach ($cell in 'B1', 'D1', 'D2', 'H2', 'L2', 'F9') {
      try { $s.Range($cell).Formula = '1'; $lines.Add("$name`ttyping`t$cell`taccepted") } catch { $lines.Add("$name`ttyping`t$cell`trefused") }
    }
    $book.Close($false)
  }
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
[IO.File]::WriteAllLines((Join-Path $Out 'answers.tsv'), $lines)
