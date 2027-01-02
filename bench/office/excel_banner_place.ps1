# Places of headers and footers in several fonts, sizes, lines and scales, one sheet for each case. Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
$page = [string][char]0x9875
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $lines = @("sheet`tnormal`tsize`tcode`tmargin`tscale`tfollows")
  foreach ($normal in @(@('Arial', 10), @('Calibri', 11))) {
    $book = $excel.Workbooks.Add(); $font = $book.Styles.Item('Normal').Font; $font.Name = $normal[0]; $font.Size = [double]$normal[1]; $number = 0
    $cases = @()
    foreach ($code in '', '&8', '&14', '&20', '&"Arial,Regular"&10', '&"Times New Roman,Regular"&12', '&"Calibri,Regular"&16', '&"Verdana,Bold"&9') { $cases += , @($code, 21.6, 100, $true) }
    foreach ($scale in 60, 90, 150) { foreach ($follows in $true, $false) { foreach ($code in '', '&20') { $cases += , @($code, 21.6, $scale, $follows) } } }
    $cases += , @('', 36.0, 100, $true); $cases += , @('two', 21.6, 100, $true); $cases += , @('two', 21.6, 60, $true); $cases += , @('mixed', 21.6, 100, $true); $cases += , @('cjk', 21.6, 100, $true); $cases += , @('cjk', 21.6, 90, $true)
    foreach ($case in $cases) {
      $number++; $sheet = if ($number -eq 1) { $book.Worksheets.Item(1) } else { $book.Worksheets.Add([Type]::Missing, $book.Worksheets.Item($book.Worksheets.Count)) }
      $sheet.Range('A1').Value2 = 'x'; $set = $sheet.PageSetup; $set.PaperSize = 9
      $words = foreach ($word in 'Left', 'Middle', 'Right') { switch ($case[0]) { 'two' { "$word`nsecond" } 'mixed' { "$word&20big" } 'cjk' { "$word $page" } default { "$($case[0])$(if ($case[0] -match '\d$') { ' ' })$word" } } }
      $set.LeftHeader = $words[0]; $set.CenterHeader = $words[1]; $set.RightHeader = $words[2]; $set.LeftFooter = $words[0]; $set.CenterFooter = $words[1]; $set.RightFooter = $words[2]
      $set.HeaderMargin = [double]$case[1]; $set.FooterMargin = [double]$case[1]; $set.LeftMargin = [double]54; $set.RightMargin = [double]54; $set.TopMargin = [double]108; $set.BottomMargin = [double]108
      $set.Zoom = [int]$case[2]; $set.ScaleWithDocHeaderFooter = [bool]$case[3]
      $lines += "$number`t$($normal[0])`t$($normal[1])`t$($case[0])`t$($case[1])`t$($case[2])`t$($case[3])"
    }
    $name = "banner_place_$($normal[0])"; $book.SaveAs((Join-Path $Folder "$name.xlsx"), 51); $book.ExportAsFixedFormat(0, (Join-Path $Folder "$name.pdf")); $book.Close($false)
  }
  [IO.File]::WriteAllLines((Join-Path $Folder 'banner_place.tsv'), $lines)
} finally { $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
