param([Parameter(Mandatory)][string]$Out)
# Everyday workbooks with charts that Excel saves as ODS: the data beside the chart, and on another worksheet.
$ErrorActionPreference = 'Stop'
$app = New-Object -ComObject Excel.Application
try {
  $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.Visible = $false
  "# Excel $($app.Version).$($app.Build)"
  foreach ($case in 'beside', 'apart') {
    $book = $app.Workbooks.Add(); $book.RemovePersonalInformation = $true
    while ($book.Worksheets.Count -gt 1) { $book.Worksheets.Item(2).Delete() }
    $data = $book.Worksheets.Item(1); $data.Name = 'Data'; $names = 'North', 'East', 'South', 'West'; $one = 12, 7, 15, 9; $two = 5, 8, 6, 11
    $data.Range('A1').Value2 = 'Region'; $data.Range('B1').Value2 = 'May'; $data.Range('C1').Value2 = 'June'
    for ($r = 0; $r -lt 4; $r++) { $data.Cells.Item($r + 2, 1).Value2 = [string]$names[$r]; $data.Cells.Item($r + 2, 2).Value2 = [double]$one[$r]; $data.Cells.Item($r + 2, 3).Value2 = [double]$two[$r] }
    $data.Range('A8').Value2 = 'Note below'; $data.Range('B8').Formula = '=SUM(B2:B5)'
    $sheet = $data; if ($case -eq 'apart') { $sheet = $book.Worksheets.Add([Type]::Missing, $data); $sheet.Name = 'Charts'; $sheet.Range('A1').Value2 = 'Overview' }
    $place = 0
    foreach ($kind in 51, 5) {
      $shape = $sheet.Shapes.AddChart2(-1, $kind, 260 + 320 * $place, 30, 300, 180, $true); $shape.Name = @('Columns', 'Pie')[$place]; $place++; $chart = $shape.Chart
      $chart.SetSourceData($data.Range($(if ($kind -eq 5) { 'A1:B5' } else { 'A1:C5' }))); $chart.ChartType = $kind; $chart.HasTitle = $true; $chart.ChartTitle.Text = 'Sales'
    }
    $book.SaveAs("$Out\excel-$case.xlsx", 51); $book.SaveAs("$Out\excel-$case.ods", 60); $book.Close($false); "saved $case"
  }
} finally { $app.Quit() }
