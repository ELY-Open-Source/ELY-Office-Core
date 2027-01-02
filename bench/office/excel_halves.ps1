# What Excel does with one half of a character that takes two UTF-16 units. Writes halves.tsv: formula, answer (texts as
# UTF-16 units in hex), and halves.xlsx with the formulas in column B. New workbooks count whole characters, so it fills
# an older one: -Start names a workbook without the compatibility version.
param([string]$Out, [string]$Start)
$ErrorActionPreference = 'Stop'
function Show($v) {
  if ($null -eq $v) { '-' } elseif ($v -is [double]) { 'n:' + $v.ToString('R', [Globalization.CultureInfo]::InvariantCulture) }
  elseif ($v -is [bool]) { "b:$v".ToUpper().Replace('B:', 'b:') } elseif ($v -is [int]) { "e:$($v + 2146828288)" } else { 't:' + (([char[]]$v | ForEach-Object { '{0:X4}' -f [int]$_ }) -join ' ') }
}
$formulas = @'
=LEFT(A1,2)
=RIGHT(A1,2)
=MID(A1,2,1)
=MID(A1,3,1)
=MID(A1,2,1)&MID(A1,3,1)
=MID(A1,3,1)&MID(A1,2,1)
=LEN(MID(A1,2,1)&MID(A1,3,1))
=LEN(MID(A1,2,1))
=LENB(MID(A1,2,1))
=CONCAT(MID(A1,SEQUENCE(LEN(A1)),1))
=CONCAT(MID(A1,SEQUENCE(LEN(A1)),1))=A1
=TEXTJOIN("",TRUE,MID(A1,SEQUENCE(LEN(A1)),1))
=CONCAT(MID(A1,SEQUENCE(LEN(A1),1,LEN(A1),-1),1))
=LEN(CONCAT(MID(A1,SEQUENCE(LEN(A1)),1)))
=EXACT(MID(A1,2,1),MID(A2,2,1))
=EXACT(MID(A1,3,1),MID(A2,3,1))
=MID(A1,2,1)=MID(A2,2,1)
=MID(A1,3,1)=MID(A2,3,1)
=MID(A1,3,1)<MID(A2,3,1)
=MID(A1,2,1)<"z"
=MID(A1,2,1)<UNICHAR(65533)
=MID(A1,2,1)=UNICHAR(65533)
=UNICODE(MID(A1,2,1))
=UNICODE(MID(A1,3,1))
=UNICODE(MID(A1,3,1)&"x")
=UNICODE(MID(A1,2,1)&MID(A1,3,1))
=UPPER(MID(A1,2,2))
=UPPER(MID(A1,2,1))
=LOWER(MID(A1,3,1))
=PROPER(MID(A1,3,2))
=TRIM(MID(A1,3,1)&"  x ")
=CLEAN(MID(A1,2,1))
=REPT(MID(A1,2,1),2)
=SUBSTITUTE(A1,MID(A1,2,1),"-")
=SUBSTITUTE(A1,MID(A1,3,1),"-")
=SUBSTITUTE(A3,MID(A1,2,1),"-")
=FIND(MID(A1,3,1),A1)
=FIND(MID(A1,2,1),A1)
=SEARCH(MID(A1,3,1),A1)
=SEARCH("?",A1,3)
=SEARCH("?b",A1)
=FIND("",A1,3)
=REPLACE(A1,3,1,"")
=REPLACE(A1,2,1,"")
=REPLACE(A1,2,1,MID(A2,2,1))
=LEFT(A1,2)&RIGHT(A1,2)
=LEFT(A1,2)&RIGHT(A2,2)
=ISTEXT(MID(A1,2,1))
=MID(A1,2,1)&""
=T(MID(A1,2,1))
=VALUE(MID(A1,2,1))
=TEXTBEFORE(A1,MID(A1,3,1))
=TEXTAFTER(A1,MID(A1,2,1))
=TEXTSPLIT(A3,MID(A1,2,1))
=ENCODEURL(MID(A1,2,1))
=CODE(MID(A1,2,1))
=MATCH(MID(A1,2,1),A4:A5,0)
=XLOOKUP(MID(A1,2,1),A4:A5,{1;2})
=COUNTIF(A4:A5,MID(A1,2,1))
=COUNTIF(A4:A5,"?")
=COUNTIF(A1:A3,"a??b")
=COUNTIF(A1:A3,"a?b")
=ROWS(UNIQUE(A4:A5))
=ROWS(UNIQUE(A4:A6))
=A4&A5
=LEN(A4&A5)
=LAMBDA(x,LEN(x))(MID(A1,2,1))
=VALUETOTEXT(MID(A1,2,1),1)
=TEXT(1,"0")&MID(A1,2,1)
=TEXT(MID(A1,2,1),"@@")
'@ -split "`r?`n"
$lines = [Collections.Generic.List[string]]::new()
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.AskToUpdateLinks = $false; $excel.EnableEvents = $false
  $book = $excel.Workbooks.Open($Start, 0, $false); $book.RemovePersonalInformation = $true
  $s = $book.Worksheets.Item(1); $s.Cells.Clear() | Out-Null
  $s.Range('A1').Value2 = "a$([char]::ConvertFromUtf32(0x1F600))b"; $s.Range('A2').Value2 = "a$([char]::ConvertFromUtf32(0x1F601))b"
  $s.Range('A3').Value2 = "a$([char]::ConvertFromUtf32(0x1F600))b$([char]::ConvertFromUtf32(0x1F601))c"
  $s.Range('A4').Formula2 = '=MID(A1,2,1)'; $s.Range('A5').Formula2 = '=MID(A1,3,1)'; $s.Range('A6').Formula2 = '=MID(A2,2,1)'
  for ($i = 0; $i -lt $formulas.Count; $i++) {
    $at = $s.Cells.Item($i + 1, 2)
    $at.Formula2 = $formulas[$i]; $v = $at.Value2
    $lines.Add("$($formulas[$i])`t$(Show $v)")
  }
  $s.Range('D1').Formula2 = '=MID(A1,2,1)'; $s.Range('D1').Value2 = $s.Range('D1').Value2
  $s.Range('D2').Value2 = $s.Range('A5').Value2
  $lines.Add("typed high half`t$(Show $s.Range('D1').Value2)"); $lines.Add("typed low half`t$(Show $s.Range('D2').Value2)")
  $book.SaveAs((Join-Path $Out 'halves.xlsx'), 51); $book.Close($false)
  $book = $excel.Workbooks.Open((Join-Path $Out 'halves.xlsx'), 0, $true); $s = $book.Worksheets.Item(1)
  foreach ($cell in 'D1', 'D2', 'A4', 'A5') { $lines.Add("reopened $cell`t$(Show $s.Range($cell).Value2)") }
  $book.Close($false)
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
[IO.File]::WriteAllLines((Join-Path $Out 'halves.tsv'), $lines)
