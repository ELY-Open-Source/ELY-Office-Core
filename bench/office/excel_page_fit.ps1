# Where Excel moves a row or column to the next page while the margin grows by one unit of 1/600 inch at a time.
# Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $lines = @("build $($excel.Version).$($excel.Build)", "font`tsize`tscale`tgrid`tunits`trow`tcolumn")
  foreach ($kind in @(@('Arial', 10), @('Calibri', 11))) {
    $book = $excel.Workbooks.Add(); $sheet = $book.Worksheets.Item(1); $font = $book.Styles.Item('Normal').Font; $font.Name = $kind[0]; $font.Size = [double]$kind[1]
    $sheet.Range('A1:AZ300').Value2 = 'x'; $sheet.Range('A1:AZ300').RowHeight = [double]15; $sheet.Range('A:AZ').ColumnWidth = [double]4
    $page = $sheet.PageSetup; $page.PaperSize = 9; $page.TopMargin = [double]54; $page.LeftMargin = [double]54; $page.HeaderMargin = [double]0; $page.FooterMargin = [double]0
    $excel.ActiveWindow.View = 2
    foreach ($grid in $false, $true) { $page.PrintGridlines = $grid
      foreach ($zoom in 100, 75, 60, 130) { $page.Zoom = [int]$zoom
        # A row of 15 points has up to 161 units at these scales, a column more: steps of 4 units find the jump, and 40 single ones follow.
        foreach ($units in 0..44) { $margin = [double](54 + 0.12 * 4 * $units); $page.BottomMargin = $margin; $page.RightMargin = $margin
          $lines += "$($kind[0])`t$($kind[1])`t$zoom`t$grid`t$(4 * $units)`t$($sheet.HPageBreaks.Item(1).Location.Row)`t$($sheet.VPageBreaks.Item(1).Location.Column)" }
      }
    }
    $page.PrintGridlines = $false; $page.BottomMargin = [double]54; $page.RightMargin = [double]54; $page.Zoom = 100
    $book.SaveAs((Join-Path $Folder "page_fit_$($kind[0]).xlsx"), 51); $excel.ActiveWindow.View = 1
    foreach ($zoom in 100, 75, 60, 130) { $page.Zoom = [int]$zoom; $sheet.ExportAsFixedFormat(0, (Join-Path $Folder "page_fit_$($kind[0])-$zoom.pdf"), 0, $false, $false, 1, 1) }
    $book.Close($false)
  }
  [IO.File]::WriteAllLines((Join-Path $Folder 'page_fit.txt'), $lines)
} finally { $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
