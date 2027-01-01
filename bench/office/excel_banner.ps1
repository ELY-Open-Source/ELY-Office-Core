# The font of headers, footers and printed row and column headings under different Normal styles. Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
# name, family, size, bold, italic, color, zoom, scaled with the sheet
$cases = @(
  @('arial', 'Arial', 11, $false, $false, 0, 100, $true),
  @('courier', 'Courier New', 16, $false, $false, 0, 100, $true),
  @('times', 'Times New Roman', 9, $true, $true, 255, 100, $true),
  @('large', 'Arial', 24, $true, $false, 0, 100, $true),
  @('half', 'Arial', 16, $false, $false, 0, 50, $true),
  @('fixed', 'Arial', 16, $false, $false, 0, 50, $false)
)
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $lines = @("build $($excel.Version).$($excel.Build)")
  foreach ($case in $cases) {
    $name, $family, $size, $bold, $italic, $color, $zoom, $scaled = $case
    $book = $excel.Workbooks.Add(); $sheet = $book.Worksheets.Item(1)
    try {
      $font = $book.Styles.Item('Normal').Font
      $font.Name = $family; $font.Size = $size; $font.Bold = $bold; $font.Italic = $italic; $font.Color = $color
      $sheet.Range('A1').Value2 = 'cell'; $sheet.Range('B2').Value2 = 'own'
      $sheet.Range('B2').Font.Name = 'Verdana'; $sheet.Range('B2').Font.Size = 13
      $setup = $sheet.PageSetup
      $setup.LeftHeader = 'plain'; $setup.CenterHeader = '&8small'; $setup.RightHeader = '&"Verdana,Bold"named'
      $setup.LeftFooter = 'foot'; $setup.CenterFooter = '&Bbold'; $setup.RightFooter = '&"-,Italic"dash'
      $setup.PrintHeadings = $true; $setup.Zoom = $zoom; $setup.ScaleWithDocHeaderFooter = $scaled
      $file = Join-Path $Folder $name
      $book.ExportAsFixedFormat(0, "$file.pdf"); $book.SaveAs("$file.xlsx", 51)
      $lines += $name
    } catch { $lines += "$name`tfailed $($_.Exception.Message)" }
    $book.Close($false)
  }
  [IO.File]::WriteAllLines((Join-Path $Folder 'banner.tsv'), $lines)
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
