param([Parameter(Mandatory)][string]$Out)
# A workbook with the three forms of a radar chart, as XLSX and as ODS.
$ErrorActionPreference = 'Stop'; $app = New-Object -ComObject Excel.Application
try {
  $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.Visible = $false
  $book = $app.Workbooks.Add(); $book.RemovePersonalInformation = $true; $sheet = $book.Worksheets.Item(1); $sheet.Name = 'Data'
  $names = 'Taste', 'Price', 'Look', 'Size', 'Smell'; $one = 8, 5, 9, 4, 7; $two = 3, 8, 2, 6, 5
  $sheet.Range('B1').Value2 = 'May'; $sheet.Range('C1').Value2 = 'June'
  for ($r = 0; $r -lt 5; $r++) { $sheet.Cells.Item($r + 2, 1).Value2 = [string]$names[$r]; $sheet.Cells.Item($r + 2, 2).Value2 = [double]$one[$r]; $sheet.Cells.Item($r + 2, 3).Value2 = [double]$two[$r] }
  $place = 0
  foreach ($form in @('Lines', -4151), @('Markers', 81), @('Filled', 82)) {
    $shape = $sheet.Shapes.AddChart2(-1, $form[1], 220 + 310 * $place, 20, 300, 220, $true); $shape.Name = $form[0]; $place++
    $chart = $shape.Chart; $chart.SetSourceData($sheet.Range('A1:C6'), 2); $chart.ChartType = $form[1]; $chart.HasTitle = $true; $chart.ChartTitle.Text = $form[0]
  }
  $book.SaveAs("$Out\excel.xlsx", 51); $book.SaveAs("$Out\excel.ods", 60); $book.Close($false); "Excel $($app.Version).$($app.Build)"
} finally { $app.Quit() }
