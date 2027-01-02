# Pivot tables with styles that the workbook defines itself, and what Excel shows in each of their cells. Run through .tools/office.py.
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
  $data = $book.Worksheets.Item(1); $data.Name = 'Data'; $column = 0
  foreach ($name in 'Region', 'City', 'Year', 'Half', 'Sales') { $column++; $data.Cells.Item(1, $column).Formula = $name }
  $row = 1; foreach ($region in 'North', 'South', 'West') { foreach ($city in 'A', 'B', 'C') { foreach ($year in 'Y1', 'Y2', 'Y3') { foreach ($half in 'H1', 'H2') {
    $row++; $data.Cells.Item($row, 1).Formula = $region; $data.Cells.Item($row, 2).Formula = "$region $city"; $data.Cells.Item($row, 3).Formula = $year; $data.Cells.Item($row, 4).Formula = $half; $data.Cells.Item($row, 5).Value2 = [double]($row * 7 % 23 + 1)
  } } } }
  $one = $book.TableStyles.Add('Pivot fills'); $one.ShowAsAvailablePivotTableStyle = $true
  Set-Part $one 1 $blue 'bold 16777215' @(); Set-Part $one 2 $yellow 'both' @(, @(8, -4119, 4, $blue)); Set-Part $one 3 '8:0.6' 'italic' @(); Set-Part $one 5 '5:0.8' '' @() 2; Set-Part $one 6 '6:0.6' '' @() 1
  Set-Part $one 16 $gray 'bold' @(, @(9, 1, 2, $red)); Set-Part $one 13 $green '16777215' @(); Set-Part $one 23 '9:0.4' 'under' @(); Set-Part $one 20 $red 'strike' @(); Set-Part $one 9 $gray '' @()
  $two = $book.TableStyles.Add('Pivot lines'); $two.ShowAsAvailablePivotTableStyle = $true
  Set-Part $two 0 $null '' @(@(7, 1, 2, $red), @(8, 1, -4138, $red), @(9, 1, -4138, $red), @(10, 1, 2, $red), @(12, 1, 2, $gray)); Set-Part $two 1 $null 'bold' @(, @(9, 1, -4138, $green)); Set-Part $two 7 $yellow '' @(, @(7, 1, 2, $blue)) 2; Set-Part $two 8 $null '' @(, @(11, 1, 2, $green)) 2
  Set-Part $two 5 $null '' @(@(8, 1, 2, $blue), @(9, 1, 2, $blue)) 3; Set-Part $two 16 $null 'bold' @(, @(8, 1, 2, $green)); Set-Part $two 4 $gray 'bold' @(, @(7, 1, -4138, $blue))
  $lines = @("sheet`trow`tcolumn`tfill`tcolor`tbold`titalic`tunderline`tstrike`tleft`ttop`tright`tbottom"); $number = 0
  foreach ($style in 'Pivot fills', 'Pivot lines') { foreach ($form in 0, 1) { foreach ($stripes in $false, $true) {
    $number++; $sheet = $book.Worksheets.Add([Type]::Missing, $book.Worksheets.Item($book.Worksheets.Count)); $sheet.Name = "P$number"
    $pivot = $book.PivotCaches().Create(1, 'Data!R1C1:R55C5').CreatePivotTable("'P$number'!R3C2", "Pivot$number")
    foreach ($field in @('Region', 1, 1), @('City', 1, 2), @('Year', 2, 1), @('Half', 2, 2)) { $item = $pivot.PivotFields($field[0]); $item.Orientation = $field[1]; $item.Position = $field[2] }
    [void]$pivot.AddDataField($pivot.PivotFields('Sales'), 'Sum', -4157); $pivot.RowAxisLayout($form)
    $pivot.TableStyle2 = $style; $pivot.ShowTableStyleRowStripes = $stripes; $pivot.ShowTableStyleColumnStripes = $stripes
    $area = $pivot.TableRange2
    foreach ($row in ($area.Row - 1)..($area.Row + $area.Rows.Count)) { foreach ($column in 1..($area.Column + $area.Columns.Count)) {
      $shown = $sheet.Cells.Item($row, $column).DisplayFormat; $fill = if ($shown.Interior.Pattern -eq -4142) { '-' } else { '{0:x6}' -f [int]$shown.Interior.Color }
      $sides = foreach ($edge in 7, 8, 10, 9) { $line = $shown.Borders.Item($edge); if ($line.LineStyle -eq -4142) { '-' } else { '{0}:{1}:{2:x6}' -f $line.LineStyle, $line.Weight, [int]$line.Color } }
      $lines += "$number`t$row`t$column`t$fill`t$('{0:x6}' -f [int]$shown.Font.Color)`t$([int]$shown.Font.Bold)`t$([int]$shown.Font.Italic)`t$($shown.Font.Underline)`t$([int]$shown.Font.Strikethrough)`t$($sides -join "`t")"
    } }
  } } }
  $book.SaveAs((Join-Path $Folder 'own_pivots.xlsx'), 51); [IO.File]::WriteAllLines((Join-Path $Folder 'own_pivots.tsv'), $lines); $book.Close($false)
} finally { $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
