# What Excel writes for half a character when the text leaves the workbook. -Start names a workbook without the
# compatibility version. Writes out.<kind> for every file kind, out.pdf, and lengths.tsv. The clipboard is not used.
param([string]$Out, [string]$Start)
$ErrorActionPreference = 'Stop'
$lines = [Collections.Generic.List[string]]::new()
$kinds = [ordered]@{ 'utf8.csv' = 62; 'ansi.csv' = 6; 'unicode.txt' = 42; 'ansi.txt' = -4158; 'ods' = 60; 'htm' = 44; 'mht' = 45; 'xml' = 46; 'prn' = 36; 'xls' = 56; 'xlsb' = 50 }
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.AskToUpdateLinks = $false; $excel.EnableEvents = $false
  $book = $excel.Workbooks.Open($Start, 0, $false); $book.RemovePersonalInformation = $true
  $s = $book.Worksheets.Item(1); $s.Cells.Clear() | Out-Null
  $s.Range('A1').Value2 = "a$([char]::ConvertFromUtf32(0x1F600))b"
  $s.Range('A2').Formula2 = '=MID(A1,2,1)'; $s.Range('A3').Formula2 = '=MID(A1,3,1)'; $s.Range('A4').Formula2 = '="x"&MID(A1,3,1)&MID(A1,2,1)&"y"'
  $s.Range('A5').Value2 = $s.Range('A2').Value2
  $s.Range('A6').Value2 = "r$([char]::ConvertFromUtf32(0x10F000))s"; $s.Range('A7').Formula2 = '=UNICHAR(1110016)'; $s.Range('A8').Formula2 = '=MID(A6,2,1)'
  $s.Range('B1').Formula2 = '=LEN(A1)'; $s.Range('B6').Formula2 = '=LEN(A6)'; $s.Range('B7').Formula2 = '=LEN(A7)'; $s.Range('B8').Formula2 = '=UNICODE(A7)'
  foreach ($cell in 'B1', 'B6', 'B7', 'B8') { $lines.Add("$cell`t$($s.Range($cell).Formula2)`t$($s.Range($cell).Value2)") }
  foreach ($cell in 'A2', 'A4', 'A6', 'A8') { $lines.Add("Text $cell`t$((([char[]]$s.Range($cell).Text) | ForEach-Object { '{0:X4}' -f [int]$_ }) -join ' ')") }
  $s.ExportAsFixedFormat(0, (Join-Path $Out 'out.pdf'), 0, $false)
  foreach ($kind in $kinds.Keys) {
    try { $book.SaveAs((Join-Path $Out "out.$kind"), $kinds[$kind]); $lines.Add("saved`t$kind") } catch { $lines.Add("refused`t$kind`t$($_.Exception.Message)") }
  }
  $book.Close($false)
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
[IO.File]::WriteAllLines((Join-Path $Out 'lengths.tsv'), $lines)
