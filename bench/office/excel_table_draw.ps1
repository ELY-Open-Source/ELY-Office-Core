# Create tables with built-in styles and options, save each as a workbook and list the shown format of every cell.
# DisplayFormat holds what Excel draws, with the table style resolved. Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
function Show($Value) { if ($null -eq $Value -or $Value -is [DBNull]) { '-' } else { [string]::Format([cultureinfo]::InvariantCulture, '{0}', $Value) } }
function Rgb($Value) { if ($null -eq $Value -or $Value -is [DBNull]) { '-' } else { $v = [int]$Value; '{0:X2}{1:X2}{2:X2}' -f ($v -band 255), (($v -shr 8) -band 255), (($v -shr 16) -band 255) } }
# Name, style, first column, last column, row stripes, column stripes, totals, header.
$cases = @(
  @('medium2', 'TableStyleMedium2', 0, 0, 1, 0, 0, 1), @('medium2-all', 'TableStyleMedium2', 1, 1, 1, 1, 1, 1), @('medium2-columns', 'TableStyleMedium2', 0, 0, 0, 1, 1, 1),
  @('medium2-plain', 'TableStyleMedium2', 0, 0, 0, 0, 0, 1), @('medium2-noheader', 'TableStyleMedium2', 1, 0, 1, 0, 1, 0), @('light1', 'TableStyleLight1', 1, 1, 1, 1, 1, 1),
  @('light9', 'TableStyleLight9', 0, 0, 1, 0, 1, 1), @('light9-all', 'TableStyleLight9', 1, 1, 1, 1, 1, 1), @('light15', 'TableStyleLight15', 1, 1, 1, 0, 1, 1), @('light16', 'TableStyleLight16', 0, 0, 1, 1, 1, 1),
  @('medium4', 'TableStyleMedium4', 1, 0, 1, 0, 0, 1), @('medium9', 'TableStyleMedium9', 1, 1, 1, 1, 1, 1), @('medium15', 'TableStyleMedium15', 1, 1, 1, 0, 1, 1), @('medium16', 'TableStyleMedium16', 1, 1, 1, 0, 1, 1),
  @('medium22', 'TableStyleMedium22', 1, 1, 1, 1, 1, 1), @('medium23', 'TableStyleMedium23', 0, 0, 1, 0, 1, 1), @('dark1', 'TableStyleDark1', 1, 1, 1, 1, 1, 1), @('dark8', 'TableStyleDark8', 1, 1, 1, 0, 1, 1), @('dark11', 'TableStyleDark11', 0, 0, 1, 1, 0, 1))
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $to = [IO.StreamWriter]::new((Join-Path $Folder 'tables.tsv'), $false, [Text.UTF8Encoding]::new($false)); $to.NewLine = "`n"
  try {
    $to.WriteLine("build $($excel.Version).$($excel.Build)")
    $book = $excel.Workbooks.Add()
    while ($book.Worksheets.Count -lt $cases.Count) { [void]$book.Worksheets.Add([Type]::Missing, $book.Worksheets.Item($book.Worksheets.Count)) }
    for ($i = 0; $i -lt $cases.Count; $i++) {
      $name, $style, $first, $last, $rows, $columns, $totals, $header = $cases[$i]
      $sheet = $book.Worksheets.Item($i + 1); $sheet.Name = $name
      for ($c = 2; $c -le 5; $c++) { $sheet.Cells.Item(2, $c).Value2 = "H$c"; for ($r = 3; $r -le 7; $r++) { $sheet.Cells.Item($r, $c).Value2 = $r * $c } }
      # Direct formats inside the table: a fill, a font color, a border and bold taken away.
      $sheet.Range('C4').Interior.Color = 0x00FFFF; $sheet.Range('D4').Font.Color = 0x0000FF; $sheet.Range('D6').Borders.Item(9).LineStyle = 1; $sheet.Range('E2').Font.Bold = $false
      $table = $sheet.ListObjects.Add(1, $sheet.Range('B2:E7'), $null, 1); $table.TableStyle = $style
      $table.ShowTableStyleFirstColumn = [bool]$first; $table.ShowTableStyleLastColumn = [bool]$last; $table.ShowTableStyleRowStripes = [bool]$rows; $table.ShowTableStyleColumnStripes = [bool]$columns
      if ($totals) { $table.ShowTotals = $true }
      if (-not $header) { $table.ShowHeaders = $false }
      for ($r = 1; $r -le 9; $r++) { for ($c = 1; $c -le 6; $c++) {
        $shown = $sheet.Cells.Item($r, $c).DisplayFormat
        $edges = foreach ($edge in 7, 8, 9, 10) { $line = $shown.Borders.Item($edge); if ($line.LineStyle -is [DBNull] -or $line.LineStyle -eq -4142) { '-' } else { "$($line.LineStyle):$($line.Weight):$(Rgb $line.Color)" } }
        $fill = if ($shown.Interior.Pattern -eq -4142) { '-' } else { Rgb $shown.Interior.Color }
        $to.WriteLine("$name`t$r`t$c`tfill=$fill`tfont=$(Show $shown.Font.Bold):$(Rgb $shown.Font.Color)`t$($edges -join ' ')")
      } }
    }
    $book.SaveAs((Join-Path $Folder 'tables.xlsx'), 51)
    $book.ExportAsFixedFormat(0, (Join-Path $Folder 'tables.pdf'))
    $book.Close($false)
  } finally { $to.Dispose() }
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
