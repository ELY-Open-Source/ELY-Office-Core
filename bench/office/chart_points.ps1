param([Parameter(Mandatory)][string]$Out)
# Pies and columns with colours for single points, in workbooks whose formats follow the cells and in others.
# Excel stores them, opens them again, changes the cells and lists the value and the colour of every point.
$ErrorActionPreference = 'Stop'
function Get-Points($chart) {
  $s = $chart.SeriesCollection(1); $v = @($s.Values); $all = @()
  for ($i = 1; $i -le $v.Count; $i++) { $c = [int]$s.Points($i).Format.Fill.ForeColor.RGB; $all += "$($v[$i - 1])=$('{0:x2}{1:x2}{2:x2}' -f ($c -band 255), (($c -shr 8) -band 255), ($c -shr 16))" }
  $all -join ' '
}
$app = New-Object -ComObject Excel.Application
try {
  $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.Visible = $false; $lines = @()
  foreach ($kind in @('pie', 5), @('column', 51)) { foreach ($follow in $true, $false) {
    $name = "$($kind[0])-$(if ($follow) { 'follow' } else { 'stay' })"
    $book = $app.Workbooks.Add(); $book.RemovePersonalInformation = $true; $book.ChartDataPointTrack = $follow
    $sheet = $book.Worksheets.Item(1); $sheet.Range('A1').Value2 = 'Part'; $sheet.Range('B1').Value2 = 'Size'
    for ($r = 2; $r -le 6; $r++) { $sheet.Cells.Item($r, 1).Value2 = [string]"P$r"; $sheet.Cells.Item($r, 2).Value2 = [double](10 * $r) }
    $chart = $sheet.Shapes.AddChart2(-1, $kind[1], 300, 20, 360, 220, $true).Chart; $chart.SetSourceData($sheet.Range('A1:B6'), 2)
    foreach ($p in @(2, 255), @(4, 65280), @(5, 16711680)) { $chart.SeriesCollection(1).Points($p[0]).Format.Fill.ForeColor.RGB = $p[1] }
    $book.SaveAs("$Out\$name.xlsx", 51); $book.Close($false)
    foreach ($case in 'none', 'delete-3', 'delete-2', 'delete-3-4', 'insert-4', 'move-3-out', 'sort') {
      $book = $app.Workbooks.Open("$Out\$name.xlsx", 0, $true); $sheet = $book.Worksheets.Item(1)
      switch ($case) {
        'delete-3' { [void]$sheet.Rows.Item(3).Delete() }
        'delete-2' { [void]$sheet.Rows.Item(2).Delete() }
        'delete-3-4' { [void]$sheet.Range('3:4').Delete() }
        'insert-4' { [void]$sheet.Rows.Item(4).Insert() }
        'move-3-out' { [void]$sheet.Range('A3:B3').Cut($sheet.Range('A12')) }
        'sort' { [void]$sheet.Range('A2:B5').Sort($sheet.Range('B2'), 2) }
      }
      $lines += "$name`t$case`t$(Get-Points $sheet.ChartObjects(1).Chart)"; $book.Close($false)
    }
  } }
  [IO.File]::WriteAllText("$Out\excel.tsv", ($lines -join "`n") + "`n"); "Excel $($app.Version).$($app.Build) lines $($lines.Count)"
} finally { $app.Quit() }
