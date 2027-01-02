# Printed headings of long areas, several areas, tall rows, repeated titles and fitted pages. Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $book = $excel.Workbooks.Add(); $font = $book.Styles.Item('Normal').Font; $font.Name = 'Arial'; $font.Size = [double]10
  $sheet = $null
  foreach ($name in 'long', 'areas', 'tall', 'titles', 'fit', 'centered', 'plain', 'black') {
    $sheet = if ($sheet) { $book.Worksheets.Add([Type]::Missing, $sheet) } else { $book.Worksheets.Item(1) }
    $sheet.Name = $name; $setup = $sheet.PageSetup; $setup.PrintHeadings = $true; $setup.PrintGridlines = $name -ne 'plain'; $setup.Zoom = 100
    switch ($name) {
      'long' { $sheet.Range('A1:D1100').Formula = 'x'; $setup.PrintArea = 'A1:D1100' }
      'areas' { $sheet.Range('A1:B5').Formula = 'x'; $sheet.Range('A1000:B1005').Formula = 'x'; $setup.PrintArea = 'A1:B5,A1000:B1005' }
      'tall' { $sheet.Range('A1:D4').Formula = 'x'; $sheet.Range('A2').RowHeight = [double]50; $sheet.Range('A3').RowHeight = [double]6; $setup.PrintArea = 'A1:D4'; $sheet.Range('A2').VerticalAlignment = -4160 }
      'titles' { $sheet.Range('A1:P120').Formula = 'x'; $setup.PrintTitleRows = '$1:$2'; $setup.PrintTitleColumns = '$A:$A' }
      'fit' { $sheet.Range('A1:M30').Formula = 'x'; $setup.Zoom = $false; $setup.FitToPagesWide = 1; $setup.FitToPagesTall = 1 }
      'centered' { $sheet.Range('A1:C5').Formula = 'x'; $setup.CenterHorizontally = $true; $setup.CenterVertically = $true }
      'plain' { $sheet.Range('A1:C5').Formula = 'x' }
      'black' { $sheet.Range('A1:C5').Formula = 'x'; $setup.BlackAndWhite = $true }
    }
  }
  $book.SaveAs((Join-Path $Folder 'heading_cases.xlsx'), 51); $book.ExportAsFixedFormat(0, (Join-Path $Folder 'heading_cases.pdf')); $book.Close($false)
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
