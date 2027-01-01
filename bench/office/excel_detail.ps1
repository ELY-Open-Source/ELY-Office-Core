# What excel_inventory.ps1 leaves out: drawings, charts, newer rules, slicers, controls and the look of cells.
param([Parameter(Mandatory)]$Book)
$ErrorActionPreference = 'Stop'
$facts = [Collections.Generic.List[string]]::new()
function Add-Fact([object[]]$Fields) {
  $facts.Add((($Fields | ForEach-Object { "$_".Replace("`r", '').Replace("`n", '\n').Replace("`t", '\t') }) -join "`t"))
}
function Get-Place($Range) { $Range.Address($false, $false) }
function Get-Value([scriptblock]$ValueRead) { try { & $ValueRead } catch { '' } }
# A block sees the variables of this function before those of the script, so their names must not meet.
function Get-Part([string]$PartName, [string]$PartSheet, [scriptblock]$PartRead) { try { & $PartRead } catch { Add-Fact 'unread', $PartSheet, $PartName, $_.Exception.Message } }
# =SERIES(name,categories,values,order), where quoted names and unions may hold commas.
function Split-Series([string]$Formula) {
  $parts = [Collections.Generic.List[string]]::new(); $depth = 0; $quote = ''; $text = ''
  foreach ($c in $Formula.Substring(8, $Formula.Length - 9).ToCharArray()) {
    if ($quote) { if ("$c" -eq $quote) { $quote = '' } } elseif ("$c" -in '"', "'") { $quote = "$c" }
    elseif ("$c" -in '(', '{') { $depth++ } elseif ("$c" -in ')', '}') { $depth-- }
    elseif ("$c" -eq ',' -and -not $depth) { $parts.Add($text); $text = ''; continue }
    $text += $c
  }
  $parts.Add($text); , $parts
}
function Add-Chart($Sheet, [string]$Name, $Chart) {
  $number = 0
  foreach ($series in $Chart.FullSeriesCollection()) {
    $number++; $formula = Get-Value { $series.Formula }
    $parts = if ($formula) { Split-Series $formula } else { @('', '', '', '') }
    $clean = { param($text) $text.Replace('$', '').Replace("'", '') }
    Add-Fact 'series', $Sheet, $Name, $number, "type=$(Get-Value { $series.ChartType })", "axes=$(Get-Value { $series.AxisGroup })",
      "values=$(& $clean $parts[2])", "categories=$(& $clean $parts[1])", (Get-Value { $series.Name })
    Add-Fact 'seriesmore', $Sheet, $Name, $number, "labels=$(Get-Value { $series.HasDataLabels })", "errors=$(Get-Value { $series.HasErrorBars })",
      "trend=$(Get-Value { ($series.Trendlines() | ForEach-Object { "$($_.Type):$($_.DisplayEquation)" }) -join '|' })", "marker=$(Get-Value { $series.MarkerStyle })",
      "smooth=$(Get-Value { $series.Smooth })", "explosion=$(Get-Value { $series.Explosion })", "fill=$(Get-Value { $series.Format.Fill.ForeColor.RGB })", "values=$(Get-Value { @($series.Values) -join ',' })"
  }
  Add-Fact 'title', $Sheet, $Name, $(if (Get-Value { $Chart.HasTitle }) { Get-Value { $Chart.ChartTitle.Text } })
  Add-Fact 'chartmore', $Sheet, $Name, "type=$(Get-Value { $Chart.ChartType })", "style=$(Get-Value { $Chart.ChartStyle })", "legend=$(if (Get-Value { $Chart.HasLegend }) { Get-Value { $Chart.Legend.Position } })",
    "table=$(Get-Value { $Chart.HasDataTable })", "turn=$(Get-Value { $Chart.Rotation }),$(Get-Value { $Chart.Elevation })"
  foreach ($axes in @(1, 1), @(2, 1), @(1, 2), @(2, 2)) {
    if (-not (Get-Value { $Chart.HasAxis($axes[0], $axes[1]) })) { continue }
    $axis = Get-Value { $Chart.Axes($axes[0], $axes[1]) }
    if (-not $axis) { continue }
    Add-Fact 'axis', $Sheet, $Name, ($axes -join ','), "scale=$(Get-Value { $axis.MinimumScale })..$(Get-Value { $axis.MaximumScale }):$(Get-Value { $axis.MajorUnit })", "log=$(Get-Value { $axis.ScaleType })",
      "reversed=$(Get-Value { $axis.ReversePlotOrder })", "grid=$(Get-Value { $axis.HasMajorGridlines }),$(Get-Value { $axis.HasMinorGridlines })", "format=$(Get-Value { $axis.TickLabels.NumberFormat })",
      $(if (Get-Value { $axis.HasTitle }) { Get-Value { $axis.AxisTitle.Text } })
  }
  foreach ($group in Get-Value { $Chart.ChartGroups() }) {
    Add-Fact 'chartgroup', $Sheet, $Name, (Get-Value { $group.Index }), "gap=$(Get-Value { $group.GapWidth })", "overlap=$(Get-Value { $group.Overlap })", "updown=$(Get-Value { $group.HasUpDownBars })",
      "highlow=$(Get-Value { $group.HasHiLoLines })", "drop=$(Get-Value { $group.HasDropLines })", "lines=$(Get-Value { $group.HasSeriesLines })", "hole=$(Get-Value { $group.DoughnutHoleSize })", "bubble=$(Get-Value { $group.BubbleScale })"
  }
}
function Add-Rules($Sheet) {
  foreach ($rule in $Sheet.Cells.FormatConditions) {
    $head = { param($kind) @($kind, $Sheet.Name, (Get-Place $rule.AppliesTo), "priority=$($rule.Priority)") }
    switch ($rule.Type) {
      4 { Add-Fact ((& $head 'bar') + @("color=$($rule.BarColor.Color)", "fill=$($rule.BarFillType)", "low=$($rule.MinPoint.Type):$(Get-Value { $rule.MinPoint.Value })", "high=$($rule.MaxPoint.Type):$(Get-Value { $rule.MaxPoint.Value })",
        "direction=$($rule.Direction)", "axis=$($rule.AxisPosition)", "border=$($rule.BarBorder.Type)", "negative=$($rule.NegativeBarFormat.ColorType):$(Get-Value { $rule.NegativeBarFormat.Color.Color })", "value=$($rule.ShowValue)")) }
      5 { Add-Fact ((& $head 'top') + @("side=$($rule.TopBottom)", "rank=$($rule.Rank)", "percent=$($rule.Percent)")) }
      6 { Add-Fact ((& $head 'icons') + @("set=$($rule.IconSet.ID)", "reverse=$($rule.ReverseOrder)", "only=$($rule.ShowIconOnly)", ((2..$rule.IconCriteria.Count | ForEach-Object { $c = $rule.IconCriteria.Item($_); "$($c.Type):$($c.Value):$($c.Operator):$($c.Icon)" }) -join '|'))) }
      8 { Add-Fact ((& $head 'unique') + @("duplicate=$($rule.DupeUnique)")) }
      9 { Add-Fact ((& $head 'text') + @("operator=$($rule.TextOperator)", $rule.Text)) }
      11 { Add-Fact ((& $head 'period') + @("when=$($rule.DateOperator)")) }
      12 { Add-Fact ((& $head 'average') + @("side=$($rule.AboveBelow)", "deviations=$(Get-Value { $rule.NumStdDev })")) }
    }
  }
}
function Add-Look($Sheet) {
  $used = $Sheet.UsedRange
  if ($used.Cells.CountLarge -gt 1200) { Add-Fact 'unread', $Sheet.Name, 'look', 'large sheet'; return }
  foreach ($cell in $used.Cells) {
    $font = $cell.Font; $fill = $cell.Interior
    $edges = (7, 8, 9, 10, 5, 6 | ForEach-Object { $b = $cell.Borders.Item($_); if ($b.LineStyle -eq -4142) { '-' } else { "$($b.LineStyle)/$($b.Weight)/$($b.Color)" } }) -join ' '
    Add-Fact 'look', $Sheet.Name, (Get-Place $cell), $font.Name, $font.Size, $font.Color, "italic=$($font.Italic)", "underline=$($font.Underline)", "strike=$($font.Strikethrough)", "fill=$($fill.Pattern):$($fill.Color):$($fill.PatternColor)",
      "align=$($cell.HorizontalAlignment),$($cell.VerticalAlignment)", "indent=$($cell.IndentLevel)", "turn=$($cell.Orientation)", "shrink=$($cell.ShrinkToFit)", $edges
  }
}
foreach ($sheet in $Book.Worksheets) {
  $name = $sheet.Name
  Get-Part 'drawings' $name {
    foreach ($shape in $sheet.Shapes) {
      if ($shape.Type -eq 4) { continue } # the frame of a note
      $kind = switch ($shape.Type) { 3 { 'chart' } 8 { "control=$($shape.FormControlType)" } 25 { 'slicer' } default { "shape=$($shape.Type)/$(Get-Value { $shape.AutoShapeType })" } }
      Add-Fact 'drawing', $name, $shape.Name, $kind
      Add-Fact 'frame', $name, $shape.Name, (($shape.Left, $shape.Top, $shape.Width, $shape.Height | ForEach-Object { [Math]::Round($_, 1) }) -join ','), "turn=$(Get-Value { $shape.Rotation })", "placement=$($shape.Placement)", (Get-Value { $shape.TextFrame2.TextRange.Text })
      if ($shape.Type -eq 8) { $c = $shape.ControlFormat; Add-Fact 'control', $name, $shape.Name, "value=$(Get-Value { $c.Value })", "link=$(Get-Value { $c.LinkedCell })", "list=$(Get-Value { $c.ListFillRange })", "range=$(Get-Value { $c.Min })..$(Get-Value { $c.Max }):$(Get-Value { $c.SmallChange })" }
      if ($shape.HasChart) { Get-Part "chart $($shape.Name)" $name { Add-Chart $name $shape.Name $shape.Chart } }
    }
  }
  Get-Part 'rules' $name { Add-Rules $sheet }
  Get-Part 'look' $name { Add-Look $sheet }
  Get-Part 'checkboxes' $name { if ($sheet.UsedRange.Cells.CountLarge -gt 5000) { Add-Fact 'unread', $name, 'checkboxes', 'large sheet'; return }; foreach ($cell in $sheet.UsedRange.Cells) { if ((Get-Value { $cell.CellControl.Type }) -eq 1) { Add-Fact 'checkbox', $name, (Get-Place $cell) } } }
  Get-Part 'widths' $name { $last = $sheet.UsedRange.Column + $sheet.UsedRange.Columns.Count - 1; foreach ($i in 1..([Math]::Min(40, $last))) { $c = $sheet.Columns.Item($i); Add-Fact 'width', $name, $i, $c.ColumnWidth, "hidden=$($c.Hidden)", "level=$($c.OutlineLevel)" } }
  Get-Part 'banners' $name { $p = $sheet.PageSetup; Add-Fact 'banner', $name, $p.LeftHeader, $p.CenterHeader, $p.RightHeader, $p.LeftFooter, $p.CenterFooter, $p.RightFooter, "grid=$($p.PrintGridlines)", "heads=$($p.PrintHeadings)", "centre=$($p.CenterHorizontally),$($p.CenterVertically)" }
  Get-Part 'links' $name { foreach ($link in $sheet.Hyperlinks) { Add-Fact 'hyperlink', $name, (Get-Value { Get-Place $link.Range }), $link.Address, $link.SubAddress, $link.ScreenTip } }
  Get-Part 'pivots' $name { foreach ($pivot in $sheet.PivotTables()) { Add-Fact 'pivotmore', $name, $pivot.Name, (Get-Place $pivot.TableRange1), "layout=$(Get-Value { ($pivot.RowFields() | ForEach-Object LayoutForm) -join '|' })", "style=$(Get-Value { if ($pivot.TableStyle2 -is [string]) { $pivot.TableStyle2 } else { $pivot.TableStyle2.Name } }):$($pivot.ShowTableStyleRowStripes)", "calculated=$(Get-Value { ($pivot.CalculatedFields() | ForEach-Object { "$($_.Name)$($_.Formula)" }) -join '|' })", "shown=$(Get-Value { ($pivot.DataFields() | ForEach-Object Calculation) -join '|' })" } }
}
Get-Part 'slicers' '' {
  foreach ($cache in $Book.SlicerCaches) {
    $timeline = $cache.SlicerCacheType -eq 2
    $state = if ($timeline) { "$(Get-Value { $cache.TimelineState.StartDate })..$(Get-Value { $cache.TimelineState.EndDate })" } else { ($cache.SlicerItems | ForEach-Object { "$($_.Name)=$($_.Selected)" }) -join '|' }
    foreach ($slicer in $cache.Slicers) { Add-Fact $(if ($timeline) { 'timeline' } else { 'slicer' }), $slicer.Parent.Name, $slicer.Name, $cache.SourceName, $slicer.Caption, "columns=$(Get-Value { $slicer.NumberOfColumns })", "style=$(Get-Value { if ($slicer.Style -is [string]) { $slicer.Style } else { $slicer.Style.Name } })", $state }
  }
}
, $facts.ToArray()
