# Enter texts with a line break in several ways and list wrapping and row height before and after.
# Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Out)
$ErrorActionPreference = 'Stop'
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3
  $text = "line`n next"
  $cases = [ordered]@{
    'value' = { param($s, $c) $c.Value2 = $text }
    'formula2' = { param($s, $c) $c.Formula2 = $text }
    'three lines' = { param($s, $c) $c.Value2 = "a`nb`nc" }
    'wrap off before' = { param($s, $c) $c.WrapText = $false; $c.Value2 = $text }
    'wrap on then off' = { param($s, $c) $c.WrapText = $true; $c.WrapText = $false; $c.Value2 = $text }
    'fixed height 20' = { param($s, $c) $c.RowHeight = 20; $c.Value2 = $text }
    'fixed height 60' = { param($s, $c) $c.RowHeight = 60; $c.Value2 = $text }
    'font 20' = { param($s, $c) $c.Font.Size = 20; $c.Value2 = $text }
    'second entry after wrap off' = { param($s, $c) $c.Value2 = $text; $c.WrapText = $false; $c.Value2 = "x`ny" }
    'replaced by one line' = { param($s, $c) $c.Value2 = $text; $c.Value2 = 'one' }
    'formula with CHAR(10)' = { param($s, $c) $c.Formula2 = '="a"&CHAR(10)&"b"' }
    'formula with typed break' = { param($s, $c) $c.Formula2 = "=`"a`nb`"" }
    'two cells at once' = { param($s, $c) $s.Range('D6:E6').Value2 = $text }
    'paste cell' = { param($s, $c) $f = $s.Range('H1'); $f.Value2 = $text; [void]$f.Copy($c) }
    'paste values' = { param($s, $c) $f = $s.Range('H1'); $f.Value2 = $text; [void]$f.Copy(); [void]$c.PasteSpecial(-4163); $excel.CutCopyMode = 0 }
    'paste cell without wrap' = { param($s, $c) $f = $s.Range('H1'); $f.Value2 = $text; $f.WrapText = $false; [void]$f.Copy($c) }
    'merged cell' = { param($s, $c) [void]$s.Range($c, $c.Offset(0, 1)).Merge(); $c.Value2 = $text }
    'carriage return' = { param($s, $c) $c.Value2 = "a`rb" }
    'carriage return and line feed' = { param($s, $c) $c.Value2 = "a`r`nb" }
    'break at the end' = { param($s, $c) $c.Value2 = "a`n" }
    'text format' = { param($s, $c) $c.NumberFormat = '@'; $c.Value2 = $text }
    'unlocked cell of a protected sheet' = { param($s, $c) $c.Locked = $false; $s.Protect('x'); $c.Value2 = $text }
    'protected sheet that allows formats' = { param($s, $c) $c.Locked = $false; $m = [Type]::Missing; $s.Protect('x', $m, $m, $m, $m, $true, $true, $true); $c.Value2 = $text }
    'wide text wraps too' = { param($s, $c) $c.Value2 = "a long text that does not fit`nb" }
    'replace command' = { param($s, $c) $c.Value2 = 'a-b'; [void]$s.Range('D1:D9').Replace('-', "`n") }
  }
  $to = [IO.StreamWriter]::new($Out, $false, [Text.UTF8Encoding]::new($false)); $to.NewLine = "`n"
  try {
    $to.WriteLine("build $($excel.Version).$($excel.Build)")
    foreach ($name in $cases.Keys) {
      $book = $excel.Workbooks.Add(); $sheet = $book.Worksheets.Item(1); $cell = $sheet.Range('D6'); $before = $cell.RowHeight
      try { & $cases[$name] $sheet $cell; $note = '' } catch { $note = $_.Exception.Message }
      $to.WriteLine("$name`twrap=$($cell.WrapText)`theight=$before>$($cell.RowHeight)`tneighbor=$($cell.Offset(0, 1).WrapText)`twidth=$($cell.ColumnWidth)`ttext=$(([string]$cell.Value2).Replace("`r", '\r').Replace("`n", '\n'))`t$note")
      $book.Close($false)
    }
  } finally { $to.Dispose() }
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
