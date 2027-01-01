# Which cells Excel prints without a print area. One workbook per case, listed with pages and places. Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
$cases = [ordered]@{
  'value' = { param($s) $s.Range('D5').Value2 = 'x' }
  'fill' = { param($s) $s.Range('D5').Interior.Color = 255 }
  'border' = { param($s) $s.Range('D5').Borders.Item(9).LineStyle = 1 }
  'shape' = { param($s) [void]$s.Shapes.AddShape(1, 200, 100, 50, 40) }
  'hidden' = { param($s) $s.Range('C3').Value2 = 'x'; $s.Columns.Item(1).Hidden = $true; $s.Rows.Item(1).Hidden = $true }
  'table' = { param($s) $s.Range('A1').Value2 = 'a'; $s.Range('B1').Value2 = 'b'; [void]$s.ListObjects.Add(1, $s.Range('A1:B90'), $null, 1) }
  'format' = { param($s) $s.Range('A1').Value2 = 'x'; $s.Range('H90').NumberFormat = '0.00' }
  'font' = { param($s) $s.Range('A1').Value2 = 'x'; $s.Range('H90').Font.Bold = $true }
  'fillrow' = { param($s) $s.Range('A1').Value2 = 'x'; $s.Rows.Item(90).Interior.Color = 255 }
  'fillcolumn' = { param($s) $s.Range('A1').Value2 = 'x'; $s.Columns.Item(20).Interior.Color = 255 }
  'overflow' = { param($s) $s.Range('A1').Value2 = 'word ' * 60 }
  'rule' = { param($s) $s.Range('A1').Value2 = 'x'; $f = $s.Range('B2:B90').FormatConditions.Add(2, 0, '=TRUE'); $f.Interior.Color = 255 }
  'icons' = { param($s) $s.Range('A1').Value2 = 'x'; [void]$s.Range('B2:B90').FormatConditions.AddIconSetCondition() }
  'empty text' = { param($s) $s.Range('A1').Value2 = 'x'; $s.Range('B90').Formula = '=""' }
  'space' = { param($s) $s.Range('A1').Value2 = 'x'; $s.Range('B90').Value2 = ' ' }
  'note' = { param($s) $s.Range('A1').Value2 = 'x'; [void]$s.Range('B90').AddComment('note') }
  'merge' = { param($s) $s.Range('A1').Value2 = 'x'; $s.Range('B88:C90').Merge() }
  'validation' = { param($s) $s.Range('A1').Value2 = 'x'; [void]$s.Range('B90').Validation.Add(1, 1, 1, 1, 9) }
  'height' = { param($s) $s.Range('A1').Value2 = 'x'; $s.Rows.Item(90).RowHeight = 40 }
}
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $lines = @("build $($excel.Version).$($excel.Build)")
  foreach ($name in $cases.Keys) {
    $book = $excel.Workbooks.Add(); $sheet = $book.Worksheets.Item(1)
    try {
      & $cases[$name] $sheet
      $sheet.PageSetup.PrintHeadings = $true
      $file = Join-Path $Folder "$($name -replace ' ', '-')"
      $book.ExportAsFixedFormat(0, "$file.pdf"); $book.SaveAs("$file.xlsx", 51)
      $lines += "$name`t$($sheet.UsedRange.Address($false, $false))`t$($sheet.PageSetup.Pages.Count)"
    } catch { $lines += "$name`tfailed $($_.Exception.Message)" }
    $book.Close($false)
  }
  [IO.File]::WriteAllLines((Join-Path $Folder 'used.tsv'), $lines)
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
