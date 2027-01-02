# What CODE, CHAR, ASC, DBCS and LENB answer on this Windows, for every character of the basic plane.
# Writes codes.tsv: page<TAB>system locale, then function, argument, answer (texts as UTF-16 units in hex).
param([string]$Out)
$ErrorActionPreference = 'Stop'
$lines = [Collections.Generic.List[string]]::new()
function Show($v) {
  if ($null -eq $v) { '-' } elseif ($v -is [double]) { 'n:' + $v.ToString('R', [Globalization.CultureInfo]::InvariantCulture) }
  elseif ($v -is [int]) { "e:$($v + 2146828288)" } else { 't:' + (([char[]]$v | ForEach-Object { '{0:X4}' -f [int]$_ }) -join ' ') }
}
$page = (Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\Nls\CodePage').ACP
$lines.Add("page`t$page`t$((Get-WinSystemLocale).Name)")
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.AskToUpdateLinks = $false; $excel.EnableEvents = $false
  $book = $excel.Workbooks.Add(); $book.RemovePersonalInformation = $true
  $s = $book.Worksheets.Item(1)
  $s.Range('A1:A65535').Formula2 = '=IFERROR(UNICHAR(ROW()),"")'
  $s.Range('B1:B65535').Formula2 = '=CODE(A1)'
  $s.Range('C1:C65535').Formula2 = '=CHAR(ROW())'
  $s.Range('D1:D65535').Formula2 = '=ASC(A1)'
  $s.Range('E1:E65535').Formula2 = '=DBCS(A1)'
  $s.Range('F1:F65535').Formula2 = '=LENB(A1)'
  $excel.Calculate()
  $all = $s.Range('A1:F65535').Value2
  $names = 'CODE', 'CHAR', 'ASC', 'DBCS', 'LENB'
  for ($r = 1; $r -le 65535; $r++) {
    if ($all[$r, 1] -eq '' -and $r -gt 255) { continue }
    for ($c = 0; $c -lt 5; $c++) {
      $v = $all[$r, ($c + 2)]
      $usual = switch ($c) { 1 { $r -gt 255 -and $v -is [int] } 2 { $v -ceq $all[$r, 1] } 3 { $v -ceq $all[$r, 1] } 4 { $v -eq 1 } default { $false } }
      if (-not $usual) { $lines.Add("$($names[$c])`t$r`t$(Show $v)") }
    }
  }
  $book.Close($false)
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
[IO.File]::WriteAllLines((Join-Path $Out 'codes.tsv'), $lines)
