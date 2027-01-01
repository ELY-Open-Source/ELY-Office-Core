# List the font, fill and style of every used cell in column A as Excel sees them, and of each character when they differ.
# Run through .tools/office.py.
param([Parameter(Mandatory)][string]$In, [Parameter(Mandatory)][string]$Out)
$ErrorActionPreference = 'Stop'
function Show-Color($Value) { if ($Value -is [DBNull]) { 'mixed' } else { $v = [int]$Value; '{0:X2}{1:X2}{2:X2}' -f ($v -band 255), (($v -shr 8) -band 255), (($v -shr 16) -band 255) } }
function Show-Font($Font) {
  $parts = foreach ($key in 'Name', 'Size', 'Bold', 'Italic', 'Underline', 'Strikethrough', 'Superscript', 'Subscript') {
    $value = $Font.$key; if ($value -is [DBNull]) { 'mixed' } else { [string]::Format([cultureinfo]::InvariantCulture, '{0}', $value) }
  }
  ($parts + (Show-Color $Font.Color)) -join "`t"
}
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $book = $excel.Workbooks.Open($In, 0, $true, 5, '', '', $true, 2, ',', $false, $false, 0, $false, $false, 0)
  $to = [IO.StreamWriter]::new($Out, $false, [Text.UTF8Encoding]::new($false)); $to.NewLine = "`n"
  try {
    $to.WriteLine("build $($excel.Version).$($excel.Build)")
    $sheet = $book.Worksheets.Item(1)
    for ($row = 1; $row -le $sheet.UsedRange.Rows.Count; $row++) {
      $cell = $sheet.Cells.Item($row, 1)
      $font = Show-Font $cell.Font
      $to.WriteLine("$row`tcell`t$font`t$($cell.Interior.Pattern)`t$(Show-Color $cell.Interior.Color)`t$($cell.Style.Name)")
      if ($font.Contains('mixed')) {
        foreach ($at in 1, 3) { $to.WriteLine("$row`tchar $at`t$(Show-Font $cell.Characters($at, 1).Font)") }
      }
    }
  } finally { $to.Dispose() }
  $book.Close($false)
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
