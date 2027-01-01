# What Excel holds of an open workbook besides its cell values: one line for each fact, fields separated by tabs.
param([Parameter(Mandatory)]$Book)
$ErrorActionPreference = 'Stop'
$excel = $Book.Application
$facts = [Collections.Generic.List[string]]::new()
function Add-Fact([object[]]$Fields) {
  $facts.Add((($Fields | ForEach-Object { "$_".Replace("`r", '').Replace("`n", '\n').Replace("`t", '\t') }) -join "`t"))
}
function Get-Place($Range) { $Range.Address($false, $false) }
function Get-Rgb($Color) { if ($Color -is [DBNull] -or $null -eq $Color) { return '' }
  $n = [int]$Color; '{0:X2}{1:X2}{2:X2}' -f ($n -band 255), (($n -shr 8) -band 255), (($n -shr 16) -band 255) }
function Get-Property($Object, [string]$Name) { try { $Object.$Name } catch [Runtime.InteropServices.COMException], [Management.Automation.GetValueInvocationException] { '' } }
function Add-Runs([string]$Kind, $Sheet, [int]$Last, [scriptblock]$Test) {
  $from = 0
  for ($row = 1; $row -le $Last + 1; $row++) {
    $hit = $row -le $Last -and (& $Test $Sheet.Rows.Item($row))
    if ($hit -and -not $from) { $from = $row }
    if (-not $hit -and $from) { Add-Fact $Kind, $Sheet.Name, "${from}:$($row - 1)"; $from = 0 }
  }
}
# A part that Excel cannot state is named, and the others still count.
function Add-Part([string]$Name, $Sheet, [scriptblock]$Read) { try { & $Read $Sheet } catch { Add-Fact 'unread', $Sheet.Name, $Name, $_.Exception.Message } }
function Add-Validations($Sheet) {
  try { $all = $Sheet.Cells.SpecialCells(-4174) } catch { return }
  $seen = @{}
  foreach ($cell in $all.Cells) {
    if ($seen[(Get-Place $cell)]) { continue }
    $same = $cell.SpecialCells(-4175)
    foreach ($other in $same.Cells) { $seen[(Get-Place $other)] = $true }
    $v = $cell.Validation
    Add-Fact 'validation', $Sheet.Name, (Get-Place $same), "type=$($v.Type)", "operator=$($v.Operator)", "alert=$($v.AlertStyle)", "blank=$($v.IgnoreBlank)",
      "list=$($v.InCellDropdown)", $v.Formula1, (Get-Property $v 'Formula2'), $v.InputTitle, $v.InputMessage, $v.ErrorTitle, $v.ErrorMessage
  }
}
function Add-Conditions($Sheet) {
  foreach ($rule in $Sheet.Cells.FormatConditions) {
    $place = Get-Place $rule.AppliesTo
    if ($rule.Type -eq 3) {
      $stops = foreach ($stop in $rule.ColorScaleCriteria) {
        $value = if ($stop.Type -in 1, 2) { '' } else { ":$($stop.Value)" }
        "$($stop.Type)${value}:$(Get-Rgb $stop.FormatColor.Color)"
      }
      Add-Fact 'scale', $Sheet.Name, $place, "priority=$($rule.Priority)", ($stops -join '|')
      continue
    }
    if ($rule.Type -in 4, 6) { Add-Fact 'condition', $Sheet.Name, $place, "priority=$($rule.Priority)", "type=$($rule.Type)"; continue }
    Add-Fact 'condition', $Sheet.Name, $place, "priority=$($rule.Priority)", "type=$($rule.Type)", "operator=$(Get-Property $rule 'Operator')",
      "stop=$($rule.StopIfTrue)", (Get-Property $rule 'Formula1'), (Get-Property $rule 'Formula2'), "fill=$(Get-Rgb $rule.Interior.Color)", "font=$(Get-Rgb $rule.Font.Color)", "bold=$($rule.Font.Bold)"
  }
}
function Add-Tables($Sheet) {
  foreach ($table in $Sheet.ListObjects) {
    Add-Fact 'table', $Sheet.Name, $table.Name, (Get-Place $table.Range), "totals=$($table.ShowTotals)", "filter=$($table.ShowAutoFilter)", (($table.ListColumns | ForEach-Object Name) -join '|')
    if ($table.ShowTotals) {
      foreach ($column in $table.ListColumns) {
        if ($null -ne $column.Total.Value2) { Add-Fact 'total', $table.Name, $column.Name, $column.TotalsCalculation, $column.Total.Value2 }
      }
    }
  }
  if ($Sheet.AutoFilterMode) {
    $place = Get-Place $Sheet.AutoFilter.Range
    for ($i = 1; $i -le $Sheet.AutoFilter.Filters.Count; $i++) {
      $filter = $Sheet.AutoFilter.Filters.Item($i)
      if ($filter.On) {
        $second = if ($filter.Operator -in 1, 2) { $filter.Criteria2 } else { '' }
        Add-Fact 'filter', $Sheet.Name, $place, $i, $filter.Operator, ((@($filter.Criteria1) | ForEach-Object { if ($_ -is [__ComObject]) { "color=$(Get-Rgb (Get-Property $_ 'Color'))" } else { $_ } }) -join '|'), $second
      }
    }
  }
}
function Add-Pivots($Sheet) {
  foreach ($pivot in $Sheet.PivotTables()) {
    $names = { param($fields) ($fields | ForEach-Object Name) -join '|' }
    $source = $excel.ConvertFormula("=$($pivot.SourceData)", -4150, 1, 4).Substring(1) -replace "\[[^\]]*\]|'", ''
    $values = ($pivot.DataFields() | ForEach-Object { "$($_.Name):$($_.Function)" }) -join '|'
    Add-Fact 'pivot', $Sheet.Name, $pivot.Name, (Get-Place $pivot.TableRange1.Cells.Item(1)), $source, "rows=$(& $names $pivot.RowFields())",
      "columns=$(& $names $pivot.ColumnFields())", "pages=$(& $names $pivot.PageFields())", "values=$values", "grand=$($pivot.RowGrand),$($pivot.ColumnGrand)"
  }
}
function Add-Cells($Sheet) {
  # Each cell costs several calls. Values and formulas of large sheets are still read in blocks.
  if ($Sheet.UsedRange.Cells.CountLarge -gt 5000) { Add-Fact 'unread', $Sheet.Name, 'cells', 'large sheet'; return }
  $done = @{}
  foreach ($cell in $Sheet.UsedRange.Cells) {
    $place = Get-Place $cell
    if ($cell.MergeCells -and -not $done["m$(Get-Place $cell.MergeArea)"]) {
      $done["m$(Get-Place $cell.MergeArea)"] = $true; Add-Fact 'merge', $Sheet.Name, (Get-Place $cell.MergeArea)
    }
    if ($cell.NumberFormat -ne 'General') { Add-Fact 'format', $Sheet.Name, $place, $cell.NumberFormat, $cell.Text }
    if ($cell.Font.Bold -eq $true) { Add-Fact 'bold', $Sheet.Name, $place }
    if ($cell.WrapText -eq $true) { Add-Fact 'wrap', $Sheet.Name, $place }
    if ($Sheet.ProtectContents -and $cell.AllowEdit) { Add-Fact 'editable', $Sheet.Name, $place }
    if ($cell.HasSpill -and (Get-Place $cell.SpillParent) -eq $place) { Add-Fact 'spill', $Sheet.Name, $place, (Get-Place $cell.SpillingToRange) }
    if ($cell.HasArray -or "$($cell.Formula)".StartsWith('=TABLE(')) {
      $area = Get-Place $cell.CurrentArray
      if (-not $done["a$area"]) { $done["a$area"] = $true; Add-Fact 'array', $Sheet.Name, $area, $cell.Formula }
    }
  }
}
function Add-Page($Sheet) {
  $page = $Sheet.PageSetup
  $margins = ($page.TopMargin, $page.RightMargin, $page.BottomMargin, $page.LeftMargin | ForEach-Object { [Math]::Round($_, 2) }) -join ','
  $rows = ($Sheet.HPageBreaks | Where-Object Type -eq -4135 | ForEach-Object { $_.Location.Row }) -join ','
  $columns = ($Sheet.VPageBreaks | Where-Object Type -eq -4135 | ForEach-Object { $_.Location.Column }) -join ','
  Add-Fact 'print', $Sheet.Name, $page.PrintArea, $page.PrintTitleRows, $page.PrintTitleColumns, "zoom=$($page.Zoom)", "fit=$(if ($page.Zoom -eq $false) { "$($page.FitToPagesWide),$($page.FitToPagesTall)" })",
    "orientation=$($page.Orientation)", "paper=$($page.PaperSize)", "order=$($page.Order)", $margins, "rows=$rows", "columns=$columns"
}
foreach ($sheet in $Book.Worksheets) {
  Add-Fact 'sheet', $sheet.Name, "visible=$([int]$sheet.Visible)", "locked=$($sheet.ProtectContents)"
  $used = $sheet.UsedRange; $last = [Math]::Min(200, $used.Row + $used.Rows.Count + 20)
  if ($sheet.Visible -eq -1) {
    # Relative formulas are given as seen from the active cell.
    [void]$sheet.Activate(); [void]$sheet.Range('A1').Select()
    $window = $excel.ActiveWindow
    if ($window.FreezePanes) { Add-Fact 'freeze', $sheet.Name, $window.SplitRow, $window.SplitColumn }
  }
  Add-Runs 'hidden' $sheet $last { param($row) [bool]$row.Hidden }
  Add-Runs 'outline' $sheet $last { param($row) $row.OutlineLevel -gt 1 }
  for ($row = 1; $row -le $last; $row++) {
    $line = $sheet.Rows.Item($row)
    if (-not $line.Hidden -and [Math]::Abs($line.RowHeight - $sheet.StandardHeight) -gt 12) { Add-Fact 'height', $sheet.Name, $row, $line.RowHeight }
  }
  Add-Part 'cells' $sheet ${function:Add-Cells}; Add-Part 'tables' $sheet ${function:Add-Tables}; Add-Part 'validations' $sheet ${function:Add-Validations}
  Add-Part 'conditions' $sheet ${function:Add-Conditions}; Add-Part 'pivots' $sheet ${function:Add-Pivots}; Add-Part 'page' $sheet ${function:Add-Page}
  foreach ($note in $sheet.Comments) { Add-Fact 'note', $sheet.Name, (Get-Place $note.Parent), $note.Author, "visible=$($note.Visible)", $note.Text() }
  foreach ($thread in $sheet.CommentsThreaded) { Add-Fact 'thread', $sheet.Name, (Get-Place $thread.Parent), $thread.Author.Name, $thread.Replies.Count, $thread.Text() }
  foreach ($group in $sheet.Cells.SparklineGroups) {
    for ($i = 1; $i -le $group.Count; $i++) { $line = $group.Item($i); Add-Fact 'sparkline', $sheet.Name, (Get-Place $line.Location), $line.SourceData }
  }
  foreach ($chart in $sheet.ChartObjects()) { Add-Fact 'chart', $sheet.Name, $chart.Name, $chart.Chart.SeriesCollection().Count }
}
foreach ($name in $Book.Names) {
  if ($name.Name -notmatch '^_xl(fn|pm)|(Print_Area|Print_Titles|_FilterDatabase)$') { Add-Fact 'name', $name.Name, $name.RefersTo, "visible=$($name.Visible)" }
}
foreach ($link in @($Book.LinkSources(1)) -ne $null) { Add-Fact 'link', (Split-Path -Leaf $link) }
, $facts.ToArray()
