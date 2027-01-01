# A table whose column Excel stores as one-cell array formulas, before and after typing a further row.
param([string]$Out)
$ErrorActionPreference = 'Stop'
$app = New-Object -ComObject Excel.Application
try {
  $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.AskToUpdateLinks = $false
  "build $($app.Version).$($app.Build)"
  $wb = $app.Workbooks.Add(); $ws = $wb.Worksheets.Item(1); $ws.Name = 'Data'
  $r = 1; foreach ($v in 'Score', '95', '81', '40') { $ws.Cells.Item($r, 1).Formula = $v; $r++ }
  $ws.Range('B1').Formula = 'Grade'
  $lo = $ws.ListObjects.Add(1, $ws.Range('A1:B4'), [Type]::Missing, 1); $lo.Name = 'Grades'
  $ws.Range('B2').Formula2 = '=IFS(A2>=90,"A",A2>=80,"B",TRUE,"C")'
  "column: $((2..4 | ForEach-Object { $ws.Cells.Item($_, 2).Formula2 }) -join ' ; ')"
  $lo.ShowTotals = $true; $lo.ListColumns.Item(1).TotalsCalculation = 0
  $ws.Range('A5').Formula2 = '=MAX(IF(Grades[Grade]="B",Grades[Score]))'
  "total: $($ws.Range('A5').Formula2) = $($ws.Range('A5').Text)"
  $wb.RemovePersonalInformation = $true
  $wb.SaveAs((Join-Path $Out 'array_column.xlsx'), 51)
  [void]$lo.ListRows.Add(); $ws.Range('A5').Formula = '85'
  "after a new row: B5=$($ws.Range('B5').Formula2) $($ws.Range('B5').Text) total=$($ws.Range('A6').Text)"
  $wb.Close($false)
} finally { $app.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($app); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
