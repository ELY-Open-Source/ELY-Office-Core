# Conditional formats that compare a cell with its whole range, with text, blanks, errors and dates.
# Saves one worksheet per rule and lists which cells Excel colors. Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $out = [IO.StreamWriter]::new((Join-Path $Folder 'conditions.tsv'), $false, [Text.UTF8Encoding]::new($false)); $out.NewLine = "`n"
  $book = $excel.Workbooks.Add()
  $today = [int][DateTime]::Today.ToOADate()
  # Formulas as typed. A leading quote makes text.
  $numbers = '1', '2', '2', '3', '4', '5', '5', '6', '7', '8', '9', '10', '', "'7", 'abc', 'TRUE', '=1/0', '=4/2', '-3', '2.5'
  $mixed = '1', "'1", 'a', 'A', 'a*', 'ab', '', '', 'TRUE', "'TRUE", '=1/0', '=2/0', '=NA()', '1.0', '=""', '=""', 'é', 'e', "' a", '~'
  $words = 'Report', 'a report', 'port', 'reporting', 'REPORT', '', "'12", '12', '=1/0', '=""', "' ", 'TRUE', 'rep*rt', 're?ort', 'x12y'
  $days = (-40, -32, -31, -14, -8, -7, -6, -5, -4, -3, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 8, 14, 28, 31, 32, 45 | ForEach-Object { "$($today + $_)" }) + @("$today.75", '', 'text')
  $plain = '1', '2', '2', '3', '4', '5', '5', '6', '7', '8', '9', '10', '', "'70", 'abc', 'TRUE', '-3', '2.5', '1.5', '11'
  $odd = '=""', '', '', "'>5", '6', '7', "'=6", "'?", 'x', "'<>x", '0.1', "'0.1", "'1e1", '10', "'50%", '0.5', "'1/2/2027", '46389', "'~*", "'*"
  $cases = [ordered]@{}
  foreach ($above in 0, 1, 2, 3) { $cases["average-$above"] = @($numbers, { param($r) $f = $r.FormatConditions.AddAboveAverage(); $f.AboveBelow = $above; $f }.GetNewClosure()) }
  foreach ($n in 1, 2, 3) { foreach ($above in 4, 5) { foreach ($set in 'errors', 'plain') { $data = if ($set -eq 'plain') { $plain } else { $numbers }
    $cases["deviation-$above-$n-$set"] = @($data, { param($r) $f = $r.FormatConditions.AddAboveAverage(); $f.AboveBelow = $above; $f.NumStdDev = $n; $f }.GetNewClosure()) } } }
  foreach ($bottom in 0, 1) { foreach ($percent in $false, $true) { foreach ($rank in 1, 3, 7, 10, 33, 99) {
    $cases["top-$bottom-$([int]$percent)-$rank"] = @($numbers, { param($r) $f = $r.FormatConditions.AddTop10(); $f.TopBottom = 1 - $bottom; $f.Rank = $rank; $f.Percent = $percent; $f }.GetNewClosure()) } } }
  foreach ($kind in 0, 1) { foreach ($set in 'numbers', 'mixed', 'odd') { $data = @{ numbers = $numbers; mixed = $mixed; odd = $odd }[$set]
    $cases["unique-$kind-$set"] = @($data, { param($r) $f = $r.FormatConditions.AddUniqueValues(); $f.DupeUnique = $kind; $f }.GetNewClosure()) } }
  foreach ($operator in 0, 1, 2, 3) { foreach ($text in 'report', '12', '') { if ($text -ne '') {
    $cases["text-$operator-$text"] = @($words, { param($r) $r.FormatConditions.Add(9, [Type]::Missing, [Type]::Missing, [Type]::Missing, $text, $operator) }.GetNewClosure()) } } }
  foreach ($kind in 10, 13, 16, 17) { $cases["state-$kind"] = @($mixed, { param($r) $r.FormatConditions.Add($kind) }.GetNewClosure()) }
  foreach ($period in 0..9) { $cases["period-$period"] = @($days, { param($r) $f = $r.FormatConditions.Add(11, [Type]::Missing, [Type]::Missing, [Type]::Missing, [Type]::Missing, [Type]::Missing, $period); $f }.GetNewClosure()) }
  while ($book.Worksheets.Count -lt $cases.Count) { [void]$book.Worksheets.Add([Type]::Missing, $book.Worksheets.Item($book.Worksheets.Count)) }
  try {
    $out.WriteLine("build $($excel.Version).$($excel.Build) today $today")
    $i = 0
    foreach ($name in $cases.Keys) {
      $i++; $data, $rule = $cases[$name]; $sheet = $book.Worksheets.Item($i); $sheet.Name = $name
      for ($r = 1; $r -le $data.Count; $r++) { if ($data[$r - 1] -ne '') { $sheet.Cells.Item($r, 1).Formula = $data[$r - 1] } }
      $range = $sheet.Range($sheet.Cells.Item(1, 1), $sheet.Cells.Item($data.Count, 1))
      try { $format = & $rule $range } catch { $out.WriteLine("$name`tfailed $($_.Exception.Message)"); continue }
      $format.Interior.Color = 0x00FF00
      $excel.Calculate()
      $hits = for ($r = 1; $r -le $data.Count; $r++) { if ($sheet.Cells.Item($r, 1).DisplayFormat.Interior.Color -eq 0x00FF00) { '1' } else { '0' } }
      $out.WriteLine("$name`t$(-join $hits)")
    }
    $book.SaveAs((Join-Path $Folder 'conditions.xlsx'), 51); $book.Close($false)
  } finally { $out.Dispose() }
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
