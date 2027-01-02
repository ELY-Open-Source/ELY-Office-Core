# What Ctrl+D, Ctrl+R (FillDown, FillRight) and dragging (AutoFill) take along in Excel. Each case is one worksheet. before.xlsx and
# after.xlsx hold it on both sides of the fill, and $Out names the filled range, whether anything happened, and the cells of A1:D6.
param([string]$Out, [string]$Folder)
$ErrorActionPreference = 'Stop'
$result = [Collections.Generic.List[string]]::new()
$excel = New-Object -ComObject Excel.Application
function Edge($c, $i) { $b = $c.Borders.Item($i); if ($b.LineStyle -eq -4142) { '-' } else { "$($b.LineStyle)/$($b.Weight)/$($b.Color)" } }
function State($c) {
  $s = @()
  if ($c.HasFormula) { $s += "f=$($c.Formula)" } elseif ($null -ne $c.Value2) { $s += "v=$($c.Value2)" }
  $f = $c.Font
  if ($f.Bold -eq $true) { $s += 'bold' } elseif ($f.Bold -isnot [bool]) { $s += 'bold=mixed' }
  if ($f.Italic -eq $true) { $s += 'italic' }
  if ($f.Underline -ne -4142) { $s += "underline=$($f.Underline)" }
  if ($f.Strikethrough -eq $true) { $s += 'strike' }
  if ($f.Name -ne $script:name) { $s += "font=$($f.Name)" }
  if ($f.Size -ne $script:size) { $s += "size=$($f.Size)" }
  if ($f.Color -ne 0) { $s += "color=$($f.Color)" }
  if ($c.Interior.Pattern -ne -4142) { $s += "fill=$($c.Interior.Pattern)/$($c.Interior.Color)" }
  $e = (7, 8, 10, 9, 5, 6 | ForEach-Object { Edge $c $_ }) -join ','; if ($e -ne '-,-,-,-,-,-') { $s += "borders(l,t,r,b,d,u)=$e" }
  if ($c.HorizontalAlignment -ne 1) { $s += "h=$($c.HorizontalAlignment)" }
  if ($c.VerticalAlignment -ne -4107) { $s += "v=$($c.VerticalAlignment)" }
  if ($c.IndentLevel) { $s += "indent=$($c.IndentLevel)" }
  if ($c.Orientation -ne -4128) { $s += "turn=$($c.Orientation)" }
  if ($c.ShrinkToFit -eq $true) { $s += 'shrink' }
  if ($c.WrapText -eq $true) { $s += 'wrap' }
  if ($c.NumberFormat -ne 'General') { $s += "number=$($c.NumberFormat)" }
  if (-not $c.Locked) { $s += 'open' }
  if ($c.FormulaHidden) { $s += 'hidden' }
  if ($c.MergeCells) { $s += "merge=$($c.MergeArea.Address($false, $false))" }
  if ($null -ne $c.CommentThreaded) { $s += "thread=$($c.CommentThreaded.Text())" } elseif ($null -ne $c.Comment) { $s += "note=$($c.Comment.Text())" }
  if ($c.Hyperlinks.Count) { $s += "link=$($c.Hyperlinks.Item(1).SubAddress)" }
  $check = $null; try { $check = $c.Validation.Type } catch { }; if ($null -ne $check) { $s += "validation=$check/$($c.Validation.Formula1)" }
  for ($i = 1; $i -le $c.FormatConditions.Count; $i++) { $r = $c.FormatConditions.Item($i); $s += "rule=$($r.Formula1)@$($r.AppliesTo.Address($false, $false))" }
  $s -join '|'
}
function Dress($c) {
  $c.Font.Bold = $true; $c.Font.Italic = $true; $c.Font.Underline = 2; $c.Font.Strikethrough = $true; $c.Font.Name = 'Courier New'; $c.Font.Size = 14; $c.Font.Color = 255
  $c.Interior.Color = 65535; $c.HorizontalAlignment = -4131; $c.VerticalAlignment = -4160; $c.IndentLevel = 2; $c.WrapText = $true; $c.NumberFormat = '0.00'; $c.Locked = $false; $c.FormulaHidden = $true
  foreach ($i in 7, 8, 9, 10, 5) { $b = $c.Borders.Item($i); $b.LineStyle = 1; $b.Weight = 2; $b.Color = 16711680 }
}
# Every option but the two that concern objects is open. The call goes by name, because PowerShell cannot pass all sixteen in order.
function Free($s, [switch]$FormatsOnly) {
  $names = if ($FormatsOnly) { 'DrawingObjects', 'Contents', 'Scenarios', 'AllowFormattingCells' } else { 'DrawingObjects', 'Contents', 'Scenarios', 'AllowFormattingCells', 'AllowFormattingColumns', 'AllowFormattingRows', 'AllowInsertingColumns', 'AllowInsertingRows',
    'AllowInsertingHyperlinks', 'AllowDeletingColumns', 'AllowDeletingRows', 'AllowSorting', 'AllowFiltering', 'AllowUsingPivotTables' }
  [void]$s.GetType().InvokeMember('Protect', [Reflection.BindingFlags]::InvokeMethod, $null, $s, [object[]](@($true) * $names.Count), $null, $null, [string[]]$names)
}
function Rule($c, [string]$f) { [void]$c.FormatConditions.Add(2, [Type]::Missing, $f) }
$cases = [ordered]@{
  'look down' = 'A1:A4', 'Down', { $s.Range('A1').Value2 = 1.5; Dress $s.Range('A1'); $s.Range('A3').Value2 = 9; $s.Range('A3').Font.Italic = $true; $s.Range('A3').Interior.Color = 255 }
  'look right' = 'A1:C1', 'Right', { $s.Range('A1').Value2 = 1.5; Dress $s.Range('A1') }
  'plain over look' = 'A1:A4', 'Down', { $s.Range('A1').Value2 = 1; Dress $s.Range('A3'); $s.Range('A3').Value2 = 9 }
  'blank with look' = 'A1:A3', 'Down', { Dress $s.Range('A1'); $s.Range('A2').Value2 = 7 }
  'blank over look' = 'A1:A3', 'Down', { Dress $s.Range('A2'); $s.Range('A2').Value2 = 7 }
  'series stays copy' = 'A1:C3', 'Down', { $s.Range('A1').Value2 = 'Mon'; $s.Range('B1').Value2 = 'Item 1'; $s.Range('C1').Value2 = 45000; $s.Range('C1').NumberFormat = 'yyyy-mm-dd' }
  'several source rows' = 'A1:A5', 'Down', { $s.Range('A1').Value2 = 1; $s.Range('A2').Value2 = 2; $s.Range('A2').Font.Bold = $true }
  'one row takes above' = 'A2', 'Down', { $s.Range('A1').Value2 = 1; $s.Range('A1').Font.Bold = $true }
  'rich text' = 'A1:A3', 'Down', { $s.Range('A1').Value2 = 'abcd'; $s.Range('A1').Characters(1, 2).Font.Bold = $true }
  'merge across, down' = 'A1:B4', 'Down', { $s.Range('A1').Value2 = 1; $s.Range('A1:B1').Merge(); $s.Range('A1').Font.Bold = $true; $s.Range('B3').Value2 = 9 }
  'merge tall, down' = 'A1:A6', 'Down', { $s.Range('A1').Value2 = 1; $s.Range('A1:A2').Merge(); $s.Range('A4').Value2 = 9 }
  'merge tall, right' = 'A1:C2', 'Right', { $s.Range('A1').Value2 = 1; $s.Range('A1:A2').Merge(); $s.Range('C2').Value2 = 9 }
  'merge wide, right' = 'A1:D1', 'Right', { $s.Range('A1').Value2 = 1; $s.Range('A1:B1').Merge() }
  'target merged across' = 'A1:B4', 'Down', { $s.Range('A1').Value2 = 1; $s.Range('B1').Value2 = 2; $s.Range('A3').Value2 = 9; $s.Range('A3:B3').Merge() }
  'target merged tall' = 'A1:A5', 'Down', { $s.Range('A1').Value2 = 1; $s.Range('A3').Value2 = 9; $s.Range('A3:A4').Merge() }
  'target merge cut' = 'A1:A4', 'Down', { $s.Range('A1').Value2 = 1; $s.Range('A3').Value2 = 9; $s.Range('A3:B3').Merge() }
  'note' = 'A1:A4', 'Down', { $s.Range('A1').Value2 = 1; [void]$s.Range('A1').AddComment('first'); [void]$s.Range('A3').AddComment('third') }
  'link' = 'A1:A4', 'Down', { $s.Range('A1').Value2 = 'go'; [void]$s.Hyperlinks.Add($s.Range('A1'), '', "D1"); [void]$s.Hyperlinks.Add($s.Range('A3'), '', "D2") }
  'plain over link' = 'A1:A4', 'Down', { $s.Range('A1').Value2 = 'go'; [void]$s.Hyperlinks.Add($s.Range('A3'), '', "D2") }
  'validation' = 'A1:A4', 'Down', { $s.Range('A1').Value2 = 1; [void]$s.Range('A1').Validation.Add(7, 1, 1, '=A1>0'); [void]$s.Range('A3').Validation.Add(7, 1, 1, '=A3>5') }
  'plain over validation' = 'A1:A4', 'Down', { $s.Range('A1').Value2 = 1; [void]$s.Range('A3').Validation.Add(7, 1, 1, '=A3>5') }
  'rule' = 'A1:A4', 'Down', { $s.Range('A1').Value2 = 1; Rule $s.Range('A1') '=A1>0'; Rule $s.Range('A3') '=A3>5' }
  'plain over rule' = 'A1:A4', 'Down', { $s.Range('A1').Value2 = 1; Rule $s.Range('A3') '=A3>5' }
  'locked default' = 'A1:A4', 'Down', { $s.Range('A1:A4').Locked = $false; $s.Range('A1').Value2 = 1; Dress $s.Range('A1'); $s.Range('A3').Font.Italic = $true; $s.Protect() }
  'locked formats free' = 'A1:A4', 'Down', { $s.Range('A2:A4').Locked = $false; $s.Range('A1').Value2 = 1; Dress $s.Range('A1'); $s.Range('A1').Locked = $true; Free $s }
  'locked with note and rule' = 'A1:A3', 'Down', { $s.Range('A1:A4').Locked = $false; $s.Range('A1').Value2 = 1; [void]$s.Range('A1').AddComment('first'); Rule $s.Range('A1') '=A1>0'; [void]$s.Range('A1').Validation.Add(7, 1, 1, '=A1>0'); $s.Protect() }
  'target merged alike' = 'A1:B4', 'Down', { $s.Range('A1').Value2 = 1; $s.Range('A1:B1').Merge(); $s.Range('A3').Value2 = 9; $s.Range('A3:B3').Merge() }
  'target merged across two' = 'A1:B5', 'Down', { $s.Range('A1').Value2 = 1; $s.Range('A1:B1').Merge(); $s.Range('A3').Value2 = 9; $s.Range('A3:B4').Merge() }
  'merge tall, cut at end' = 'A1:A5', 'Down', { $s.Range('A1').Value2 = 1; $s.Range('A1:A2').Merge() }
  'merge tall beside plain' = 'A1:B6', 'Down', { $s.Range('A1').Value2 = 1; $s.Range('A1:A2').Merge(); $s.Range('B1').Value2 = 5; $s.Range('B2').Value2 = 6 }
  'source merge cut' = 'A1:A4', 'Down', { $s.Range('A1').Value2 = 1; $s.Range('A1:B1').Merge() }
  'merge with look, rule, link' = 'A1:B3', 'Down', { $s.Range('A1').Value2 = 'go'; $s.Range('A1:B1').Merge(); [void]$s.Hyperlinks.Add($s.Range('A1:B1'), '', 'D1'); Dress $s.Range('A1:B1'); Rule $s.Range('A1:B1') '=$A1>0' }
  'blank with link' = 'A1:A3', 'Down', { [void]$s.Hyperlinks.Add($s.Range('A1'), '', 'D1', '', 'go'); [void]$s.Range('A1').ClearContents() }
  'link over several cells' = 'A1:A4', 'Down', { $s.Range('A1:B1').Value2 = 'go'; [void]$s.Hyperlinks.Add($s.Range('A1:B1'), '', 'D1'); [void]$s.Hyperlinks.Add($s.Range('A3:B3'), '', 'D2') }
  'formula' = 'A1:A3', 'Down', { $s.Range('D1').Value2 = 3; $s.Range('A1').Formula = '=D1*2'; Dress $s.Range('A1') }
  'locked with link' = 'A1:A4', 'Down', { $s.Range('A1:A4').Locked = $false; $s.Range('A1').Value2 = 'go'; [void]$s.Hyperlinks.Add($s.Range('A1'), '', 'D1'); $s.Range('A1').Locked = $false; [void]$s.Hyperlinks.Add($s.Range('A3'), '', 'D2'); $s.Range('A3').Locked = $false; $s.Protect() }
  'locked, all over rule' = 'A1:A4', 'Down', { $s.Range('A1:A4').Locked = $false; $s.Range('A1').Value2 = 1; Rule $s.Range('A3') '=A3>5'; [void]$s.Range('A3').Validation.Add(7, 1, 1, '=A3>5'); $s.Protect() }
  'locked free, note, rule, link' = 'A1:A3', 'Down', { $s.Range('A1:A4').Locked = $false; $s.Range('A1').Value2 = 'go'; [void]$s.Range('A1').AddComment('first'); Rule $s.Range('A1') '=A1>0'; [void]$s.Range('A1').Validation.Add(7, 1, 1, '=A1>0'); [void]$s.Hyperlinks.Add($s.Range('A1'), '', 'D1'); $s.Range('A1').Locked = $false; Free $s }
  'locked free, merge' = 'A1:B3', 'Down', { $s.Range('A1:B4').Locked = $false; $s.Range('A1').Value2 = 1; $s.Range('A1:B1').Merge(); Free $s }
  'locked merge' = 'A1:B3', 'Down', { $s.Range('A1:B4').Locked = $false; $s.Range('A1').Value2 = 1; $s.Range('A1:B1').Merge(); $s.Protect() }
  'locked free, rule' = 'A1:A3', 'Down', { $s.Range('A1:A4').Locked = $false; $s.Range('A1').Value2 = 1; Rule $s.Range('A1') '=A1>0'; Free $s }
  'locked free, validation' = 'A1:A3', 'Down', { $s.Range('A1:A4').Locked = $false; $s.Range('A1').Value2 = 1; [void]$s.Range('A1').Validation.Add(7, 1, 1, '=A1>0'); Free $s }
  'locked free, link' = 'A1:A3', 'Down', { $s.Range('A1').Value2 = 'go'; [void]$s.Hyperlinks.Add($s.Range('A1'), '', 'D1'); $s.Range('A1:A4').Locked = $false; Free $s }
  'locked free, note' = 'A1:A3', 'Down', { $s.Range('A1:A4').Locked = $false; $s.Range('A1').Value2 = 1; [void]$s.Range('A1').AddComment('first'); Free $s }
  'locked free, over rule' = 'A1:A4', 'Down', { $s.Range('A1:A4').Locked = $false; $s.Range('A1').Value2 = 1; Rule $s.Range('A3') '=A3>5'; Free $s }
  'locked free, over validation' = 'A1:A4', 'Down', { $s.Range('A1:A4').Locked = $false; $s.Range('A1').Value2 = 1; [void]$s.Range('A3').Validation.Add(7, 1, 1, '=A3>5'); Free $s }
  'locked free, over link' = 'A1:A4', 'Down', { $s.Range('A1').Value2 = 'go'; [void]$s.Hyperlinks.Add($s.Range('A3'), '', 'D2'); $s.Range('A1:A4').Locked = $false; Free $s }
  'formats only, link' = 'A1:A4', 'Down', { $s.Range('A1').Value2 = 'go'; [void]$s.Hyperlinks.Add($s.Range('A1'), '', 'D1'); [void]$s.Hyperlinks.Add($s.Range('A3'), '', 'D2'); $s.Range('A1:A4').Locked = $false; Free $s -FormatsOnly }
  'formats only, rule' = 'A1:A4', 'Down', { $s.Range('A1:A4').Locked = $false; $s.Range('A1').Value2 = 1; Rule $s.Range('A1') '=A1>0'; Rule $s.Range('A3') '=A3>5'; Free $s -FormatsOnly }
  'formats only, merge' = 'A1:B3', 'Down', { $s.Range('A1:B4').Locked = $false; $s.Range('A1').Value2 = 1; $s.Range('A1:B1').Merge(); Free $s -FormatsOnly }
  'drag link' = 'A1:A4', 'Drag', { $s.Range('A1').Value2 = 'go'; [void]$s.Hyperlinks.Add($s.Range('A1'), '', 'D1'); [void]$s.Hyperlinks.Add($s.Range('A3'), '', 'D2') }
  'drag merge' = 'A1:A6', 'Drag', { $s.Range('A1').Value2 = 1; $s.Range('A1:A2').Merge(); Dress $s.Range('A1:A2') }
  'drag look' = 'A1:A4', 'Drag', { $s.Range('A1').Value2 = 'Mon'; Dress $s.Range('A1') }
  'drag blank with look' = 'A1:A3', 'Drag', { Dress $s.Range('A1'); $s.Range('A2').Value2 = 7 }
}
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.EnableEvents = $false; $excel.ScreenUpdating = $false; $excel.AutomationSecurity = 3
  $book = $excel.Workbooks.Add(); $name = $book.Styles.Item('Normal').Font.Name; $size = $book.Styles.Item('Normal').Font.Size
  $result.Add("version`t`t$($excel.Version).$($excel.Build)")
  while ($book.Worksheets.Count -gt 1) { $book.Worksheets.Item(2).Delete() }
  $sheets = @{}; $n = 0
  foreach ($case in $cases.GetEnumerator()) {
    $n++; $s = if ($n -eq 1) { $book.Worksheets.Item(1) } else { $book.Worksheets.Add([Type]::Missing, $book.Worksheets.Item($book.Worksheets.Count)) }
    $s.Name = "C$n"; $sheets[$case.Key] = $s; & $case.Value[2]
  }
  function Look($s) { ($s.Range('A1:D6').Cells | ForEach-Object { "$($_.Address($false, $false))`t$(State $_)" }) -join "`n" }
  function Store($file) {
    # Notes hold the name of their author, so the workbooks go without them.
    $copy = Join-Path ([IO.Path]::GetTempPath()) "eoc-fill-$([guid]::NewGuid()).xlsx"; $book.SaveCopyAs($copy); $own = $excel.Workbooks.Open($copy)
    foreach ($s in $own.Worksheets) { $was = $s.ProtectContents; $free = $was -and $s.Protection.AllowFormattingCells; if ($was -and $s.Comments.Count) { $s.Unprotect() }; foreach ($c in @($s.Comments)) { $c.Delete() }
      if ($was -and -not $s.ProtectContents) { if ($free) { Free $s } else { $s.Protect() } } }
    $own.RemovePersonalInformation = $true; $own.Worksheets.Item(1).Activate(); $own.SaveAs((Join-Path $Folder $file), 51); $own.Close($false); Remove-Item $copy
  }
  $before = @{}; foreach ($name2 in $cases.Keys) { $before[$name2] = Look $sheets[$name2] }
  Store 'before.xlsx'
  foreach ($case in $cases.GetEnumerator()) {
    $s = $sheets[$case.Key]; $area = $s.Range($case.Value[0]); $failed = $false
    try {
      switch ($case.Value[1]) { 'Down' { [void]$area.FillDown() } 'Right' { [void]$area.FillRight() } 'Drag' { [void]$s.Range($(if ($s.Range('A1').MergeCells) { 'A1:A2' } else { 'A1' })).AutoFill($area, 0) } }
    } catch { $failed = $true }
    $now = Look $s; $answer = if ($failed -or $now -eq $before[$case.Key]) { 'refused' } else { 'accepted' }
    $result.Add("case`t$($s.Name)`t$($case.Key)`t$($case.Value[1])`t$($case.Value[0])`t$answer")
    foreach ($line in $now.Split("`n")) { if (-not $line.EndsWith("`t")) { $result.Add($line) } }
  }
  Store 'after.xlsx'
  # A thread leaves a list of persons in its workbook, so it gets one that is not kept.
  $other = $excel.Workbooks.Add(); $s = $other.Worksheets.Item(1); $s.Range('A1').Value2 = 1; [void]$s.Range('A1').AddCommentThreaded('first'); [void]$s.Range('A1:A3').FillDown()
  $result.Add("case`t-`tthread`tDown`tA1:A3`taccepted"); foreach ($line in (Look $s).Split("`n")) { if (-not $line.EndsWith("`t")) { $result.Add($line) } }; $other.Close($false)
  $book.Close($false)
} finally { $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
[IO.File]::WriteAllLines($Out, $result)
