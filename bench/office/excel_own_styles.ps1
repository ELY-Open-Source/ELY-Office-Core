# Tables with styles that the workbook defines itself, and what Excel shows in each of their cells. Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
function Set-Part($style, [int]$element, $fill, $font, $lines, [int]$band = 1) {
  $part = $style.TableStyleElements.Item($element)
  if ($null -ne $fill) { if ($fill -is [string]) { $theme, $tint = $fill -split ':'; $part.Interior.ThemeColor = [int]$theme; $part.Interior.TintAndShade = [double]$tint } else { $part.Interior.Color = [double]$fill } }
  foreach ($word in $font -split ' ') { switch -regex ($word) { '^bold$' { $part.Font.FontStyle = 'Bold' } '^italic$' { $part.Font.FontStyle = 'Italic' } '^both$' { $part.Font.FontStyle = 'Bold Italic' } '^strike$' { $part.Font.Strikethrough = $true } '^under$' { $part.Font.Underline = 2 } '^\d+$' { $part.Font.Color = [double]$word } } }
  # Edges by the numbers of Excel: 7 left, 8 top, 9 bottom, 10 right, 11 between columns, 12 between rows.
  foreach ($line in $lines) { $border = $part.Borders.Item([int]$line[0]); $border.LineStyle = [int]$line[1]; $border.Weight = [int]$line[2]; $border.Color = [double]$line[3] }
  if ($band -gt 1) { $part.StripeSize = $band }
}
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $book = $excel.Workbooks.Add(); $red, $blue, $green, $gray, $yellow = 255, 16711680, 32768, 12632256, 65535
  $one = $book.TableStyles.Add('Own lines')
  Set-Part $one 0 $null '' @(@(7, 1, 2, $red), @(8, 1, -4138, $red), @(9, 1, -4138, $red), @(10, 1, 2, $red), @(11, 1, 2, $gray), @(12, 1, 2, $gray))
  Set-Part $one 1 $blue "bold 16777215" @(, @(9, -4119, 4, $green)); Set-Part $one 2 $yellow 'both' @(, @(8, -4119, 4, $blue))
  Set-Part $one 3 $null 'bold' @(, @(10, 1, -4138, $blue)); Set-Part $one 4 $gray 'italic' @(, @(7, 1, -4138, $green))
  $two = $book.TableStyles.Add('Own bands')
  Set-Part $two 0 $null '' @(, @(9, 1, 2, $blue)); Set-Part $two 5 '5:0.8' '' @(@(8, 1, 2, $red), @(9, 1, 2, $red)) 2; Set-Part $two 6 '6:0.6' 'italic' @(, @(12, 1, 2, $green)) 3
  Set-Part $two 7 $null 'under' @(@(7, 1, 2, $blue), @(11, 1, 2, $gray)) 2; Set-Part $two 8 $yellow 'strike' @() 1
  $three = $book.TableStyles.Add('Own corners')
  Set-Part $three 1 $gray 'bold' @(, @(9, 1, 2, $blue)); Set-Part $three 2 $gray 'bold' @(, @(8, 1, 2, $blue)); Set-Part $three 9 $red '16777215' @(, @(10, 1, -4138, $green)); Set-Part $three 10 $green 'italic' @()
  Set-Part $three 11 $yellow '' @(, @(7, 1, 4, $red)); Set-Part $three 12 $blue 'under 16777215' @(); Set-Part $three 3 '8:0.4' '' @(); Set-Part $three 4 '9:0.4' '' @()
  $lines = @("sheet`trow`tcolumn`tfill`tcolor`tbold`titalic`tunderline`tstrike`tleft`ttop`tright`tbottom")
  $number = 0
  foreach ($style in 'Own lines', 'Own bands', 'Own corners') { foreach ($options in 'header rows', 'header total first last rows', 'header total first last columns', 'total rows columns first') {
    $number++; $sheet = if ($number -eq 1) { $book.Worksheets.Item(1) } else { $book.Worksheets.Add([Type]::Missing, $book.Worksheets.Item($book.Worksheets.Count)) }
    foreach ($row in 2..12) { foreach ($column in 2..8) { if ($row -eq 2) { $sheet.Cells.Item($row, $column).Formula = "C$column" } else { $sheet.Cells.Item($row, $column).Value2 = [double]($row * $column) } } }
    $table = $sheet.ListObjects.Add(1, $sheet.Range('B2:H12'), $null, 1); $table.TableStyle = $style
    $table.ShowTotals = $options -match 'total'; $table.ShowTableStyleFirstColumn = $options -match 'first'; $table.ShowTableStyleLastColumn = $options -match 'last'
    $table.ShowTableStyleRowStripes = $options -match 'rows'; $table.ShowTableStyleColumnStripes = $options -match 'columns'; $table.ShowHeaders = $options -match 'header'
    foreach ($row in 1..14) { foreach ($column in 1..9) {
      $shown = $sheet.Cells.Item($row, $column).DisplayFormat; $fill = if ($shown.Interior.Pattern -eq -4142) { '-' } else { '{0:x6}' -f [int]$shown.Interior.Color }
      $sides = foreach ($edge in 7, 8, 10, 9) { $line = $shown.Borders.Item($edge); if ($line.LineStyle -eq -4142) { '-' } else { '{0}:{1}:{2:x6}' -f $line.LineStyle, $line.Weight, [int]$line.Color } }
      $lines += "$number`t$row`t$column`t$fill`t$('{0:x6}' -f [int]$shown.Font.Color)`t$([int]$shown.Font.Bold)`t$([int]$shown.Font.Italic)`t$($shown.Font.Underline)`t$([int]$shown.Font.Strikethrough)`t$($sides -join "`t")"
    } }
  } }
  $book.SaveAs((Join-Path $Folder 'own_styles.xlsx'), 51); [IO.File]::WriteAllLines((Join-Path $Folder 'own_styles.tsv'), $lines)
  $book.ExportAsFixedFormat(0, (Join-Path $Folder 'own_styles.pdf')); $book.Close($false)
} finally { $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
