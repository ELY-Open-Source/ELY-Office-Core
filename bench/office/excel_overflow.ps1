# How far text beyond its cell extends the printed columns and where it goes on after a page break. Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
$long = (1..40 | ForEach-Object { "word$_" }) -join ' '
$cases = [ordered]@{
  'left' = { param($s) $s.Range('A1').Value2 = $long }
  'inside' = { param($s) $s.Range('A1').Value2 = $long; $s.Range('T3').Value2 = 'x' }
  'blocked' = { param($s) $s.Range('A1').Value2 = $long; $s.Range('L1').Value2 = 'x' }
  'right' = { param($s) $s.Range('T1').Value2 = $long; $s.Range('T1').HorizontalAlignment = -4152 }
  'center' = { param($s) $s.Range('H1').Value2 = $long; $s.Range('H1').HorizontalAlignment = -4108 }
  'area' = { param($s) $s.Range('A1').Value2 = $long; $s.PageSetup.PrintArea = 'A1:C4' }
  'area wide' = { param($s) $s.Range('A1').Value2 = $long; $s.PageSetup.PrintArea = 'A1:L4' }
  'fit' = { param($s) $s.Range('A1').Value2 = $long; $s.PageSetup.Zoom = $false; $s.PageSetup.FitToPagesWide = 1; $s.PageSetup.FitToPagesTall = 1 }
  'formula' = { param($s) $s.Range('A1').Formula = "=`"$long`"" }
  'wrap' = { param($s) $s.Range('A1').Value2 = $long; $s.Range('A1').WrapText = $true }
  'fill' = { param($s) $s.Range('A1').Value2 = $long; $s.Range('A1').HorizontalAlignment = 5 }
  'merged' = { param($s) $s.Range('A1').Value2 = $long; $s.Range('A1:B1').Merge() }
  'break' = { param($s) $s.Range('A1').Value2 = "$long`nsecond"; $s.Range('A1').WrapText = $false }
  'hidden next' = { param($s) $s.Range('A1').Value2 = $long; $s.Columns.Item(3).Hidden = $true }
  'number' = { param($s) $s.Range('A1').Value2 = 123456789; $s.Range('A1').NumberFormat = '0.000000000000000000' }
  'turned' = { param($s) $s.Range('A1').Value2 = $long; $s.Range('A1').Orientation = 45 }
  'indent' = { param($s) $s.Range('A1').Value2 = 'iiiiiiii'; $s.Range('A1').IndentLevel = 6 }
  'fill after' = { param($s) $s.Range('A1').Value2 = $long; $s.Range('D1').Interior.Color = 65535 }
  'repeat' = { param($s) $s.Range('A1').Value2 = $long; $s.Range('B60').Value2 = 'x'; $s.PageSetup.PrintTitleRows = '$1:$1' }
}
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $lines = @("build $($excel.Version).$($excel.Build)")
  $book = $excel.Workbooks.Add()
  $font = $book.Styles.Item('Normal').Font; $font.Name = 'Arial'; $font.Size = 10
  function Add-Sheet($name) {
    $s = $book.Worksheets.Add([Type]::Missing, $book.Worksheets.Item($book.Worksheets.Count)); $s.Name = $name
    $s.PageSetup.PrintHeadings = $true; $s.PageSetup.CenterHeader = '[&A]'; $s
  }
  foreach ($name in $cases.Keys) {
    $sheet = Add-Sheet $name
    try { & $cases[$name] $sheet; $lines += "$name`t$($sheet.PageSetup.Pages.Count)" } catch { $lines += "$name`tfailed $($_.Exception.Message)" }
  }
  # One more letter per sheet over narrow columns shows when a column is reached.
  foreach ($count in 1..24) {
    $sheet = Add-Sheet "n$count"
    $sheet.Columns.Item('A:Z').ColumnWidth = 1
    $sheet.Range('A1').Value2 = 'n' * $count
    $lines += "n$count`t$($sheet.Range('A1').Width)"
  }
  $book.Worksheets.Item(1).Delete()
  $book.ExportAsFixedFormat(0, (Join-Path $Folder 'overflow.pdf')); $book.SaveAs((Join-Path $Folder 'overflow.xlsx'), 51)
  $book.Close($false)
  [IO.File]::WriteAllLines((Join-Path $Folder 'overflow.tsv'), $lines)
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
