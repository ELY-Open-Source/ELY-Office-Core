# What Excel accepts on a protected sheet besides typing. Copies go straight to their target, so the clipboard stays untouched.
# Writes default.xlsx, all.xlsx and keyed.xlsx, each with the untouched sheets Plain, Styled and Free, and edits.tsv: options, action, accepted|refused, then the cells A1:D4 as formula, lock and formats.
param([string]$Out)
$ErrorActionPreference = 'Stop'
$lines = [Collections.Generic.List[string]]::new(); $missing = [Type]::Missing
$actions = [ordered]@{
  'copy locked to open'        = { param($s, $d) [void]$s.Range('C1').Copy($s.Range('A1')) }
  'copy open to open'          = { param($s, $d) [void]$s.Range('A1').Copy($s.Range('B1')) }
  'copy open to locked'        = { param($s, $d) [void]$s.Range('A1').Copy($s.Range('C1')) }
  'copy to open and locked'    = { param($s, $d) [void]$s.Range('A1:A2').Copy($s.Range('B1:C2')) }
  'copy free sheet to open'    = { param($s, $d) [void]$d.Range('A1').Copy($s.Range('A1')) }
  'copy free sheet to locked'  = { param($s, $d) [void]$d.Range('A1').Copy($s.Range('C1')) }
  'cut open to open'           = { param($s, $d) [void]$s.Range('A1').Cut($s.Range('B2')) }
  'cut locked to open'         = { param($s, $d) [void]$s.Range('C1').Cut($s.Range('A1')) }
  'cut open to locked'         = { param($s, $d) [void]$s.Range('A1').Cut($s.Range('C1')) }
  'fill open from open'        = { param($s, $d) [void]$s.Range('A1:A2').AutoFill($s.Range('A1:A4'), 0) }
  'fill right into locked'     = { param($s, $d) [void]$s.Range('B1:B2').AutoFill($s.Range('B1:C2'), 0) }
  'fill down open'             = { param($s, $d) [void]$s.Range('A1:B4').FillDown() }
  'fill down open and locked'  = { param($s, $d) [void]$s.Range('A1:C4').FillDown() }
  'sort open'                  = { param($s, $d) [void]$s.Range('A1:B4').Sort($s.Range('A1'), 2) }
  'sort open and locked'       = { param($s, $d) [void]$s.Range('A1:C4').Sort($s.Range('A1'), 2) }
  'clear open'                 = { param($s, $d) [void]$s.Range('A1:B2').ClearContents() }
  'clear open and locked'      = { param($s, $d) [void]$s.Range('B1:C2').ClearContents() }
  'clear empty locked'         = { param($s, $d) [void]$s.Range('D3:D4').ClearContents() }
  'write open and locked'      = { param($s, $d) $s.Range('B1:C1').Value2 = 9 }
  'replace open and locked'    = { param($s, $d) [void]$s.Range('A1:C4').Replace('1', '7', 2) }
  'bold open'                  = { param($s, $d) $s.Range('A1').Font.Bold = $true }
  'bold locked'                = { param($s, $d) $s.Range('C1').Font.Bold = $true }
  'styled copy'                = { param($s, $d) [void]$s.Range('A1').Copy($s.Range('B2')) }
  'styled cut'                 = { param($s, $d) [void]$s.Range('A1').Cut($s.Range('B2')) }
  'styled cut free sheet'      = { param($s, $d) [void]$d.Range('A1').Cut($s.Range('B2')); $d.Range('A2').Copy($d.Range('A1')) }
  'styled cut to free sheet'   = { param($s, $d) [void]$s.Range('A1').Cut($d.Range('C1')); $script:note = "$($d.Range('C1').Formula)|$($d.Range('C1').Locked)|$($d.Range('C1').Font.Bold)" }
  'styled copy to free sheet'  = { param($s, $d) [void]$s.Range('C1').Copy($d.Range('C2')); $script:note = "$($d.Range('C2').Formula)|$($d.Range('C2').Locked)|$($d.Range('C2').Font.Bold)" }
  'styled fill'                = { param($s, $d) [void]$s.Range('A1:A2').AutoFill($s.Range('A1:A4'), 0) }
  'styled fill down'           = { param($s, $d) [void]$s.Range('A1:A4').FillDown() }
  'styled sort'                = { param($s, $d) [void]$s.Range('A1:B4').Sort($s.Range('A1'), 2) }
  'copy merged to open'        = { param($s, $d) [void]$d.Range('E1:F1').Copy($s.Range('A3')) }
  'insert row'                 = { param($s, $d) [void]$s.Rows.Item(2).Insert() }
  'delete locked row'          = { param($s, $d) [void]$s.Rows.Item(2).Delete() }
  'insert column'              = { param($s, $d) [void]$s.Columns.Item(2).Insert() }
}
function Fill($s, $styled) {
  $s.Range('A1:B4').Locked = $false
  $s.Range('A1').Formula = '1'; $s.Range('A2').Formula = '2'; $s.Range('A3').Formula = '4'; $s.Range('A4').Formula = '3'
  $s.Range('B1').Formula = '=A1*10'; $s.Range('B2').Formula = 'b'; $s.Range('B3').Formula = 'c'; $s.Range('B4').Formula = 'd'
  $s.Range('C1').Formula = '=A1+100'; $s.Range('C2').Formula = '21'; $s.Range('C3').Formula = '31'; $s.Range('C4').Formula = '41'
  if ($styled) { $s.Range('A1').Font.Bold = $true; $s.Range('A1').Interior.Color = 255; $s.Range('A1').NumberFormat = '0.00' }
}
function Free($d) {
  $d.Name = 'Free'; $d.Range('A1').Formula = '5'; $d.Range('A1').Font.Bold = $true; $d.Range('A1').Interior.Color = 255; $d.Range('A1').NumberFormat = '0.00'; $d.Range('A1').WrapText = $true; $d.Range('A1').FormulaHidden = $true; $d.Range('A1').Copy($d.Range('A2')); $d.Range('E1').Formula = '8'; $d.Range('E1:F1').Merge()
}
function Guard($s, $options) {
  if ($options -eq 'default') { $s.Protect() } elseif ($options -eq 'keyed') { $s.Protect('eoc') } else { $s.Protect($missing, $true, $true, $true, $false, $true, $true, $true, $true, $true, $true, $true, $true, $true, $true, $true) }
}
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.AskToUpdateLinks = $false; $excel.EnableEvents = $false
  $book = $excel.Workbooks.Add(); $book.RemovePersonalInformation = $true
  $d = $book.Worksheets.Item(1); Free $d
  foreach ($options in 'default', 'all', 'keyed') {
    foreach ($action in $actions.Keys) {
      $s = $book.Worksheets.Add()
      Fill $s ($action -like 'styled*')
      $note = ''
      Guard $s $options
      try { & $actions[$action] $s $d; $result = 'accepted' } catch { $result = 'refused' }
      $cells = foreach ($cell in $s.Range('A1:D4').Cells) { "$($cell.Formula)$(if ($cell.Locked) { '|locked' } else { '|open' })$(if ($cell.Font.Bold) { '|bold' })$(if ($cell.Interior.Color -eq 255) { '|red' })$(if ($cell.NumberFormat -ne 'General') { '|' + $cell.NumberFormat })$(if ($cell.WrapText) { '|wrap' })$(if ($cell.FormulaHidden) { '|hidden' })" }
      $lines.Add("$options`t$action`t$result`t$($cells -join "`t")$(if ($note) { "`t$note" })")
      if ($options -eq 'keyed') { $s.Unprotect('eoc') } else { $s.Unprotect() }; $s.Delete()
    }
  }
  $book.Close($false)
  foreach ($options in 'default', 'all', 'keyed') {
    $book = $excel.Workbooks.Add(); $book.RemovePersonalInformation = $true
    $d = $book.Worksheets.Item(1); Free $d
    foreach ($name in 'Plain', 'Styled') { $s = $book.Worksheets.Add(); $s.Name = $name; Fill $s ($name -eq 'Styled'); Guard $s $options }
    $book.SaveAs((Join-Path $Out "$options.xlsx"), 51); $book.Close($false)
  }
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
[IO.File]::WriteAllLines((Join-Path $Out 'edits.tsv'), $lines)
