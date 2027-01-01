# Print cells with every underline kind for excel_underline.py. Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder, [switch]$Fit)
$ErrorActionPreference = 'Stop'
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $book = $excel.Workbooks.Add(); $sheet = $book.Worksheets.Item(1)
  $out = [IO.StreamWriter]::new((Join-Path $Folder 'underline.tsv'), $false, [Text.UTF8Encoding]::new($false)); $out.NewLine = "`n"
  try {
    $out.WriteLine("build $($excel.Version).$($excel.Build)")
    $sheet.Columns.Item(1).ColumnWidth = 30; $sheet.Columns.Item(2).ColumnWidth = 30
    $row = 0
    $fonts = @(@('Calibri', 11), @('Arial', 11), @('Calibri', 20), @('Times New Roman', 14))
    $aligns = 1, -4131, -4108, -4152; $values = 'text', 'number'
    if ($Fit) {
      $aligns = , 1; $values = , 'text'
      $fonts = foreach ($name in 'Calibri', 'Arial', 'Times New Roman', 'Courier New', 'Segoe UI', 'Cambria', 'Verdana', 'Microsoft YaHei', 'SimSun') { foreach ($size in 8, 10, 11, 12, 14, 18, 24, 36) { , @($name, $size) } }
    }
    foreach ($font in $fonts) { foreach ($kind in 2, -4119, 4, 5) { foreach ($align in $aligns) { foreach ($value in $values) {
      $row++
      $cell = $sheet.Cells.Item($row, 1)
      if ($value -eq 'text') { $cell.Formula = "Hagy $row" } else { $cell.Formula = "$(1000 + $row)" }
      $cell.Font.Name = $font[0]; $cell.Font.Size = $font[1]; $cell.Font.Underline = $kind; $cell.HorizontalAlignment = $align
      $out.WriteLine("$row`t$($font[0])`t$($font[1])`t$kind`t$align`t$value`t$($cell.Left)`t$($cell.Top)`t$($cell.Width)`t$($cell.Height)`t$($cell.Text)")
    } } } }
    # Wrapped, indented, overflowing and accounting-formatted cells.
    $extra = @(
      @{ Value2 = 'Wrapped text that needs more than one line in this cell'; WrapText = $true },
      @{ Value2 = 'Text that runs over its cell into the next empty cells of the row'; WrapText = $false },
      @{ Value2 = 'Indent'; IndentLevel = 3; HorizontalAlignment = -4131 },
      @{ Value2 = 1234.5; NumberFormat = '_($* #,##0.00_);_($* (#,##0.00);_($* "-"??_);_(@_)' },
      @{ Value2 = 12; NumberFormat = '0_)_)' })
    foreach ($kind in 4, 5, 2) { foreach ($set in $extra) {
      $row++; $cell = $sheet.Cells.Item($row, 1); $cell.Font.Name = 'Calibri'; $cell.Font.Size = 11
      $cell.Formula = [string]$set.Value2
      if ($set.WrapText) { $cell.WrapText = $true }
      if ($set.IndentLevel) { $cell.HorizontalAlignment = -4131; $cell.IndentLevel = 3 }
      if ($set.NumberFormat) { $cell.NumberFormat = $set.NumberFormat }
      $cell.Font.Underline = $kind
      $out.WriteLine("$row`tCalibri`t11`t$kind`textra`t$($set.Keys -join ',')`t$($cell.Left)`t$($cell.Top)`t$($cell.Width)`t$($cell.Height)`t$($cell.Text)")
    } }
  } finally { $out.Dispose() }
  $sheet.PageSetup.Zoom = 100
  $book.SaveAs((Join-Path $Folder 'underline.xlsx'), 51); $book.ExportAsFixedFormat(0, (Join-Path $Folder 'underline.pdf')); $book.Close($false)
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
