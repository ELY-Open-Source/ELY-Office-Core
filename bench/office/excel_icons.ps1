# Print every icon set, one column per set and one row per icon, in several font sizes. Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $out = [IO.StreamWriter]::new((Join-Path $Folder 'icons.tsv'), $false, [Text.UTF8Encoding]::new($false)); $out.NewLine = "`n"
  $book = $excel.Workbooks.Add()
  try {
    $out.WriteLine("build $($excel.Version).$($excel.Build)")
    $sizes = 11, 20, 72
    while ($book.Worksheets.Count -lt $sizes.Count) { [void]$book.Worksheets.Add([Type]::Missing, $book.Worksheets.Item($book.Worksheets.Count)) }
    for ($s = 0; $s -lt $sizes.Count; $s++) {
      $sheet = $book.Worksheets.Item($s + 1); $sheet.Name = "size $($sizes[$s])"
      $sheet.Cells.Font.Name = 'Calibri'; $sheet.Cells.Font.Size = $sizes[$s]
      for ($set = 1; $set -le 20; $set++) {
        $icons = $book.IconSets.Item($set); $count = $icons.Count
        for ($r = 1; $r -le $count; $r++) { $sheet.Cells.Item($r, $set).Value2 = $r }
        $range = $sheet.Range($sheet.Cells.Item(1, $set), $sheet.Cells.Item($count, $set))
        $rule = $range.FormatConditions.AddIconSetCondition(); $rule.IconSet = $icons
        $sheet.Columns.Item($set).ColumnWidth = 12
        $out.WriteLine("$($sizes[$s])`t$set`t$($icons.ID)`t$count`t$($sheet.Cells.Item(1, $set).Left)`t$($sheet.Cells.Item(1, $set).Width)`t$($sheet.Cells.Item(1, $set).Height)")
      }
      $sheet.PageSetup.Orientation = 2; $sheet.PageSetup.Zoom = $false; $sheet.PageSetup.FitToPagesWide = [Math]::Max(1, $s * 2); $sheet.PageSetup.FitToPagesTall = 1
      $sheet.PageSetup.Zoom = 100
    }
    $book.SaveAs((Join-Path $Folder 'icons.xlsx'), 51); $book.ExportAsFixedFormat(0, (Join-Path $Folder 'icons.pdf')); $book.Close($false)
  } finally { $out.Dispose() }
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
