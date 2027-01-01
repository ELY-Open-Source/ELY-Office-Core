# Let Excel write one workbook per feature (L1), everyday workbooks (L2) and combined ones (L3).
# Run through .tools/office.py. Existing files are kept, so the same command goes on after a stop.
param([Parameter(Mandatory)][string]$Out, [string]$Only = '*', [int]$Seconds = 900, [string]$Font, [switch]$List)
# Office's own default font Aptos is not installed everywhere. -Font replaces it, so that both sides draw with the same file.
$ErrorActionPreference = 'Stop'
$clock = [Diagnostics.Stopwatch]::StartNew()
$made = [ordered]@{}
function Add-File([string]$Name, [scriptblock]$Build) { $made.Add($Name, $Build) }
# Rows are arrays. A string that starts with "=" is a formula.
function global:Set-Rows($Sheet, [string]$First, [object[]]$Rows) {
  $start = $Sheet.Range($First); $wide = ($Rows | ForEach-Object { @($_).Count } | Measure-Object -Maximum).Maximum
  $block = [object[,]]::new($Rows.Count, $wide)
  for ($r = 0; $r -lt $Rows.Count; $r++) { $row = @($Rows[$r]); for ($c = 0; $c -lt $row.Count; $c++) { $block[$r, $c] = $row[$c] } }
  $start.Resize($Rows.Count, $wide).Formula2 = $block
}
$quarters = @(@('季度', '华北', 'East', '华南'), @('一季度', 42, 31, 18), @('二季度', 55, 28, 27), @('Q3', 38, 44, 33), @('Q4', 61, 52, 40))
$sales = @(, @('Region', '产品', 'Date', 'Amount', 'Units')) + @(
  @('North', '钢笔', 45292, 120.5, 3), @('South', '墨水', 45323, 80, 5), @('North', '墨水', 45383, 15.25, 1), @('East', '钢笔', 45474, 240, 12),
  @('South', '钢笔', 45536, 9.75, 2), @('East', '墨水', 45658, 310, 7), @('North', '纸张', 45689, 66, 9), @('West', '钢笔', 45717, 128, 4),
  @('West', '纸张', 45778, 54.5, 8), @('East', '纸张', 45870, 91, 6), @('South', '纸张', 45931, 37.25, 5), @('North', '钢笔', 45992, 205, 10))
function global:Add-Chart($Book, $Data, [int]$Type, [string]$Title, [scriptblock]$More) {
  $sheet = $Book.Worksheets.Item(1); Set-Rows $sheet 'A1' $Data
  $last = $sheet.Cells.Item($Data.Count, @($Data[0]).Count)
  $shape = $sheet.Shapes.AddChart2(-1, $Type, 260, 15, 420, 260, $true)
  $chart = $shape.Chart; $chart.SetSourceData($sheet.Range($sheet.Range('A1'), $last))
  if ($Title) { $chart.HasTitle = $true; $chart.ChartTitle.Text = $Title }
  if ($More) { & $More $chart $sheet }
}

# Classic charts: every XlChartType that Excel offers.
$types = [ordered]@{
  'column-clustered' = 51; 'column-stacked' = 52; 'column-stacked100' = 53; 'column-3d-clustered' = 54; 'column-3d-stacked' = 55; 'column-3d-stacked100' = 56; 'column-3d' = -4100
  'bar-clustered' = 57; 'bar-stacked' = 58; 'bar-stacked100' = 59; 'bar-3d-clustered' = 60; 'bar-3d-stacked' = 61; 'bar-3d-stacked100' = 62
  'line' = 4; 'line-stacked' = 63; 'line-stacked100' = 64; 'line-markers' = 65; 'line-markers-stacked' = 66; 'line-markers-stacked100' = 67; 'line-3d' = -4101
  'pie' = 5; 'pie-3d' = -4102; 'pie-of-pie' = 68; 'pie-exploded' = 69; 'pie-3d-exploded' = 70; 'bar-of-pie' = 71; 'doughnut' = -4120; 'doughnut-exploded' = 80
  'area' = 1; 'area-stacked' = 76; 'area-stacked100' = 77; 'area-3d' = -4098; 'area-3d-stacked' = 78; 'area-3d-stacked100' = 79
  'radar' = -4151; 'radar-markers' = 81; 'radar-filled' = 82; 'surface' = 83; 'surface-wireframe' = 84; 'surface-top' = 85; 'surface-top-wireframe' = 86
  'cylinder-clustered' = 92; 'cylinder-bar-stacked' = 96; 'cone-clustered' = 99; 'cone-bar-stacked' = 103; 'pyramid-clustered' = 106; 'pyramid-bar-stacked' = 110
}
foreach ($kind in $types.GetEnumerator()) {
  $type = $kind.Value
  Add-File "L1/chart-$($kind.Key)" { param($book) Add-Chart $book $quarters $type '各地区销售 Sales' }.GetNewClosure()
}
$points = @(@('X', 'Y', 'Size'), @(1, 4.2, 10), @(2, 5.1, 25), @(3.5, 2.4, 14), @(5, 7.7, 40), @(6.5, 6.1, 8))
foreach ($kind in ([ordered]@{ 'scatter' = -4169; 'scatter-smooth' = 72; 'scatter-smooth-plain' = 73; 'scatter-lines' = 74; 'scatter-lines-plain' = 75 }).GetEnumerator()) {
  $type = $kind.Value; $pairs = @($points | ForEach-Object { , @($_[0], $_[1]) })
  Add-File "L1/chart-$($kind.Key)" { param($book) Add-Chart $book $pairs $type '散点 Points' }.GetNewClosure()
}
Add-File 'L1/chart-bubble' { param($book) Add-Chart $book $points 15 '气泡 Bubbles' }
Add-File 'L1/chart-bubble-3d' { param($book) Add-Chart $book $points 87 'Bubbles 3D' }
$days = @(@('日期', 'Volume', 'Open', 'High', 'Low', 'Close'), @(45292, 1200, 10, 12.5, 9.5, 11), @(45293, 1500, 11, 13, 10.5, 12.25),
  @(45294, 900, 12.25, 12.5, 10, 10.5), @(45295, 2100, 10.5, 14, 10.25, 13.5), @(45296, 1700, 13.5, 13.75, 12, 12.75))
foreach ($kind in @(@('hlc', 88, @(0, 3, 4, 5)), @('ohlc', 89, @(0, 2, 3, 4, 5)), @('vhlc', 90, @(0, 1, 3, 4, 5)), @('vohlc', 91, @(0, 1, 2, 3, 4, 5)))) {
  $type = $kind[1]; $take = $kind[2]; $rows = @($days | ForEach-Object { $row = $_; , @($take | ForEach-Object { $row[$_] }) })
  Add-File "L1/chart-stock-$($kind[0])" { param($book) $sheet = $book.Worksheets.Item(1); Set-Rows $sheet 'A1' $rows; $sheet.Range('A2:A6').NumberFormat = 'yyyy-mm-dd'
    $area = $sheet.Range($sheet.Range('A1'), $sheet.Cells.Item(6, $take.Count)); [void]$area.Select(); [void]$sheet.Shapes.AddChart2(-1, $type, 260, 15, 420, 260, $true) }.GetNewClosure()
}

# Charts of the newer kind. A map would send its place names to a server, so it is left out.
$steps = @(@('项目', 'Amount'), @('期初 Start', 100), @('收入', 45), @('Cost', -30), @('税费', -12), @('Refund', 8))
$tree = @(@('大类', 'Branch', 'Leaf', 'Value'), @('水果', 'Apple', '红富士', 30), @('水果', 'Apple', 'Gala', 18), @('水果', '梨', '雪梨', 12), @('Vegetable', 'Root', '萝卜', 22), @('Vegetable', 'Leaf', '菠菜', 9))
$marks = @(, @('班级', 'Score')) + @(61, 72, 75, 78, 80, 81, 84, 85, 88, 90, 93, 97, 55, 66, 70, 74, 79, 99 | ForEach-Object { $n = $_; , @($(if ($n % 2) { '一班' } else { 'Class 2' }), $n) })
foreach ($kind in @(@('waterfall', 119, $steps), @('treemap', 117, $tree), @('sunburst', 120, $tree), @('histogram', 118, $marks), @('pareto', 122, $steps), @('boxwhisker', 121, $marks), @('funnel', 123, $steps))) {
  $type = $kind[1]; $rows = $kind[2]
  Add-File "L1/chartx-$($kind[0])" {
    param($book) $sheet = $book.Worksheets.Item(1); Set-Rows $sheet 'A1' $rows
    [void]$sheet.Activate(); [void]$sheet.Range($sheet.Range('A1'), $sheet.Cells.Item($rows.Count, @($rows[0]).Count)).Select()
    [void]$sheet.Shapes.AddChart2(-1, $type, 260, 15, 420, 260, $true)
  }.GetNewClosure()
}

# Parts of a chart.
$parts = [ordered]@{
  'errorbars' = { param($c) foreach ($i in 1..3) { [void]$c.SeriesCollection($i).ErrorBar(1, 1, @(1, 2, -4155)[$i - 1], 10) } }
  'updownbars' = { param($c) $c.ChartType = 65; $c.ChartGroups(1).HasUpDownBars = $true }
  'highlow-lines' = { param($c) $c.ChartType = 4; $c.ChartGroups(1).HasHiLoLines = $true }
  'drop-lines' = { param($c) $c.ChartType = 4; $c.ChartGroups(1).HasDropLines = $true }
  'series-lines' = { param($c) $c.ChartType = 52; $c.ChartGroups(1).HasSeriesLines = $true }
  'data-table' = { param($c) $c.HasDataTable = $true; $c.DataTable.ShowLegendKey = $true }
  'labels' = { param($c) foreach ($i in 1..3) { $s = $c.SeriesCollection($i); $s.HasDataLabels = $true; $s.DataLabels().ShowCategoryName = $i -eq 2; $s.DataLabels().Position = @(2, 3, -4108)[$i - 1]; $s.DataLabels().NumberFormat = '0.0' } }
  'log-axis' = { param($c) $a = $c.Axes(2); $a.ScaleType = -4133; $a.MinimumScale = 1; $a.MaximumScale = 1000; $a.HasMinorGridlines = $true }
  'axis-settings' = { param($c) $a = $c.Axes(2); $a.MinimumScale = 10; $a.MaximumScale = 70; $a.MajorUnit = 15; $a.TickLabels.NumberFormat = '0"万"'; $a.HasTitle = $true; $a.AxisTitle.Text = '金额 Amount'; $c.Axes(1).ReversePlotOrder = $true; $c.Axes(1).TickLabels.Orientation = 45 }
  'combo-secondary' = { param($c) $c.SeriesCollection(3).ChartType = 65; $c.SeriesCollection(3).AxisGroup = 2; $c.SeriesCollection(2).ChartType = 1 }
  'gaps-overlap' = { param($c) $c.ChartGroups(1).GapWidth = 40; $c.ChartGroups(1).Overlap = 60 }
  'legend-top' = { param($c) $c.HasLegend = $true; $c.Legend.Position = -4160; $c.Legend.Font.Size = 12; $c.Legend.Font.Bold = $true }
  'formats' = { param($c) $s = $c.SeriesCollection(1); $s.Format.Fill.ForeColor.RGB = 0x3366CC; $s.Format.Line.ForeColor.RGB = 0; $s.Format.Line.Weight = 2; $c.SeriesCollection(2).Format.Fill.TwoColorGradient(1, 1); $c.ChartArea.Format.Fill.ForeColor.RGB = 0xE6F2FF; $c.PlotArea.Format.Fill.ForeColor.RGB = 0xFFFFFF; $c.SeriesCollection(3).Points(2).Format.Fill.ForeColor.RGB = 0x0000FF }
  'style-201-dark' = { param($c) $c.ChartStyle = 209 }
}
foreach ($part in $parts.GetEnumerator()) { $more = $part.Value; Add-File "L1/chartpart-$($part.Key)" { param($book) Add-Chart $book $quarters 51 '图表部件 Parts' $more }.GetNewClosure() }
foreach ($kind in @(@('linear', -4132), @('exponential', 5), @('logarithmic', -4133), @('power', 4), @('polynomial', 3), @('moving-average', 6))) {
  $type = $kind[1]; $pairs = @($points | ForEach-Object { , @($_[0], $_[1]) })
  Add-File "L1/chartpart-trend-$($kind[0])" {
    param($book) Add-Chart $book $pairs -4169 '趋势 Trend' { param($c) $t = $c.SeriesCollection(1).Trendlines().Add($type)
      if ($type -eq 3) { $t.Order = 3 } elseif ($type -eq 6) { $t.Period = 2 } else { $t.DisplayEquation = $true; $t.DisplayRSquared = $true } }
  }.GetNewClosure()
}

# Conditional formats.
function global:Add-Rules($Book, [scriptblock]$Rules) {
  $sheet = $Book.Worksheets.Item(1)
  Set-Rows $sheet 'A1' @(@('数值', 'Mixed', 'Date'), @(1, '苹果 apple', '=TODAY()'), @(5, 'banana', '=TODAY()-1'), @(-3, '', '=TODAY()+1'), @(8, '=1/0', '=TODAY()-7'), @(5, '香蕉', '=TODAY()+7'),
    @(12, 'Apple pie', '=TODAY()-30'), @(0, '=NA()', '=TODAY()+30'), @(-7, '梨', '=TODAY()-400'), @(20, 'banana', '=TODAY()-3'), @(9.5, 'x', '=TODAY()+3'))
  $sheet.Range('C2:C11').NumberFormat = 'yyyy-mm-dd'; $sheet.Columns.Item(3).ColumnWidth = 12
  & $Rules $sheet
}
function global:Set-Look($Rule) { $Rule.Interior.Color = 0xCEC7FF; $Rule.Font.Color = 0x06009C; $Rule.Font.Bold = $true }
$operators = 'between', 'notbetween', 'equal', 'notequal', 'greater', 'less', 'greaterequal', 'lessequal'
for ($i = 0; $i -lt 8; $i++) {
  $op = $i + 1
  Add-File "L1/cond-cell-$($operators[$i])" { param($book) Add-Rules $book { param($s) Set-Look ($(if ($op -le 2) { $s.Range('A2:A11').FormatConditions.Add(1, $op, '=0', '=9') } else { $s.Range('A2:A11').FormatConditions.Add(1, $op, '=5') })) } }.GetNewClosure()
}
Add-File 'L1/cond-expression' { param($book) Add-Rules $book { param($s) [void]$s.Range('A2').Select(); Set-Look $s.Range('A2:B11').FormatConditions.Add(2, 0, '=$A2>AVERAGE($A$2:$A$11)') } }
foreach ($kind in @(@('contains', 0), @('notcontains', 1), @('begins', 2), @('ends', 3))) {
  $op = $kind[1]; Add-File "L1/cond-text-$($kind[0])" { param($book) Add-Rules $book { param($s) Set-Look $s.Range('B2:B11').FormatConditions.Add(9, [Type]::Missing, [Type]::Missing, [Type]::Missing, 'a', $op) } }.GetNewClosure()
}
$periods = 'today', 'yesterday', 'last7days', 'thisweek', 'lastweek', 'lastmonth', 'tomorrow', 'nextweek', 'nextmonth', 'thismonth'
for ($i = 0; $i -lt 10; $i++) {
  $when = $i; Add-File "L1/cond-date-$($periods[$i])" { param($book) Add-Rules $book { param($s) $m = [Type]::Missing; Set-Look $s.Range('C2:C11').FormatConditions.Add(11, $m, $m, $m, $m, $m, $when) } }.GetNewClosure()
}
foreach ($kind in @(@('blanks', 10), @('noblanks', 13), @('errors', 16), @('noerrors', 17))) {
  $type = $kind[1]; Add-File "L1/cond-$($kind[0])" { param($book) Add-Rules $book { param($s) Set-Look $s.Range('B2:B11').FormatConditions.Add($type) } }.GetNewClosure()
}
foreach ($kind in @(@('top', 1, 3, $false), @('bottom', 0, 3, $false), @('top-percent', 1, 20, $true), @('bottom-percent', 0, 20, $true))) {
  $side, $rank, $share = $kind[1..3]; Add-File "L1/cond-$($kind[0])" { param($book) Add-Rules $book { param($s) $r = $s.Range('A2:A11').FormatConditions.AddTop10(); $r.TopBottom = $side; $r.Rank = $rank; $r.Percent = $share; Set-Look $r } }.GetNewClosure()
}
$averages = 'above', 'below', 'equal-above', 'equal-below', 'above-deviation', 'below-deviation'
for ($i = 0; $i -lt 6; $i++) {
  $side = $i; Add-File "L1/cond-average-$($averages[$i])" { param($book) Add-Rules $book { param($s) $r = $s.Range('A2:A11').FormatConditions.AddAboveAverage(); $r.AboveBelow = $side; if ($side -ge 4) { $r.NumStdDev = 1 }; Set-Look $r } }.GetNewClosure()
}
foreach ($kind in @(@('unique', 0), @('duplicate', 1))) { $which = $kind[1]; Add-File "L1/cond-$($kind[0])" { param($book) Add-Rules $book { param($s) $r = $s.Range('A2:B11').FormatConditions.AddUniqueValues(); $r.DupeUnique = $which; Set-Look $r } }.GetNewClosure() }
Add-File 'L1/cond-scale-2' { param($book) Add-Rules $book { param($s) [void]$s.Range('A2:A11').FormatConditions.AddColorScale(2) } }
Add-File 'L1/cond-scale-3' { param($book) Add-Rules $book { param($s) $r = $s.Range('A2:A11').FormatConditions.AddColorScale(3); $r.ColorScaleCriteria.Item(2).Type = 0; $r.ColorScaleCriteria.Item(2).Value = 6 } }
Add-File 'L1/cond-bar-gradient' { param($book) Add-Rules $book { param($s) [void]$s.Range('A2:A11').FormatConditions.AddDatabar() } }
Add-File 'L1/cond-bar-solid' { param($book) Add-Rules $book { param($s) $r = $s.Range('A2:A11').FormatConditions.AddDatabar(); $r.BarFillType = 0; $r.BarColor.Color = 0x50B000; $r.NegativeBarFormat.ColorType = 0; $r.NegativeBarFormat.Color.Color = 0x0000C0; $r.AxisPosition = 1; $r.BarBorder.Type = 1 } }
Add-File 'L1/cond-bar-only-right' { param($book) Add-Rules $book { param($s) $r = $s.Range('A2:A11').FormatConditions.AddDatabar(); $r.ShowValue = $false; $r.Direction = -5004; [void]$r.MinPoint.Modify(0, -10); [void]$r.MaxPoint.Modify(0, 25) } }
$icons = '3arrows', '3arrows-gray', '3flags', '3trafficlights1', '3trafficlights2', '3signs', '3symbols', '3symbols2', '4arrows', '4arrows-gray', '4redtoblack', '4ratings', '4trafficlights', '5arrows', '5arrows-gray', '5ratings', '5quarters', '3stars', '3triangles', '5boxes'
for ($i = 0; $i -lt 20; $i++) {
  $set = $i + 1; Add-File "L1/cond-icons-$($icons[$i])" { param($book) Add-Rules $book { param($s) $r = $s.Range('A2:A11').FormatConditions.AddIconSetCondition(); $r.IconSet = $book.IconSets($set) } }.GetNewClosure()
}
Add-File 'L1/cond-icons-reversed' { param($book) Add-Rules $book { param($s) $r = $s.Range('A2:A11').FormatConditions.AddIconSetCondition(); $r.IconSet = $book.IconSets(1); $r.ReverseOrder = $true; $r.ShowIconOnly = $true; $r.IconCriteria.Item(2).Type = 0; $r.IconCriteria.Item(2).Value = 2; $r.IconCriteria.Item(2).Operator = 5 } }
Add-File 'L1/cond-priority-stop' { param($book) Add-Rules $book { param($s) $r = $s.Range('A2:A11').FormatConditions; $a = $r.Add(1, 5, '=4'); Set-Look $a; $b = $r.Add(1, 5, '=8'); $b.Interior.Color = 0x00FF00; $b.SetFirstPriority(); $b.StopIfTrue = $true; $a.StopIfTrue = $false } }

# Pivot tables and what hangs on them.
function global:New-Pivot($Book, [scriptblock]$Fields) {
  $sheet = $Book.Worksheets.Item(1); $sheet.Name = '数据'; Set-Rows $sheet 'A1' $sales; $sheet.Range('C2:C13').NumberFormat = 'yyyy-mm-dd'
  $target = $Book.Worksheets.Add([Type]::Missing, $sheet); $target.Name = 'Pivot'
  $cache = $Book.PivotCaches().Create(1, '数据!R1C1:R13C5'); $pivot = $cache.CreatePivotTable($target.Range('B4'), '透视表1')
  $pivot.PivotFields('Region').Orientation = 1; $pivot.PivotFields('产品').Orientation = 1
  [void]$pivot.AddDataField($pivot.PivotFields('Amount'), 'Sum 金额', -4157)
  if ($Fields) { & $Fields $pivot $target }
}
$pivots = [ordered]@{
  'compact' = { param($p) $p.RowAxisLayout(0) }; 'outline' = { param($p) $p.RowAxisLayout(2) }; 'tabular' = { param($p) $p.RowAxisLayout(1) }
  'repeat-labels' = { param($p) $p.RowAxisLayout(1); $p.RepeatAllLabels(2) }; 'subtotals-off' = { param($p) $p.PivotFields('Region').Subtotals(1) = $true; $p.PivotFields('Region').Subtotals(1) = $false }
  'subtotals-below' = { param($p) $p.RowAxisLayout(2); $p.SubtotalLocation(2) }; 'grand-off' = { param($p) $p.RowGrand = $false; $p.ColumnGrand = $false }
  'columns' = { param($p) $p.PivotFields('产品').Orientation = 2 }; 'page-filter' = { param($p) $f = $p.PivotFields('产品'); $f.Orientation = 3; $f.CurrentPage = '钢笔' }
  'two-values' = { param($p) [void]$p.AddDataField($p.PivotFields('Units'), '平均 Units', -4106); $p.DataBodyRange.NumberFormat = '0.00' }
  'functions' = { param($p) $n = 0; foreach ($f in -4112, -4136, -4139, -4155, -4164, -4156, -4149, -4113) { $n++; [void]$p.AddDataField($p.PivotFields('Units'), "F$n", $f) } }
  'percent-of-total' = { param($p) $p.DataFields(1).Calculation = 8 }; 'running-total' = { param($p) $d = $p.DataFields(1); $d.Calculation = 5; $d.BaseField = 'Region' }
  'date-groups' = { param($p) $p.PivotFields('产品').Orientation = 0; $f = $p.PivotFields('Date'); $f.Orientation = 1; $f.Position = 1; [void]$f.DataRange.Cells.Item(1).Group($true, $true, 1, @($false, $false, $false, $false, $true, $true, $true)) }
  'number-groups' = { param($p) $p.PivotFields('产品').Orientation = 0; $f = $p.PivotFields('Units'); $f.Orientation = 1; $f.Position = 1; [void]$f.DataRange.Cells.Item(1).Group(0, 15, 5) }
  'calculated-field' = { param($p) [void]$p.CalculatedFields().Add('单价', '=Amount/Units'); [void]$p.AddDataField($p.PivotFields('单价'), 'Sum 单价', -4157) }
  'label-filter' = { param($p) [void]$p.PivotFields('Region').PivotFilters.Add2(17, [Type]::Missing, 'S') }; 'value-filter' = { param($p) [void]$p.PivotFields('Region').PivotFilters.Add2(1, $p.DataFields(1), 2) }
  'sorted' = { param($p) $p.PivotFields('Region').AutoSort(2, 'Sum 金额') }; 'collapsed' = { param($p) $p.PivotFields('Region').PivotItems('North').ShowDetail = $false }
  'style' = { param($p) $p.TableStyle2 = 'PivotStyleMedium9'; $p.ShowTableStyleRowStripes = $true }
}
foreach ($layout in $pivots.GetEnumerator()) { $fields = $layout.Value; Add-File "L1/pivot-$($layout.Key)" { param($book) New-Pivot $book $fields }.GetNewClosure() }
foreach ($kind in @(@('column', 51), @('pie', 5), @('line', 65), @('bar-stacked', 58))) {
  $type = $kind[1]; Add-File "L1/pivotchart-$($kind[0])" { param($book) New-Pivot $book { param($p, $t) $c = $t.Shapes.AddChart2(-1, $type, 300, 20, 400, 250).Chart; $c.SetSourceData($p.TableRange1) } }.GetNewClosure()
}
Add-File 'L1/slicer-pivot' { param($book) New-Pivot $book { param($p, $t) $c = $book.SlicerCaches.Add2($p, 'Region'); [void]$c.Slicers.Add($t, [Type]::Missing, 'Region 1', '地区', 20, 320, 150, 180) } }
Add-File 'L1/slicer-pivot-selected' { param($book) New-Pivot $book { param($p, $t) $c = $book.SlicerCaches.Add2($p, '产品'); $s = $c.Slicers.Add($t, [Type]::Missing, '产品 1', '产品', 20, 320, 220, 120); $s.NumberOfColumns = 2; $s.Style = 'SlicerStyleDark3'; $c.SlicerItems('墨水').Selected = $false } }
Add-File 'L1/timeline-pivot' { param($book) New-Pivot $book { param($p, $t) $c = $book.SlicerCaches.Add2($p, 'Date', [Type]::Missing, 2); [void]$c.Slicers.Add($t, [Type]::Missing, 'Date 1', '日期', 20, 320, 300, 130); [void]$c.TimelineState.SetFilterDateRange('2024-04-01', '2025-03-31') } }
function global:New-Table($Book) { $sheet = $Book.Worksheets.Item(1); Set-Rows $sheet 'A1' $sales; $sheet.Range('C2:C13').NumberFormat = 'yyyy-mm-dd'; $sheet.ListObjects.Add(1, $sheet.Range('A1:E13'), $null, 1) }
Add-File 'L1/slicer-table' { param($book) $t = New-Table $book; $c = $book.SlicerCaches.Add2($t, 'Region'); [void]$c.Slicers.Add($book.Worksheets.Item(1), [Type]::Missing, 'Region 2', 'Region 地区', 20, 340, 150, 180); $c.SlicerItems('West').Selected = $false }

# Form controls and check boxes in cells.
$controls = [ordered]@{ 'button' = 0; 'checkbox' = 1; 'dropdown' = 2; 'groupbox' = 4; 'label' = 5; 'listbox' = 6; 'option' = 7; 'scrollbar' = 8; 'spinner' = 9 }
foreach ($control in $controls.GetEnumerator()) {
  $type = $control.Value
  Add-File "L1/control-$($control.Key)" {
    param($book) $s = $book.Worksheets.Item(1); Set-Rows $s 'A1' @(@('选项', 3), @('One', '=B1*2'), @('两', ''), @('Three', ''))
    $c = $s.Shapes.AddFormControl($type, 180, 20, 110, $(if ($type -in 4, 6) { 80 } else { 24 }))
    if ($type -in 0, 1, 4, 5, 7) { $c.TextFrame.Characters().Text = '按钮 Text' }
    if ($type -in 2, 6) { $c.ControlFormat.ListFillRange = 'A2:A4' }
    if ($type -in 8, 9) { $c.ControlFormat.Min = 0; $c.ControlFormat.Max = 50; $c.ControlFormat.SmallChange = 2 }
    if ($type -in 1, 2, 6, 7, 8, 9) { $c.ControlFormat.LinkedCell = 'B1' }
  }.GetNewClosure()
}
Add-File 'L1/cell-checkbox' { param($book) $s = $book.Worksheets.Item(1); Set-Rows $s 'A1' @(@('任务', 'Done'), @('写作', $true), @('Review', $false), @('发送', $true)); [void]$s.Range('B2:B4').CellControl.SetCheckbox(); $s.Range('B6').Formula2 = '=COUNTIF(B2:B4,TRUE)' }

# Cells, sheets, tables and pages.
Add-File 'L1/number-formats' { param($book) $s = $book.Worksheets.Item(1); $n = 0
  foreach ($code in 'General', '0', '0.00', '#,##0', '#,##0.00', '$#,##0.00_);[Red]($#,##0.00)', '¥#,##0.00', '[$€-2] #,##0.00', '0%', '0.00%', '0.00E+00', '##0.0E+0', '# ?/?', '# ??/??', '# ?/8', 'm/d/yyyy', 'yyyy-mm-dd', 'd-mmm-yy', 'yyyy"年"m"月"d"日"', '[$-804]aaaa', '[$-409]dddd, mmmm d, yyyy', 'h:mm AM/PM', 'h:mm:ss', '[h]:mm:ss', 'mm:ss.0', 'm/d/yyyy h:mm',
    '@', '_(* #,##0.00_);_(* (#,##0.00);_(* "-"??_);_(@_)', '[>=100][Green]0.0;[<0][Red]-0.0;0', '0.0,"K"', '0.00,,"M"', '000-00-0000', '"共"0"件"', ';;;', '[DBNum1][$-804]G/通用格式', '[DBNum2][$-804]General', '?0.0?', '* 0', '\#0', '[Blue]0;[Magenta]-0;[Cyan]"零"') {
    $n++; $s.Cells.Item($n, 1).NumberFormat = '@'; $s.Cells.Item($n, 1).Value2 = $code; $c = 1
    foreach ($c in 2..6) { $cell = $s.Cells.Item($n, $c); try { $cell.NumberFormat = $code } catch { [void]$cell.AddComment('refused') } }
    Set-Rows $s "B$n" @(, @(1234.567, -0.4321, 0, 45678.78125, '文字'))
  }; [void]$s.Columns.Item('A:F').AutoFit() }
Add-File 'L1/fonts' { param($book) $s = $book.Worksheets.Item(1); $n = 0
  foreach ($font in 'Calibri', 'Arial', 'Times New Roman', 'Courier New', '宋体', '微软雅黑', '黑体', 'Segoe UI') { foreach ($size in 9, 11, 16) { $n++; $c = $s.Cells.Item($n, 1); $c.Value2 = "$font $size 中文 Text"; $c.Font.Name = $font; $c.Font.Size = $size; $c.Font.Bold = $n % 2 -eq 0; $c.Font.Italic = $n % 3 -eq 0; $c.Font.Underline = @(-4142, 2, -4119, 4, 5)[$n % 5]; $c.Font.Strikethrough = $n % 7 -eq 0; $c.Font.Color = 0x10101 * ($n * 7) } } }
Add-File 'L1/rich-text' { param($book) $s = $book.Worksheets.Item(1); $c = $s.Range('A1'); $c.Value2 = '加粗 red H2O x2 plain'; $c.Characters(1, 2).Font.Bold = $true; $c.Characters(4, 3).Font.Color = 255; $c.Characters(9, 1).Font.Subscript = $true; $c.Characters(13, 1).Font.Superscript = $true; $c.Characters(15, 5).Font.Size = 18 }
Add-File 'L1/fills' { param($book) $s = $book.Worksheets.Item(1); for ($i = 1; $i -le 18; $i++) { $s.Cells.Item($i, 1).Interior.Pattern = @(1, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, -4121, -4124, -4125, -4126, -4128, -4162, -4166)[$i - 1]; if ($i -gt 1) { $s.Cells.Item($i, 1).Interior.PatternColor = 0x0000FF }; $s.Cells.Item($i, 1).Interior.Color = 0xCCFFCC; $s.Cells.Item($i, 2).Interior.ThemeColor = ($i - 1) % 10 + 1; $s.Cells.Item($i, 2).Interior.TintAndShade = [double](($i - 9) / 12) }
  $g = $s.Range('D2:E5').Interior; $g.Pattern = 4000; $g.Gradient.Degree = 45 }
Add-File 'L1/borders' { param($book) $s = $book.Worksheets.Item(1); $n = 0; foreach ($line in @(1, 1), @(1, 2), @(1, -4138), @(1, 4), @(-4115, 2), @(-4115, -4138), @(4, 2), @(4, -4138), @(5, 2), @(5, -4138), @(-4118, 2), @(-4119, 4), @(13, -4138)) { $n++; $c = $s.Cells.Item($n * 2, 2); $c.Value2 = "边框 $n"; foreach ($side in 7, 8, 9, 10) { $b = $c.Borders.Item($side); $b.LineStyle = $line[0]; $b.Weight = $line[1]; $b.Color = 0x402000 * ($n % 4) } }
  $c = $s.Range('D2:F6'); foreach ($side in 5, 6, 11, 12) { $c.Borders.Item($side).LineStyle = 1 } }
Add-File 'L1/alignment' { param($book) $s = $book.Worksheets.Item(1); $s.Columns.Item('A:G').ColumnWidth = 14; $r = 0
  foreach ($v in -4160, -4108, -4107, -4130, -4117) { $r++; $s.Rows.Item($r).RowHeight = 48; $i = 0; foreach ($h in 1, -4131, -4108, -4152, 5, -4130, -4117) { $i++; $c = $s.Cells.Item($r, $i); $c.Value2 = '对齐 align words here'; $c.VerticalAlignment = $v; $c.HorizontalAlignment = $h; $c.WrapText = $i % 2 -eq 0 } }
  $s.Range('A7').Value2 = '缩进'; $s.Range('A7').HorizontalAlignment = -4131; $s.Range('A7').IndentLevel = 3; $s.Range('B7').Value2 = 'shrinks to fit the cell'; $s.Range('B7').ShrinkToFit = $true; $i = 2; foreach ($angle in 45, -45, 90, -4166) { $i++; $s.Cells.Item(7, $i).Value2 = '旋转 turn'; $s.Cells.Item(7, $i).Orientation = $angle } }
Add-File 'L1/merge-wrap-sizes' { param($book) $s = $book.Worksheets.Item(1); $s.Range('B2:D3').Merge(); $s.Range('B2').Value2 = '合并 merged title'; $s.Range('B2').HorizontalAlignment = -4108; $s.Range('A5:A8').Merge(); $s.Range('A5').Value2 = 'Tall 竖'; $s.Rows.Item(2).RowHeight = 33; $s.Columns.Item(3).ColumnWidth = 25; $s.Range('C5').Value2 = '自动换行 wraps because the text is longer than the column'; $s.Range('C5').WrapText = $true; $s.Range('E5').Value2 = "一行`ntwo`n三"; [void]$s.Rows.Item(5).AutoFit() }
Add-File 'L1/hide-group-freeze' { param($book) $s = $book.Worksheets.Item(1); Set-Rows $s 'A1' $sales; $s.Rows.Item('3:4').Hidden = $true; $s.Columns.Item(5).Hidden = $true; [void]$s.Rows.Item('6:8').Group(); [void]$s.Rows.Item('7:8').Group(); [void]$s.Columns.Item('B:C').Group(); [void]$s.Outline.ShowLevels(2); [void]$s.Range('B2').Select(); $book.Windows(1).FreezePanes = $true }
Add-File 'L1/split-zoom-view' { param($book) $s = $book.Worksheets.Item(1); Set-Rows $s 'A1' $sales; $w = $book.Windows(1); $w.SplitRow = 5; $w.SplitColumn = 2; $w.Zoom = 130; $w.DisplayGridlines = $false; $w.DisplayHeadings = $false; $s.Tab.Color = 0x00A5FF; $w.DisplayZeros = $false; $s.DisplayRightToLeft = $true }
Add-File 'L1/sheets-hidden' { param($book) foreach ($n in '二', 'Hidden 3', 'Deep') { $book.Worksheets.Add([Type]::Missing, $book.Worksheets.Item($book.Worksheets.Count)).Name = $n }; $book.Worksheets.Item(3).Visible = 0; $book.Worksheets.Item(4).Visible = 2; $book.Worksheets.Item(1).Range('A1').Formula2 = "='Hidden 3'!A1+二!B2"; $book.Worksheets.Item(3).Range('A1').Value2 = 5; [void]$book.Worksheets.Item(1).Activate() }
Add-File 'L1/names' { param($book) $s = $book.Worksheets.Item(1); Set-Rows $s 'A1' $quarters; [void]$book.Names.Add('税率', '=0.13'); [void]$book.Names.Add('Area', '=Sheet1!$B$2:$D$5'); [void]$s.Names.Add('Local', '=Sheet1!$B$2'); [void]$book.Names.Add('Moving', '=OFFSET(Sheet1!$A$1,1,1,2,2)'); [void]$book.Names.Add('Double', '=LAMBDA(x,x*2)'); $book.Names.Item('Moving').Visible = $false; Set-Rows $s 'F1' @(@('=SUM(Area)*税率', 1), @('=Double(Local)', 2), @('=SUM(Moving)', 3)) }
Add-File 'L1/table' { param($book) $t = New-Table $book; $t.Name = '销售'; [void]$t.ListColumns.Add(); $t.ListColumns.Item(6).Name = '合计'; $t.ListColumns.Item(6).DataBodyRange.Formula = '=[@Amount]*[@Units]'; $t.ShowTotals = $true; $t.ListColumns.Item(4).TotalsCalculation = 1; $t.ListColumns.Item(5).TotalsCalculation = 2; $t.ListColumns.Item(6).TotalsCalculation = 6; $t.TableStyle = 'TableStyleMedium4'; $t.ShowTableStyleFirstColumn = $true; $book.Worksheets.Item(1).Range('I1').Formula2 = '=SUM(销售[合计])' }
Add-File 'L1/autofilter' { param($book) $s = $book.Worksheets.Item(1); Set-Rows $s 'A1' $sales; [void]$s.Range('A1:E13').AutoFilter(1, @('North', 'East'), 7); [void]$s.Range('A1:E13').AutoFilter(4, '>50', 1, '<250') }
Add-File 'L1/autofilter-top' { param($book) $s = $book.Worksheets.Item(1); Set-Rows $s 'A1' $sales; [void]$s.Range('A1:E13').AutoFilter(4, '4', 3) }
Add-File 'L1/autofilter-color' { param($book) $s = $book.Worksheets.Item(1); Set-Rows $s 'A1' $sales; $s.Range('A3:A5').Interior.Color = 0x00FFFF; [void]$s.Range('A1:E13').AutoFilter(1, 0x00FFFF, 8) }
Add-File 'L1/validation' { param($book) $s = $book.Worksheets.Item(1); $n = 0; foreach ($rule in @(1, 1, '1', '10'), @(2, 5, '0.5', ''), @(3, 1, '甲,乙,Three', ''), @(4, 2, '2024-01-01', '2024-12-31'), @(5, 6, '0.5', ''), @(6, 4, '3', ''), @(7, 1, '=ISNUMBER(A7)', '')) { $n++; $v = $s.Cells.Item($n, 1).Validation; if ($rule[3]) { [void]$v.Add($rule[0], $n % 3 + 1, $rule[1], $rule[2], $rule[3]) } else { [void]$v.Add($rule[0], $n % 3 + 1, $rule[1], $rule[2]) }; $v.InputTitle = '提示'; $v.InputMessage = "Enter $n"; $v.ErrorTitle = '错误'; $v.ErrorMessage = 'Not allowed' } }
Add-File 'L1/notes-links' { param($book) $s = $book.Worksheets.Item(1); [void]$s.Range('A1').AddComment('备注 note text'); $n = $s.Range('B2').AddComment("two`nlines"); $n.Visible = $true; [void]$s.Hyperlinks.Add($s.Range('A3'), 'https://example.com/a?b=1', '', '提示 tip', '链接 link'); [void]$s.Hyperlinks.Add($s.Range('A4'), '', "'Sheet1'!C9", '', 'inside') }
Add-File 'L1/protection' { param($book) $s = $book.Worksheets.Item(1); Set-Rows $s 'A1' $quarters; $s.Range('B2:D5').Locked = $false; $s.Range('A1').FormulaHidden = $true; [void]$s.Protection.AllowEditRanges.Add('区域', $s.Range('F1:F3')); $s.Protect([Type]::Missing, $true, $true, $true, $false, $true); $book.Protect([Type]::Missing, $true) }
Add-File 'L1/page-setup' { param($book) $s = $book.Worksheets.Item(1); Set-Rows $s 'A1' (1..120 | ForEach-Object { , @("第 $_ 行") }); Set-Rows $s 'L1' (1..120 | ForEach-Object { , @($_) }); $p = $s.PageSetup; $p.Orientation = 2; $p.PaperSize = 9; $p.PrintArea = '$A$1:$L$110'; $p.PrintTitleRows = '$1:$1'; $p.Zoom = 90; $p.CenterHeader = '&"Arial,Bold"&14报表 Report'; $p.LeftFooter = '&D'; $p.RightFooter = '第 &P 页 of &N'; $p.TopMargin = 60; $p.CenterHorizontally = $true; $p.PrintGridlines = $true; $p.PrintHeadings = $true; $p.Order = 2; [void]$s.HPageBreaks.Add($s.Range('A41')); [void]$s.VPageBreaks.Add($s.Range('F1')) }
Add-File 'L1/page-fit' { param($book) $s = $book.Worksheets.Item(1); Set-Rows $s 'A1' (1..70 | ForEach-Object { $i = $_; , @(1..14 | ForEach-Object { $i * $_ }) }); $p = $s.PageSetup; $p.Zoom = $false; $p.FitToPagesWide = 1; $p.FitToPagesTall = 2; $p.DifferentFirstPageHeaderFooter = $true; $p.FirstPage.CenterHeader.Text = '首页'; $p.OddAndEvenPagesHeaderFooter = $true; $p.EvenPage.CenterFooter.Text = 'even' }
Add-File 'L1/sparklines' { param($book) $s = $book.Worksheets.Item(1); Set-Rows $s 'A1' $quarters; $n = 1; foreach ($type in 1, 2, 3) { $n++; $g = $s.Range("F$n").SparklineGroups.Add($type, "B${n}:D$n"); $g.Points.Highpoint.Visible = $true; $g.Points.Negative.Visible = $type -eq 3; $g.SeriesColor.Color = 0xC07000 } }
Add-File 'L1/shapes' { param($book) $s = $book.Worksheets.Item(1); $n = 0; foreach ($type in 1, 5, 9, 7, 4, 13, 33, 61, 92, 106) { $x = 20 + ($n % 5) * 110; $y = 20 + [Math]::Floor($n / 5) * 90; $n++; $f = $s.Shapes.AddShape($type, $x, $y, 90, 60); $f.Fill.ForeColor.RGB = 0x10203 * ($n * 9); if ($n -le 4) { $f.TextFrame2.TextRange.Text = "形状 $n" }; $f.Rotation = $n * 5 }; $t = $s.Shapes.AddTextbox(1, 20, 220, 180, 50); $t.TextFrame2.TextRange.Text = '文本框 text box'; $a = $s.Shapes.AddConnector(1, 220, 230, 380, 260); $a.Line.EndArrowheadStyle = 2; $a.Line.Weight = 2.25 }
Add-File 'L1/styles' { param($book) $s = $book.Worksheets.Item(1); $n = 0; foreach ($style in 'Good', 'Bad', 'Neutral', 'Calculation', 'Check Cell', 'Input', 'Output', 'Note', 'Warning Text', 'Title', 'Heading 1', 'Heading 2', 'Total', '20% - Accent1', '60% - Accent3', 'Accent5', 'Comma', 'Currency', 'Percent') { $n++; $s.Cells.Item($n, 1).Value2 = 1234.5; $s.Cells.Item($n, 1).Style = $style; $s.Cells.Item($n, 2).Value2 = $style }; $own = $book.Styles.Add('自定义'); $own.Font.Bold = $true; $own.Interior.Color = 0xFFCC99; $s.Range('D1').Style = '自定义'; $s.Range('D1').Value2 = 'own' }
Add-File 'L1/date-1904' { param($book) $book.Date1904 = $true; $s = $book.Worksheets.Item(1); Set-Rows $s 'A1' @(@(0, '=DATE(2024,2,29)'), @(1, '=TODAY()-DATE(2000,1,1)'), @(43830, '=YEAR(A3)')); $s.Range('A1:A3').NumberFormat = 'yyyy-mm-dd'; $s.Range('B1').NumberFormat = 'yyyy-mm-dd' }
Add-File 'L1/arrays' { param($book) $s = $book.Worksheets.Item(1); Set-Rows $s 'A1' $quarters; $s.Range('F1').Formula2 = '=SORT(B2:D5,1,-1)'; $s.Range('J1').Formula2 = '=SUM(F1#)'; $s.Range('F7:G10').FormulaArray = '=B2:C5*2'; $s.Range('J3').FormulaArray = '=SUM(B2:B5*C2:C5)'; $s.Range('L1').Formula2 = '=SEQUENCE(3)'; $s.Range('L2').Value2 = '挡住'; $s.Range('N1').Formula2 = '=UNIQUE(A2:A5&"-"&{1,2})' }
Add-File 'L1/data-table' { param($book) $s = $book.Worksheets.Item(1); Set-Rows $s 'A1' @(@('利率', 0.05), @('Years', 10), @('Payment', '=PMT(B1,B2,-1000)')); Set-Rows $s 'D1' @(@('=B3', 5, 10, 15), @(0.03, '', '', ''), @(0.05, '', '', ''), @(0.07, '', '', '')); [void]$s.Range('D1:G4').Table($s.Range('B2'), $s.Range('B1')) }
Add-File 'L1/iteration' { param($book) $s = $book.Worksheets.Item(1); $book.Application.Iteration = $true; $book.Application.MaxIterations = 50; $s.Range('A1').Formula = '=B1+1'; $s.Range('B1').Formula = '=A1/2'; $book.Application.Iteration = $false }
Add-File 'L1/structured-references' { param($book) $t = New-Table $book; $t.Name = 'Sales'; Set-Rows $book.Worksheets.Item(1) 'H1' @(@('=SUM(Sales[Amount])', '=ROWS(Sales[#Data])'), @('=INDEX(Sales[#Headers],2)', '=COUNTA(Sales[[#All],[Region]:[产品]])'), @('=SUMIFS(Sales[Units],Sales[产品],"钢笔")', '=MAX(Sales[[Amount]:[Units]])')) }

# Every worksheet function once, a sheet per category.
$functions = Get-Content -LiteralPath (Join-Path $PSScriptRoot 'excel_functions.tsv') -Encoding utf8 | Where-Object { $_ } | ForEach-Object { , ($_ -split "`t") }
foreach ($group in $functions | Group-Object { $_[0] }) {
  $rows = $group.Group
  Add-File "L1/functions-$($group.Name)" {
    param($book) $s = $book.Worksheets.Item(1); $data = $book.Worksheets.Add([Type]::Missing, $s); $data.Name = 'D'; [void]$s.Activate()
    Set-Rows $data 'A1' @(@(1, 10, 'apple', '苹果', $true, 45292, -5), @(2, 20, 'Banana', '香蕉', $false, 45323, 7.5), @(3, 15, 'cherry', '樱桃', $true, 45383, 0), @(4, 40, 'apple', '苹果', $false, 45474, 12), @(5, 30, '12', '１２', $true, 45658, -1.25))
    Set-Rows $data 'I1' @(@('Name', 'Dept', 'Pay'), @('Ann', '销售', 100), @('鲍勃', 'IT', 150), @('Cid', '销售', 120), @('Name', 'Dept', 'Pay'), @('', '销售', '>90'))
    Set-Rows $data 'M1' @(@(-1000, 45292), @(300, 45473), @(420, 45658), @(680, 46022))
    for ($i = 0; $i -lt $rows.Count; $i++) {
      $top = $i * 4 + 1; $s.Cells.Item($top, 1).Value2 = $rows[$i][1]
      try { $s.Cells.Item($top, 2).Formula2 = $rows[$i][2] } catch { $s.Cells.Item($top, 1).Value2 = "refused $($rows[$i][1])" }
    }
  }.GetNewClosure()
}

# Everyday workbooks.
Add-File 'L2/invoice-zh' { param($book) $s = $book.Worksheets.Item(1); $s.Name = '发票'; $s.Range('A1:F1').Merge(); $s.Range('A1').Value2 = '销售发票'; $s.Range('A1').Font.Size = 20; $s.Range('A1').HorizontalAlignment = -4108
  Set-Rows $s 'A3' @(@('客户', '示例公司', '', '', '日期', 45292), @('编号', "'000123", '', '', '', ''), @('', '', '', '', '', ''), @('序号', '品名', '单位', '数量', '单价', '金额'), @(1, 'A4 纸', '箱', 5, 128.5, '=D7*E7'), @(2, '签字笔 Pen', '支', 40, 2.35, '=D8*E8'), @(3, '文件夹', '个', 12, 6.8, '=D9*E9'), @('', '', '', '', '小计', '=SUM(F7:F9)'), @('', '', '', '', '税额', '=ROUND(F10*13%,2)'), @('', '', '', '', '合计', '=F10+F11'))
  $s.Range('F3').NumberFormat = 'yyyy"年"m"月"d"日"'; $s.Range('E7:F12').NumberFormat = '¥#,##0.00'; $s.Range('A6:F9').Borders.LineStyle = 1; $s.Range('A6:F6').Interior.Color = 0xF7EBDD; $s.Range('E12:F12').Font.Bold = $true; $s.Columns.Item('A:F').ColumnWidth = 13; $s.PageSetup.PrintArea = '$A$1:$F$12' }
Add-File 'L2/budget' { param($book) $s = $book.Worksheets.Item(1); $s.Name = 'Budget'; $m = @('Item') + @('Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun') + @('Total', 'Share'); $rows = @(, $m); $r = 1
  foreach ($item in @('Rent', 1200, 0), @('Food 餐饮', 450, 12), @('Travel', 80, 35), @('Books', 40, -3), @('Other', 99.5, 7)) { $r++; $row = @($item[0]); for ($i = 0; $i -lt 6; $i++) { $row += $item[1] + $item[2] * $i }; $rows += , ($row + @("=SUM(B${r}:G$r)", "=H$r/H`$7")) }
  $rows += , (@('Total') + @('B', 'C', 'D', 'E', 'F', 'G', 'H' | ForEach-Object { "=SUM(${_}2:${_}6)" }) + @('=SUM(I2:I6)')); Set-Rows $s 'A1' $rows; $s.Range('B2:H7').NumberFormat = '#,##0.00'; $s.Range('I2:I7').NumberFormat = '0.0%'; $s.Range('A1:I1').Font.Bold = $true; $s.Range('A7:I7').Borders.Item(8).LineStyle = 1; [void]$s.Range('H2:H6').FormatConditions.AddDatabar(); $c = $s.Shapes.AddChart2(-1, 52, 20, 150, 480, 240).Chart; $c.SetSourceData($s.Range('A1:G6')); [void]$s.Columns.Item('A:I').AutoFit() }
Add-File 'L2/attendance-zh' { param($book) $s = $book.Worksheets.Item(1); $s.Name = '考勤'; $names = '张伟', '王芳', '李娜', 'Tom Lee', '刘洋', '陈静'; $rows = @(, (@('姓名') + (1..10 | ForEach-Object { 45292 + $_ }) + @('出勤', '迟到')))
  $r = 1; foreach ($n in $names) { $r++; $rows += , (@($n) + (1..10 | ForEach-Object { @('√', '√', '迟', '√', '假')[($_ * $r) % 5] }) + @("=COUNTIF(B${r}:K$r,""√"")", "=COUNTIF(B${r}:K$r,""迟"")")) }
  Set-Rows $s 'A1' $rows; $s.Range('B1:K1').NumberFormat = 'm/d'; $s.Range('B2:K7').HorizontalAlignment = -4108; Set-Look $s.Range('B2:K7').FormatConditions.Add(1, 3, '="迟"'); [void]$s.Range('B2:K7').Validation.Add(3, 1, 1, '√,迟,假'); [void]$s.Range('B2').Select(); $book.Windows(1).FreezePanes = $true }
Add-File 'L2/grades' { param($book) $s = $book.Worksheets.Item(1); $rows = @(, @('学号', '姓名', 'Maths', '语文', 'English', '平均', 'Rank', '等级')); for ($r = 2; $r -le 25; $r++) { $rows += , @("'2024$($r.ToString('000'))", "学生$($r - 1)", (50 + $r * 37 % 50), (55 + $r * 23 % 45), (48 + $r * 41 % 52), "=AVERAGE(C${r}:E$r)", "=RANK.EQ(F$r,`$F`$2:`$F`$25)", "=IFS(F$r>=90,""A"",F$r>=80,""B"",F$r>=70,""C"",TRUE,""D"")") }
  Set-Rows $s 'A1' $rows; $s.Range('F2:F25').NumberFormat = '0.0'; [void]$s.Range('C2:E25').FormatConditions.AddColorScale(3); $r = $s.Range('F2:F25').FormatConditions.AddIconSetCondition(); $r.IconSet = $book.IconSets(4); $t = $s.ListObjects.Add(1, $s.Range('A1:H25'), $null, 1); $t.TableStyle = 'TableStyleLight9'; [void]$s.Columns.Item('A:H').AutoFit() }
Add-File 'L2/loan' { param($book) $s = $book.Worksheets.Item(1); Set-Rows $s 'A1' @(@('Loan 贷款', 200000), @('Rate', 0.045), @('Months', 60), @('Payment', '=PMT(B2/12,B3,-B1)')); $rows = @(, @('期', 'Interest', 'Principal', 'Balance')); for ($i = 1; $i -le 60; $i++) { $r = $i + 6; $last = if ($i -eq 1) { '$B$1' } else { "D$($r - 1)" }; $rows += , @($i, "=$last*`$B`$2/12", "=`$B`$4-B$r", "=$last-C$r") }
  Set-Rows $s 'A6' $rows; $s.Range('B7:D66').NumberFormat = '#,##0.00'; $s.Range('B2').NumberFormat = '0.00%'; $s.Range('B1,B4').NumberFormat = '$#,##0.00'; $s.PageSetup.PrintTitleRows = '$6:$6'; $c = $s.Shapes.AddChart2(-1, 4, 300, 20, 400, 240).Chart; $c.SetSourceData($s.Range('D6:D66')); [void]$s.Columns.Item('A:D').AutoFit() }
Add-File 'L2/inventory-zh' { param($book) $s = $book.Worksheets.Item(1); $s.Name = '库存'; $rows = @(, @('货号', '名称', '库存', '下限', '状态', '单价', '金额')); for ($r = 2; $r -le 40; $r++) { $rows += , @("SKU-$($r * 7)", "物料 $r", ($r * 13 % 60), 20, "=IF(C$r<D$r,""补货"",""正常"")", [Math]::Round($r * 1.37, 2), "=C$r*F$r") }; Set-Rows $s 'A1' $rows; Set-Look $s.Range('E2:E40').FormatConditions.Add(1, 3, '="补货"'); $s.Range('F2:G40').NumberFormat = '#,##0.00'; [void]$s.Range('A1:G40').AutoFilter(5, '补货'); [void]$s.Columns.Item('A:G').AutoFit() }
Add-File 'L2/schedule' { param($book) $s = $book.Worksheets.Item(1); $rows = @(, @('Task 任务', 'Start', 'Days', 'End', 'Done')); $r = 1; foreach ($t in @('Plan', 45292, 5, 1), @('设计', 45299, 12, 0.6), @('Build', 45313, 30, 0.25), @('测试 Test', 45345, 15, 0), @('Ship', 45366, 2, 0)) { $r++; $rows += , @($t[0], $t[1], $t[2], "=WORKDAY(B$r,C$r)", $t[3]) }; Set-Rows $s 'A1' $rows; $s.Range('B2:B6,D2:D6').NumberFormat = 'yyyy/m/d'; $s.Range('E2:E6').NumberFormat = '0%'; [void]$s.Range('E2:E6').FormatConditions.AddDatabar(); $c = $s.Shapes.AddChart2(-1, 58, 20, 130, 460, 220).Chart; $c.SetSourceData($s.Range('A1:C6')); $c.SeriesCollection(1).Format.Fill.Visible = 0; $c.Axes(1).ReversePlotOrder = $true; $c.Axes(2).MinimumScale = 45290; [void]$s.Columns.Item('A:E').AutoFit() }
Add-File 'L2/contacts' { param($book) $s = $book.Worksheets.Item(1); $rows = @(, @('Name', '电话', 'Mail', '地址')); foreach ($i in 1..30) { $rows += , @("联系人 $i", "'0$((13800000000 + $i * 7919))", "user$i@example.com", "示例路 $i 号 Building $($i % 5), a long address that needs wrapping") }; Set-Rows $s 'A1' $rows; $s.Columns.Item(4).ColumnWidth = 24; $s.Range('D2:D31').WrapText = $true; $s.Range('A1:D1').AutoFilter() > $null; [void]$s.Columns.Item('A:C').AutoFit() }

# Combined workbooks.
Add-File 'L3/sales-dashboard' { param($book) New-Pivot $book { param($p, $t) $p.PivotFields('产品').Orientation = 2; $c = $t.Shapes.AddChart2(-1, 52, 360, 20, 420, 250).Chart; $c.SetSourceData($p.TableRange1); $a = $book.SlicerCaches.Add2($p, 'Region'); [void]$a.Slicers.Add($t, [Type]::Missing, 'Region 1', '地区', 290, 360, 150, 160); $b = $book.SlicerCaches.Add2($p, 'Date', [Type]::Missing, 2); [void]$b.Slicers.Add($t, [Type]::Missing, 'Date 1', '日期', 290, 520, 260, 130); [void]$book.Names.Add('Total', "=GETPIVOTDATA(""Sum 金额"",Pivot!`$B`$4)"); $t.Range('B20').Formula2 = '=Total*1.1'; $d = $book.Worksheets.Item('数据'); [void]$d.Range('D2:D13').FormatConditions.AddDatabar(); $i = $d.Range('E2:E13').FormatConditions.AddIconSetCondition(); $i.IconSet = $book.IconSets(14) } }
Add-File 'L3/model-three-sheets' { param($book) $in = $book.Worksheets.Item(1); $in.Name = '假设'; Set-Rows $in 'A1' @(@('增长 Growth', 0.08), @('成本 Cost', 0.62), @('税 Tax', 0.25), @('Start', 1000)); foreach ($n in @('Growth', '$B$1'), @('Cost', '$B$2'), @('Tax', '$B$3'), @('Start', '$B$4')) { [void]$book.Names.Add("p_$($n[0])", "=假设!$($n[1])") }
  $m = $book.Worksheets.Add([Type]::Missing, $in); $m.Name = 'Model'; $rows = @(, (@('年度') + (2024..2033))); $cols = 'B', 'C', 'D', 'E', 'F', 'G', 'H', 'I', 'J', 'K'; $rows += , (@('收入') + (0..9 | ForEach-Object { if ($_) { "=$($cols[$_ - 1])2*(1+p_Growth)" } else { '=p_Start' } })); $rows += , (@('成本') + ($cols | ForEach-Object { "=${_}2*p_Cost" })); $rows += , (@('税前') + ($cols | ForEach-Object { "=${_}2-${_}3" })); $rows += , (@('净利') + ($cols | ForEach-Object { "=${_}4*(1-MAX(0,p_Tax))" })); $rows += , @('NPV', '=NPV(10%,B5:K5)', 'IRR', '=IRR(HSTACK(-2000,B5:K5))'); Set-Rows $m 'A1' $rows; $m.Range('B2:K5').NumberFormat = '#,##0;[Red](#,##0)'; $m.Range('D6').NumberFormat = '0.0%'; [void]$m.Range('B2').Select(); $book.Windows(1).FreezePanes = $true
  $o = $book.Worksheets.Add([Type]::Missing, $m); $o.Name = '输出'; Set-Rows $o 'A1' @(, @('=LET(x,Model!B5:K5,SUM(x)/COUNT(x))', '=XLOOKUP(2030,Model!B1:K1,Model!B5:K5)', '=TEXTJOIN("、",TRUE,TEXT(Model!B2:D2,"0"))')); $c = $o.Shapes.AddChart2(-1, 51, 20, 60, 480, 260).Chart; $c.SetSourceData($m.Range('A1:K5')); $c.SeriesCollection($c.SeriesCollection().Count).ChartType = 65; $c.SeriesCollection($c.SeriesCollection().Count).AxisGroup = 2; $o.Protect() }
Add-File 'L3/orders-analysis' { param($book) $s = $book.Worksheets.Item(1); $s.Name = '订单'; $rows = @(, @('编号', '客户', '城市', 'Date', 'Qty', 'Price', 'Total')); for ($r = 2; $r -le 301; $r++) { $rows += , @("O$($r + 1000)", "客户$($r * 17 % 23)", @('北京', '上海', 'Paris', '广州')[$r * 7 % 4], (45292 + $r * 3 % 360), ($r * 11 % 40 + 1), [Math]::Round(5 + $r * 13 % 97 / 1.7, 2), "=E$r*F$r") }; Set-Rows $s 'A1' $rows; $t = $s.ListObjects.Add(1, $s.Range('A1:G301'), $null, 1); $t.Name = 'Orders'; $s.Range('D2:D301').NumberFormat = 'yyyy-mm-dd'; $s.Range('F2:G301').NumberFormat = '#,##0.00'; [void]$s.Range('G2:G301').FormatConditions.AddColorScale(2); [void]$t.Range.AutoFilter(3, '北京')
  $a = $book.Worksheets.Add([Type]::Missing, $s); $a.Name = 'Analysis'; Set-Rows $a 'A1' @(@('City', 'Sum', 'Orders', 'Mean'), @('=UNIQUE(Orders[城市])', '=SUMIFS(Orders[Total],Orders[城市],A2#)', '=COUNTIFS(Orders[城市],A2#)', '=B2#/C2#')); $a.Range('G1').Formula2 = '=TAKE(SORTBY(Orders,Orders[Total],-1),10)'; $a.Range('A10').Formula2 = '=SUMPRODUCT((Orders[Qty]>20)*Orders[Total])'; $c = $a.Shapes.AddChart2(-1, -4120, 20, 200, 300, 240).Chart; $c.SetSourceData($a.Range('A1:B5')) }

if ($List) { $made.Keys; exit 0 }
$folder = (New-Item -ItemType Directory -Force $Out).FullName
$work = @($made.Keys | Where-Object { $_ -like $Only -and -not (Test-Path -LiteralPath (Join-Path $folder "$_.xlsx")) })
$left = $work.Count; $record = Join-Path $folder 'failed.tsv'
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.AskToUpdateLinks = $false; $excel.EnableEvents = $false
  "Excel $($excel.Version) build $($excel.Build), $left of $($made.Count) files to write"
  [IO.File]::WriteAllText((Join-Path $folder 'build.txt'), "$($excel.Version).$($excel.Build)")
  foreach ($name in $work) {
    if ($clock.Elapsed.TotalSeconds -gt $Seconds) { "$left files left, run the command again"; break }
    Set-Content -LiteralPath (Join-Path $folder 'step.txt') -Value $name
    $book = $null; $path = Join-Path $folder "$name.xlsx"; [void](New-Item -ItemType Directory -Force (Split-Path $path))
    try {
      $book = $excel.Workbooks.Add(-4167)
      if ($Font) { foreach ($part in $book.Theme.ThemeFontScheme.MajorFont, $book.Theme.ThemeFontScheme.MinorFont) { $part.Item(1).Name = $Font } }
      & $made[$name] $book
      $excel.Calculate()
      # The files must not name the person at this PC.
      $book.RemovePersonalInformation = $true
      $book.SaveAs($path, 51, [Type]::Missing, [Type]::Missing, $false, $false, 1, 1, $false); $left--
    } catch { Add-Content -LiteralPath $record -Encoding utf8 -Value "$name`t$($_.Exception.Message.Replace("`r", ' ').Replace("`n", ' '))`t$($_.InvocationInfo.ScriptLineNumber)"; "failed $name" }
    finally { if ($book) { $book.Close($false) } }
  }
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
"$left left after $([int]$clock.Elapsed.TotalSeconds)s"
