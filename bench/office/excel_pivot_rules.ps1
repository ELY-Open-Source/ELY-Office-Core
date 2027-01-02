# Conditional formats of pivot tables: which cells they cover and count, before and after a refresh.
# Run through .tools/office.py. -Out is a new directory for the workbooks and the answers.
# -Only takes the cases whose names match. -Groups asks only what averages, ranks and repeats count over in other layouts.
param([Parameter(Mandatory)][string]$Out, [switch]$Groups, [string]$Only = '*')
$ErrorActionPreference = 'Stop'
$none = [Type]::Missing
[void][IO.Directory]::CreateDirectory($Out)
$app = New-Object -ComObject Excel.Application
$answers = New-Object Collections.Generic.List[string]
function Hex($color) { $n = [int]$color; '{0:X2}{1:X2}{2:X2}' -f ($n -band 255), (($n -shr 8) -band 255), ($n -shr 16) }
function New-Report($book, $layout, $value) {
    $data = $book.Worksheets.Item(1); $data.Name = 'Data'; $c = 1
    foreach ($h in 'Region', 'Product', 'Year', 'Units', 'Price') { $data.Cells.Item(1, $c).Value2 = $h; $c++ }
    $r = 2
    foreach ($region in 'East', 'North', 'West') { foreach ($product in 'Cap', 'Ink', 'Pen') { foreach ($year in 'Y1', 'Y2', 'Y3') {
        $line = $region, $product, $year, [double](($r * 17) % 31 + 1), [double](($r * 7) % 23 + 1)
        for ($c = 0; $c -lt 5; $c++) { $data.Cells.Item($r, $c + 1).Formula = [string]$line[$c] }
        $r++
    } } }
    $sheet = $book.Worksheets.Add(); $sheet.Name = 'Report'
    $pivot = $book.PivotCaches().Create(1, "'Data'!R1C1:R28C5").CreatePivotTable("'Report'!R3C1", 'Totals')
    # A blank cell in the first group.
    if ($layout -eq 'gap') { $data.Cells.Item(3, 4).ClearContents() | Out-Null; $data.Cells.Item(3, 3).Value2 = 'Y1' }
    $rows, $columns = switch ($layout) {
        { $_ -in 'deep', 'deepflat' } { , @('Region'); , @('Product', 'Year') }
        default { , @('Region', 'Product'); , @('Year') }
    }
    $pivot.ManualUpdate = $false
    if ($layout -eq 'gap') { [void]$pivot.RefreshTable() }
    foreach ($f in $rows) { $pivot.PivotFields($f).Orientation = 1 }
    foreach ($f in $columns) { $pivot.PivotFields($f).Orientation = 2 }
    [void]$pivot.AddDataField($pivot.PivotFields($value), "Sum of $value", -4157)
    if ($layout -eq 'tabular') { $pivot.RowAxisLayout(1); $pivot.PivotFields('Region').Subtotals(1) = $false }
    if ($layout -eq 'deepflat') { $pivot.PivotFields('Product').Subtotals(1) = $false }
    return $pivot
}
function Add-Rule($range, $kind) {
    switch ($kind) {
        'above' { $r = $range.FormatConditions.AddAboveAverage(); $r.Interior.Color = 255 }
        'below' { $r = $range.FormatConditions.AddAboveAverage(); $r.AboveBelow = 1; $r.Interior.Color = 255 }
        'repeat' { $r = $range.FormatConditions.AddUniqueValues(); $r.DupeUnique = 1; $r.Interior.Color = 255 }
        'top' { $r = $range.FormatConditions.AddTop10(); $r.Rank = 2; $r.Interior.Color = 255 }
        'scale' { $r = $range.FormatConditions.AddColorScale(2); $r.ColorScaleCriteria.Item(1).FormatColor.Color = 16777215; $r.ColorScaleCriteria.Item(2).FormatColor.Color = 255 }
        'cell' { $r = $range.FormatConditions.Add(1, 5, '=20'); $r.Interior.Color = 255 }
        'formula' { $r = $range.FormatConditions.Add(2, $none, '=MOD(ROW(),2)=0'); $r.Interior.Color = 255 }
        'bar' { $r = $range.FormatConditions.AddDatabar() }
    }
    return $r
}
function Write-Looks($sheet, $name, $when) {
    $rules = @(foreach ($r in $sheet.Cells.FormatConditions) { $r.AppliesTo.Address($false, $false) }) -join ';'
    for ($r = 3; $r -le 20; $r++) {
        $line = foreach ($c in 1..$(if ($Groups) { 15 } else { 7 })) {
            $cell = $sheet.Cells.Item($r, $c); $i = $cell.DisplayFormat.Interior
            "$($cell.Text)$(if ($i.Pattern -ne -4142) { '#' + (Hex $i.Color) })"
        }
        $answers.Add("$name`t$when`t$rules`t$r`t$($line -join '|')")
    }
}
# Name, the cells the rule is made on, scope (0 these cells, 1 by fields, 2 by data field), kind, and
# what it counts over (0 all, 1 each row group, 2 each column group).
$cases = @(
    @('cells_cell', 'B6:C8', 0, 'cell', 0), @('cells_above', 'B6:D8', 0, 'above', 0), @('cells_formula', 'B6:D8', 0, 'formula', 0),
    @('field_cell', 'B6', 2, 'cell', 0), @('field_above', 'B6', 2, 'above', 0), @('field_formula', 'B6', 2, 'formula', 0), @('field_bar', 'B6', 2, 'bar', 0),
    @('corner_cell', 'B6', 1, 'cell', 0), @('corner_above', 'B6', 1, 'above', 0), @('corner_above_rows', 'B6', 1, 'above', 1), @('corner_above_columns', 'B6', 1, 'above', 2),
    @('corner_top', 'B6', 1, 'top', 0), @('corner_top_rows', 'B6', 1, 'top', 1), @('corner_top_columns', 'B6', 1, 'top', 2),
    @('corner_scale', 'B6', 1, 'scale', 0), @('corner_scale_rows', 'B6', 1, 'scale', 1), @('corner_scale_columns', 'B6', 1, 'scale', 2),
    @('group_above', 'B5', 1, 'above', 0), @('total_top', 'E6', 1, 'top', 0), @('grand_scale', 'B17', 1, 'scale', 0),
    @('shared_top', 'B6', 1, 'top', 1), @('shared_apart', 'B6', 1, 'top', 1)
)
if ($Groups) {
    $cases = foreach ($layout in 'tabular', 'deep', 'deepflat', 'gap') { foreach ($kind in 'above', 'below', 'top', 'repeat') { foreach ($counts in 0, 1, 2) {
        $place = switch ($layout) { 'tabular' { 'C5' } 'deep' { 'B6' } 'deepflat' { 'B6' } 'gap' { 'B6' } }
        , @("${layout}_${kind}_$counts", $place, 1, $kind, $counts, $layout)
    } } }
}
try {
    $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.AskToUpdateLinks = $false
    $answers.Add("# Excel $($app.Version).$($app.Build): case | when | cells of the rules | row | columns from A, with #fill")
    foreach ($case in $cases | Where-Object { $_[0] -like $Only }) {
        $name, $place, $scope, $kind, $counts, $layout = $case
        $book = $app.Workbooks.Add()
        try {
            $pivot = New-Report $book $layout $(if ($kind -eq 'repeat') { 'Price' } else { 'Units' }); $sheet = $pivot.Parent
            # A second report without rules on the same cache.
            if ($name -like 'shared*') {
                $place2 = if ($name -eq 'shared_top') { "'Report'!R30C1" } else { $book.Worksheets.Add($none, $sheet).Name = 'Beside'; "'Beside'!R3C1" }
                $other = $pivot.PivotCache().CreatePivotTable($place2, 'Other'); $other.PivotFields('Region').Orientation = 1
                [void]$other.AddDataField($other.PivotFields('Units'), 'Sum', -4157)
            }
            $rule = Add-Rule $sheet.Range($place) $kind
            if ($scope -ne 0) { $rule.ScopeType = $scope }
            if ($counts -ne 0) { $rule.CalcFor = $counts }
            Write-Looks $sheet $name 'new'
            $book.SaveAs((Join-Path $Out "$name.xlsx"), 51)
            if ($Groups) { "$name done"; $book.Close($false); continue }
            $data = $book.Worksheets.Item('Data')
            foreach ($r in 2, 3, 4) { $data.Cells.Item($r, 1).Value2 = 'South' }
            $data.Cells.Item(20, 3).Value2 = 'Y4'; [void]$pivot.RefreshTable()
            Write-Looks $sheet $name 'refreshed'
            $book.SaveAs((Join-Path $Out "$name-refreshed.xlsx"), 51)
            "$name done"
        } catch { "FAILED $name : $($_.InvocationInfo.ScriptLineNumber) $($_.Exception.Message)" }
        $book.Close($false)
    }
    [IO.File]::WriteAllLines((Join-Path $Out 'pivot_rules.tsv'), $answers)
    "$($answers.Count) lines"
} finally {
    foreach ($book in @($app.Workbooks)) { $book.Close($false) }
    $app.Quit()
    [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($app)
    [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
