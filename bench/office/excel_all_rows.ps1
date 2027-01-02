# The height that Excel gives a row for one cell in every installed font and nine sizes. Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$families = [System.Drawing.Text.InstalledFontCollection]::new().Families.Name | Where-Object { $_ }
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $lines = @("build $($excel.Version).$($excel.Build)", "font`tsize`theight"); $count = 0
  foreach ($family in $families) {
    # A workbook holds only some hundred fonts.
    if ($count % 30 -eq 0) {
      if ($book) { $book.Close($false) }
      $book = $excel.Workbooks.Add(); $sheet = $book.Worksheets.Item(1); $font = $book.Styles.Item('Normal').Font; $font.Name = 'Arial'; $font.Size = [double]10; $row = 0
    }
    $count++
    foreach ($size in 8, 9, 10, 11, 12, 14, 18, 24, 36) {
      $row++; $cell = $sheet.Cells.Item($row, 1); $cell.Formula = 'Hg'; $cell.Font.Name = $family
      # A bitmap font has only some of the sizes.
      try { $cell.Font.Size = [double]$size } catch { continue }
      $lines += "$family`t$size`t$($sheet.Rows.Item($row).RowHeight)"
    }
  }
  [IO.File]::WriteAllLines((Join-Path $Folder 'all_rows.txt'), $lines); $book.Close($false)
} finally { $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
