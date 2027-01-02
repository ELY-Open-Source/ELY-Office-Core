# Where Excel prints texts of every alignment, with and without wrapping, on sheets of both directions. Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $book = $excel.Workbooks.Add(); $lines = @("sheet`tback`tscale`trow`tfont`tsize`tkind`talign`tindent`twrap")
  $number = 0; $sheet = $null
  foreach ($scale in 100, 63, 130) { foreach ($back in 0, 1) {
    $sheet = if ($number) { $book.Worksheets.Add([Type]::Missing, $sheet) } else { $book.Worksheets.Item(1) }
    $sheet.Name = "S$number"; $sheet.DisplayRightToLeft = [bool]$back; $sheet.PageSetup.Zoom = $scale
    $sheet.Columns.Item(1).ColumnWidth = [double]5; $sheet.Columns.Item(2).ColumnWidth = [double]30; $sheet.Columns.Item(3).ColumnWidth = [double]5
    $row = 0
    foreach ($face in @('Arial', 10), @('Times New Roman', 14)) { foreach ($kind in 'word', 'lines', 'number') {
      # General, left, right, center.
      foreach ($align in 1, -4131, -4152, -4108) { foreach ($indent in 0, 2) { foreach ($wrap in $false, $true) {
        # Excel turns general and centered cells into left ones when they get an indent. Lines need wrapping, and once a sheet
        # from right to left was printed, Excel puts wrapped numbers on the other side.
        if (($indent -and ($align -notin -4131, -4152)) -or ($wrap -and ($kind -eq 'number')) -or ((-not $wrap) -and ($kind -eq 'lines'))) { continue }
        $row++; $cell = $sheet.Cells.Item($row, 2); $cell.Font.Name = $face[0]; $cell.Font.Size = [double]$face[1]
        if ($kind -eq 'number') { $cell.Value2 = [double]1234.5 } else { $cell.Value2 = @{ word = 'hello'; lines = "hello world`nin" }[$kind] }
        $cell.HorizontalAlignment = $align; if ($indent) { $cell.IndentLevel = $indent }; $cell.WrapText = $wrap
        $lines += "$number`t$back`t$scale`t$row`t$($face[0])`t$($face[1])`t$kind`t$align`t$indent`t$wrap"
      } } }
    } }
    $edge = $sheet.Range("B1:B$row").Borders; $edge.LineStyle = 1; $edge.Color = 12632256
    $sheet.Range("B1:B$row").RowHeight = [double]42
    $number++
  } }
  $book.SaveAs((Join-Path $Folder 'align.xlsx'), 51)
  $book.ExportAsFixedFormat(0, (Join-Path $Folder 'align.pdf'))
  $book.Close($false)
  [IO.File]::WriteAllLines((Join-Path $Folder 'align.tsv'), $lines)
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
