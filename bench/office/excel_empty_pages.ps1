# Which empty pages Excel prints, for excel_empty_pages.py. Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $book = $excel.Workbooks.Add(); $font = $book.Styles.Item('Normal').Font; $font.Name = 'Arial'; $font.Size = [double]10
  # A page holds about 50 rows and 9 columns. Every case lists texts, filled cells, the print area and the order of the pages.
  $cases = @(
    @('A1:A200 L1', '', '', 1), @('A1:A200 L1', '', '', 2), @('A1:A200 L70', '', '', 1), @('A1:A200 L70', '', '', 2), @('A1:A200 L1 L190', '', '', 1), @('A190 L1', '', '', 1), @('A190 L1', '', '', 2),
    @('A1 W1', '', '', 1), @('A1 W1', '', '', 2), @('A1 A190', '', '', 1), @('A1:A200', 'L1', '', 1), @('A1:A200', 'L1:L200', '', 1), @('A1', 'A190', '', 1), @('A1', 'W190', '', 1),
    @('A1', '', 'A1:W200', 1), @('A1 L70', '', 'A1:W200', 1), @('A1 L70', '', 'A1:W200', 2), @('B60', '', 'A1:W200', 1), @('', '', 'A1:W200', 1), @('L70', '', '', 1), @('L70', '', '', 2)
  )
  $number = 0
  foreach ($case in $cases) {
    $number++; $sheet = if ($number -eq 1) { $book.Worksheets.Item(1) } else { $book.Worksheets.Add([Type]::Missing, $book.Worksheets.Item($book.Worksheets.Count)) }; $sheet.Name = "C$number"
    foreach ($place in $case[0] -split ' ' | Where-Object { $_ }) { foreach ($cell in $sheet.Range($place).Cells) { $cell.Formula = "$number-$($cell.Address($false, $false))" } }
    if ($case[1]) { $sheet.Range($case[1]).Interior.Color = [double]65535 }
    $page = $sheet.PageSetup; $page.PaperSize = 9; if ($case[2]) { $page.PrintArea = $case[2] }; $page.Order = [int]$case[3]; $page.CenterFooter = '&A page &P of &N'
  }
  # Borders, a format without a look, a long text, a note, a picture of a shape and a formula with an empty result.
  foreach ($kind in 'border', 'bold', 'long', 'note', 'shape', 'empty', 'space', 'validation') {
    $number++; $sheet = $book.Worksheets.Add([Type]::Missing, $book.Worksheets.Item($book.Worksheets.Count)); $sheet.Name = "C$number"; $sheet.Range('A1:A200').Formula = "$number-x"
    $cell = $sheet.Range('L70')
    switch ($kind) {
      'border' { $cell.Borders.LineStyle = 1 }
      'bold' { $cell.Font.Bold = $true }
      'long' { $sheet.Range('H70').Formula = "$number-" + ('long text ' * 12) }
      'note' { [void]$cell.AddComment('note') }
      'shape' { [void]$sheet.Shapes.AddShape(1, [double]$cell.Left, [double]$cell.Top, [double]60, [double]20) }
      'empty' { $cell.Formula = '=""' }
      'space' { $cell.Formula = ' ' }
      'validation' { [void]$cell.Validation.Add(1, 1, 1, '1', '9') }
    }
    $page = $sheet.PageSetup; $page.PaperSize = 9; $page.CenterFooter = '&A page &P of &N'
  }
  $book.SaveAs((Join-Path $Folder 'empty_pages.xlsx'), 51); $book.ExportAsFixedFormat(0, (Join-Path $Folder 'empty_pages.pdf')); $book.Close($false)
} finally { $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
