# Lets Excel build one workbook with a chart for each layout of a pivot table, and the same workbook after a refresh.
# The stored points of the charts are the expected answers. Run through .tools/office.py into an empty directory.
param([Parameter(Mandatory)][string]$Out)
$ErrorActionPreference = 'Stop'
$no = [Type]::Missing
foreach ($name in 'pivot-before', 'pivot-after') { if (Test-Path (Join-Path $Out "$name.xlsx")) { throw "$name.xlsx exists" } }
$app = New-Object -ComObject Excel.Application
try {
  $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.AskToUpdateLinks = $false
  "build $($app.Version).$($app.Build)"
  $book = $app.Workbooks.Add(); $book.RemovePersonalInformation = $true
  $data = $book.Worksheets.Item(1); $data.Name = 'Data'
  $rows = @(
    @('Region', 'Product', 'Year', 'Sales', 'Costs'),
    @('East', 'Ink', 2024.0, 31.0, 12.0), @('East', 'Paper', 2024.0, 9.0, 5.0), @('East', 'Pen', 2025.0, 24.0, 11.0),
    @('North', 'Ink', 2024.0, 2.0, 1.0), @('North', 'Paper', 2025.0, 7.0, 4.0), @('South', 'Ink', 2025.0, 8.0, 6.0),
    @('South', $null, 2024.0, 4.0, 2.0), @('South', 'Pen', 2024.0, 12.0, 7.0))
  $cells = [object[,]]::new(9, 5)
  for ($r = 0; $r -lt 9; $r++) { for ($c = 0; $c -lt 5; $c++) { $cells[$r, $c] = $rows[$r][$c] } }
  $data.Range('A1:E9').Value2 = $cells
  $cases = @(
    @{ name = 'compact'; rows = 'Region', 'Product'; values = @('Sales') },
    @{ name = 'outline'; rows = 'Region', 'Product'; values = @('Sales'); form = 2 },
    @{ name = 'tabular'; rows = 'Region', 'Product'; values = @('Sales'); form = 1 },
    @{ name = 'bottom'; rows = 'Region', 'Product'; values = @('Sales'); bottom = $true },
    @{ name = 'three'; rows = 'Region', 'Product', 'Year'; values = @('Sales') },
    @{ name = 'numbers'; rows = @('Year'); values = @('Sales') },
    @{ name = 'two-values'; rows = @('Region'); values = 'Sales', 'Costs' },
    @{ name = 'column'; rows = @('Region'); columns = @('Product'); values = @('Sales') },
    @{ name = 'two-columns'; rows = @('Region'); columns = 'Year', 'Product'; values = @('Sales') },
    @{ name = 'column-values'; rows = @('Region'); columns = @('Product'); values = 'Sales', 'Costs' },
    @{ name = 'values-in-rows'; rows = @('Region'); values = 'Sales', 'Costs'; data = 1 },
    @{ name = 'no-rows'; columns = @('Region'); values = @('Sales') },
    @{ name = 'page'; rows = @('Region'); pages = @('Product'); values = @('Sales') },
    @{ name = 'collapsed'; rows = 'Region', 'Product'; values = @('Sales'); collapse = 'North' },
    @{ name = 'no-totals'; rows = 'Region', 'Product'; values = @('Sales'); nototals = $true })
  $tables = @()
  foreach ($case in $cases) {
    $sheet = $book.Worksheets.Add($no, $book.Worksheets.Item($book.Worksheets.Count)); $sheet.Name = $case.name
    $pivot = $book.PivotCaches().Create(1, 'Data!R1C1:R9C5').CreatePivotTable("'$($case.name)'!R4C2", $case.name)
    foreach ($group in @('rows', 1), @('columns', 2), @('pages', 3)) {
      foreach ($field in @($case[$group[0]])) { if ($field) { $pivot.PivotFields($field).Orientation = $group[1] } }
    }
    foreach ($field in $case['values']) { [void]$pivot.AddDataField($pivot.PivotFields($field), "Sum $field", -4157) }
    if ($case['data']) { $pivot.DataPivotField.Orientation = $case['data'] }
    if ($case['form']) { [void]$pivot.RowAxisLayout($case['form']) }
    if ($case['bottom']) { [void]$pivot.SubtotalLocation(2) }
    if ($case['collapse']) { $pivot.PivotFields($case['rows'][0]).PivotItems($case['collapse']).ShowDetail = $false }
    if ($case['nototals']) { $pivot.RowGrand = $false; $pivot.ColumnGrand = $false }
    $chart = $sheet.Shapes.AddChart2(-1, 51, 500, 10, 480, 288, $true).Chart
    $chart.SetSourceData($pivot.TableRange1); $chart.Refresh()
    $tables += , @($pivot, $chart)
  }
  $book.SaveAs((Join-Path $Out 'pivot-before.xlsx'), 51)
  # A new item, a changed number and a record that moves to a new region.
  $data.Range('B4').Value2 = 'Chalk'; $data.Range('D2').Value2 = 100.0; $data.Range('A6').Value2 = 'West'
  foreach ($table in $tables) { [void]$table[0].RefreshTable(); $table[1].Refresh() }
  $book.SaveAs((Join-Path $Out 'pivot-after.xlsx'), 51)
  $book.Close($false)
} finally { $app.Quit() }
