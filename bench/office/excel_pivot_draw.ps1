# Create pivot tables in every layout under several built-in styles and list the shown format of every cell.
# DisplayFormat holds what Excel draws, with the pivot style resolved. Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
function Show($Value) { if ($null -eq $Value -or $Value -is [DBNull]) { '-' } else { [string]::Format([cultureinfo]::InvariantCulture, '{0}', $Value) } }
function Rgb($Value) { if ($null -eq $Value -or $Value -is [DBNull]) { '-' } else { $v = [int]$Value; '{0:X2}{1:X2}{2:X2}' -f ($v -band 255), (($v -shr 8) -band 255), (($v -shr 16) -band 255) } }
# Name, style, layout (0 compact, 1 tabular, 2 outline), row fields, column fields, page fields, values, row stripes, column stripes,
# row headers, column headers, subtotals at the top, blank rows, grand totals.
$cases = @(
  @('compact', 'PivotStyleLight16', 0, 2, 0, 0, 1, 0, 0, 1, 1, 1, 0, 1), @('outline', 'PivotStyleLight16', 2, 2, 0, 0, 1, 0, 0, 1, 1, 1, 0, 1), @('tabular', 'PivotStyleLight16', 1, 2, 0, 0, 1, 0, 0, 1, 1, 0, 0, 1),
  @('single', 'PivotStyleLight16', 0, 1, 0, 0, 1, 0, 0, 1, 1, 1, 0, 1), @('columns', 'PivotStyleLight16', 0, 1, 1, 0, 1, 0, 0, 1, 1, 1, 0, 1), @('columns2', 'PivotStyleLight16', 0, 1, 2, 0, 1, 0, 0, 1, 1, 1, 0, 1),
  @('page', 'PivotStyleLight16', 0, 1, 0, 1, 1, 0, 0, 1, 1, 1, 0, 1), @('values', 'PivotStyleLight16', 0, 2, 0, 0, 2, 0, 0, 1, 1, 1, 0, 1), @('values-columns', 'PivotStyleLight16', 0, 1, 1, 0, 2, 0, 0, 1, 1, 1, 0, 1),
  @('stripes', 'PivotStyleLight16', 0, 2, 1, 0, 1, 1, 0, 1, 1, 1, 0, 1), @('stripes-columns', 'PivotStyleLight16', 0, 2, 1, 0, 1, 0, 1, 1, 1, 1, 0, 1), @('stripes-both', 'PivotStyleMedium4', 1, 2, 1, 0, 1, 1, 1, 1, 1, 0, 0, 1),
  @('no-row-headers', 'PivotStyleLight16', 0, 2, 1, 0, 1, 0, 0, 0, 1, 1, 0, 1), @('no-column-headers', 'PivotStyleLight16', 0, 2, 1, 0, 1, 0, 0, 1, 0, 1, 0, 1), @('below', 'PivotStyleLight16', 0, 2, 0, 0, 1, 0, 0, 1, 1, 0, 0, 1),
  @('three', 'PivotStyleLight16', 0, 3, 0, 0, 1, 0, 0, 1, 1, 1, 0, 1), @('three-tabular', 'PivotStyleMedium4', 1, 3, 1, 1, 1, 0, 0, 1, 1, 0, 0, 1), @('blank', 'PivotStyleLight16', 2, 2, 0, 0, 1, 0, 0, 1, 1, 1, 1, 1),
  @('no-grand', 'PivotStyleLight16', 0, 2, 1, 0, 1, 0, 0, 1, 1, 1, 0, 0), @('light1', 'PivotStyleLight1', 0, 2, 1, 1, 1, 1, 0, 1, 1, 1, 0, 1), @('light8', 'PivotStyleLight8', 1, 2, 2, 1, 1, 0, 1, 1, 1, 0, 0, 1),
  @('light21', 'PivotStyleLight21', 2, 3, 1, 1, 1, 1, 1, 1, 1, 1, 0, 1), @('medium2', 'PivotStyleMedium2', 0, 3, 2, 1, 1, 0, 0, 1, 1, 1, 0, 1), @('medium4', 'PivotStyleMedium4', 0, 2, 2, 1, 1, 0, 0, 1, 1, 1, 0, 1),
  @('medium9', 'PivotStyleMedium9', 2, 2, 2, 1, 2, 0, 0, 1, 1, 1, 0, 1), @('medium16', 'PivotStyleMedium16', 1, 3, 2, 1, 1, 1, 0, 1, 1, 0, 0, 1), @('medium23', 'PivotStyleMedium23', 0, 2, 1, 1, 1, 1, 1, 1, 1, 1, 0, 1),
  @('dark2', 'PivotStyleDark2', 0, 2, 2, 1, 1, 1, 0, 1, 1, 1, 0, 1), @('dark7', 'PivotStyleDark7', 1, 2, 2, 1, 1, 1, 1, 1, 1, 0, 0, 1), @('dark16', 'PivotStyleDark16', 0, 3, 1, 1, 1, 0, 0, 1, 1, 1, 0, 1))
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false; $excel.ScreenUpdating = $false
  $to = [IO.StreamWriter]::new((Join-Path $Folder 'pivots.tsv'), $false, [Text.UTF8Encoding]::new($false)); $to.NewLine = "`n"
  try {
    $to.WriteLine("build $($excel.Version).$($excel.Build)")
    $book = $excel.Workbooks.Add(); $data = $book.Worksheets.Item(1); $data.Name = 'Data'
    $values = [object[,]]::new(49, 7)
    $head = 'Region', 'Product', 'Size', 'Year', 'Half', 'Amount', 'Count'
    for ($c = 0; $c -lt 7; $c++) { $values[0, $c] = $head[$c] }
    for ($r = 1; $r -le 48; $r++) {
      $values[$r, 0] = ('East', 'West')[$r % 2]; $values[$r, 1] = ('Apple', 'Pear', 'Plum')[$r % 3]; $values[$r, 2] = ('Big', 'Small')[[math]::Floor($r / 6) % 2]
      $values[$r, 3] = ('Y1', 'Y2')[[math]::Floor($r / 12) % 2]; $values[$r, 4] = ('H1', 'H2')[[math]::Floor($r / 24) % 2]; $values[$r, 5] = $r * 7 % 50 + 1; $values[$r, 6] = $r % 5 + 1
    }
    $data.Range('A1:G49').Value2 = $values
    $cache = $book.PivotCaches().Create(1, 'Data!R1C1:R49C7')
    foreach ($case in $cases) {
      $name, $style, $layout, $rows, $columns, $pages, $measures, $stripes, $bars, $rowHeads, $columnHeads, $top, $blank, $grand = $case
      $sheet = $book.Worksheets.Add([Type]::Missing, $book.Worksheets.Item($book.Worksheets.Count)); $sheet.Name = $name
      try {
        $pivot = $cache.CreatePivotTable("'$name'!R5C2", "P$($book.Worksheets.Count)")
        $pivot.ManualUpdate = $true
        $pivot.RowAxisLayout($layout)
        for ($i = 0; $i -lt $rows; $i++) { $field = $pivot.PivotFields($head[$i]); $field.Orientation = 1; $field.Position = $i + 1 }
        for ($i = 0; $i -lt $columns; $i++) { $field = $pivot.PivotFields($head[3 + $i]); $field.Orientation = 2; $field.Position = $i + 1 }
        if ($pages) { $pivot.PivotFields($(if ($rows -lt 3) { 'Size' } elseif ($columns -lt 2) { 'Half' } else { 'Count' })).Orientation = 3 }
        [void]$pivot.AddDataField($pivot.PivotFields('Amount'), 'Sum', -4157)
        if ($measures -gt 1) { [void]$pivot.AddDataField($pivot.PivotFields('Amount'), 'Mean', -4106) }
        $pivot.RowAxisLayout($layout); $pivot.SubtotalLocation($(if ($top) { 1 } else { 2 }))
        $pivot.ColumnGrand = [bool]$grand; $pivot.RowGrand = [bool]$grand
        if ($blank) { $pivot.PivotFields('Region').LayoutBlankLine = $true }
        $pivot.TableStyle2 = $style
        $pivot.ShowTableStyleRowStripes = [bool]$stripes; $pivot.ShowTableStyleColumnStripes = [bool]$bars
        $pivot.ShowTableStyleRowHeaders = [bool]$rowHeads; $pivot.ShowTableStyleColumnHeaders = [bool]$columnHeads
        $pivot.ManualUpdate = $false
        $whole = $pivot.TableRange2; $body = $pivot.TableRange1
        $to.WriteLine("$name`tarea`t$($whole.Address($false, $false))`t$($body.Address($false, $false))")
        $lastRow = $whole.Row + $whole.Rows.Count; $lastColumn = $whole.Column + $whole.Columns.Count
        for ($r = $whole.Row - 1; $r -le $lastRow; $r++) { for ($c = 1; $c -le $lastColumn; $c++) {
          $cell = $sheet.Cells.Item($r, $c); $shown = $cell.DisplayFormat
          $edges = foreach ($edge in 7, 8, 9, 10) { $line = $shown.Borders.Item($edge); if ($line.LineStyle -is [DBNull] -or $line.LineStyle -eq -4142) { '-' } else { "$($line.LineStyle):$($line.Weight):$(Rgb $line.Color)" } }
          $fill = if ($shown.Interior.Pattern -eq -4142) { '-' } else { Rgb $shown.Interior.Color }
          $to.WriteLine("$name`t$r`t$c`tfill=$fill`tfont=$(Show $shown.Font.Bold):$(Rgb $shown.Font.Color)`t$($edges -join ' ')`t$($cell.Text)")
        } }
      } catch { $to.WriteLine("$name`tfailed $($_.Exception.Message)") }
    }
    $book.SaveAs((Join-Path $Folder 'pivots.xlsx'), 51)
    $book.Close($false)
  } finally { $to.Dispose() }
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
