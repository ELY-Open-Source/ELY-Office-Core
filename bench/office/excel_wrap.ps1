# Heights that Excel gives to rows with several lines: typed breaks, wrapped words, two fonts, and after opening a file without heights.
# Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $lines = @("build $($excel.Version).$($excel.Build)", "kind`tfamily`tsize`tcount`twidth`theight`ttext")
  $book = $excel.Workbooks.Add(); $sheet = $book.Worksheets.Item(1)
  $font = $book.Styles.Item('Normal').Font; $font.Name = 'Arial'; $font.Size = 10
  $row = 0
  foreach ($family in 'Arial', 'Times New Roman', 'Calibri', 'Verdana', 'Courier New', 'Segoe UI') {
    foreach ($size in 8, 10, 11, 12, 14, 18, 24) {
      foreach ($count in 1..5) {
        $row++; $cell = $sheet.Cells.Item($row, 1)
        $cell.Font.Name = $family; $cell.Font.Size = $size
        $cell.Value2 = ((1..$count | ForEach-Object { 'x' }) -join "`n")
        $lines += "break`t$family`t$size`t$count`t`t$($cell.RowHeight)`t"
      }
    }
  }
  $text = 'The quick brown fox jumps over the lazy dog, and then it runs back home to sleep until the next morning.'
  $sheet = $book.Worksheets.Add(); $row = 0
  $at = 0
  foreach ($width in 6, 9, 12.5, 16, 21.3, 30, 44) { $at++; $sheet.Columns.Item($at).ColumnWidth = [double]$width }
  foreach ($family in 'Arial', 'Times New Roman', 'Calibri', 'Verdana') {
    foreach ($size in 8, 10, 11, 14) {
      foreach ($index in 1..7) {
        $row++; $cell = $sheet.Cells.Item($row, $index)
        $cell.Font.Name = $family; $cell.Font.Size = $size; $cell.WrapText = $true; $cell.Value2 = $text
        $lines += "wrap`t$family`t$size`t`t$($cell.Width)`t$($cell.RowHeight)`t"
      }
    }
  }
  $sheet = $book.Worksheets.Add()
  $mixed = @(@(1, 24, 3, 10), @(1, 24, 4, 10), @(1, 14, 2, 8), @(2, 14, 3, 10), @(1, 36, 2, 11))
  $row = 0
  foreach ($case in $mixed) {
    $row++
    $a = $sheet.Cells.Item($row, 1); $a.Font.Size = $case[1]; $a.Value2 = ((1..$case[0] | ForEach-Object { 'x' }) -join "`n")
    $b = $sheet.Cells.Item($row, 2); $b.Font.Size = $case[3]; $b.Value2 = ((1..$case[2] | ForEach-Object { 'x' }) -join "`n")
    $lines += "mixed`t$($case -join ' ')`t`t`t`t$($a.RowHeight)`t"
  }
  # What changes an automatic height later.
  $row++; $c = $sheet.Cells.Item($row, 1); $c.Value2 = "x`nx`nx"; $c.Value2 = 'x'; $lines += "state`tshortened`t`t`t`t$($c.RowHeight)`t"
  $row++; $c = $sheet.Cells.Item($row, 1); $c.Value2 = "x`nx`nx"; $c.WrapText = $false; $lines += "state`tunwrapped`t`t`t`t$($c.RowHeight)`t"
  $row++; $c = $sheet.Cells.Item($row, 1); $c.Value2 = "x`nx`nx"; $c.ClearContents() | Out-Null; $lines += "state`tcleared`t`t`t`t$($c.RowHeight)`t"
  $row++; $c = $sheet.Cells.Item($row, 1); $sheet.Rows.Item($row).RowHeight = [double]20; $c.Value2 = "x`nx`nx"; $lines += "state`tfixed`t`t`t`t$($c.RowHeight)`t"
  $row++; $c = $sheet.Cells.Item($row, 1); $c.WrapText = $true; $c.Value2 = $text; $before = $c.RowHeight; $sheet.Columns.Item(1).ColumnWidth = [double]30; $lines += "state`twidened $before`t`t`t`t$($c.RowHeight)`t"
  $row++; $c = $sheet.Cells.Item($row, 1); $c.Value2 = "x`nx`nx"; $c.Font.Size = 20; $lines += "state`tenlarged`t`t`t`t$($c.RowHeight)`t"
  $row++; $c = $sheet.Range("A${row}:A$($row + 1)"); $c.Merge(); $c.Cells.Item(1, 1).Value2 = "x`nx`nx"; $lines += "state`tmerged down`t`t`t`t$($c.Rows.Item(1).RowHeight)`t"; $row++
  $row++; $c = $sheet.Range("A${row}:B$row"); $c.Merge(); $c.Cells.Item(1, 1).Value2 = "x`nx`nx"; $lines += "state`tmerged across`t`t`t`t$($c.RowHeight)`t"
  $book.SaveAs((Join-Path $Folder 'wrap.xlsx'), 51); $book.Close($false)
  # The same book without any stored height.
  $bare = Join-Path $Folder 'bare.xlsx'; Copy-Item (Join-Path $Folder 'wrap.xlsx') $bare -Force
  Add-Type -AssemblyName System.IO.Compression.FileSystem
  $zip = [IO.Compression.ZipFile]::Open($bare, 'Update')
  foreach ($entry in @($zip.Entries | Where-Object FullName -like 'xl/worksheets/sheet*.xml')) {
    $name = $entry.FullName
    $reader = [IO.StreamReader]::new($entry.Open()); $xml = $reader.ReadToEnd(); $reader.Dispose(); $entry.Delete()
    $xml = $xml -replace ' ht="[^"]*"', '' -replace ' customHeight="1"', ''
    $writer = [IO.StreamWriter]::new($zip.CreateEntry($name).Open()); $writer.Write($xml); $writer.Dispose()
  }
  $zip.Dispose()
  $book = $excel.Workbooks.Open($bare)
  foreach ($sheet in $book.Worksheets) { foreach ($r in 1..$sheet.UsedRange.Rows.Count) { $lines += "bare`t$($sheet.Index)`t`t$r`t`t$($sheet.Rows.Item($r).RowHeight)`t" } }
  $book.Close($false)
  [IO.File]::WriteAllLines((Join-Path $Folder 'wrap.tsv'), $lines)
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
