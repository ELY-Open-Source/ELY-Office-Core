# Write the workbook, document and deck of crates/eoc/tests/missing, or open the copies that each lack a part.
# Run through .tools/office.py, one application at a time. $Root holds p.png, src, cut and saved (see missing_parts.py).
param([Parameter(Mandatory)][string]$Step, [Parameter(Mandatory)][string]$Root)
$ErrorActionPreference = if ($Step -like '*-make') { 'Stop' } else { 'Continue' }
$Root = $Root.Replace('/', '\')
switch ($Step) {
  'excel-make' {
    $x=New-Object -ComObject Excel.Application; $x.DisplayAlerts=$false; $x.Visible=$false
    try {
     "build $($x.Version).$($x.Build)"
     $b=$x.Workbooks.Add(); $s=$b.Worksheets.Item(1); $s.Name='Data'
     $rows=@(@('Group','Count'),@('A',2),@('B',3),@('A',5))
     for($r=0;$r -lt 4;$r++){ $s.Cells.Item($r+1,1).Value2=$rows[$r][0]; $s.Cells.Item($r+1,2).Value2=[double]$(if($r){$rows[$r][1]}else{0}) }
     $s.Range('B1').Value2='Count'; $s.Range('D1').Formula='=SUM(B2:B4)'
     [void]$s.Range('A2').AddComment('remark one')
     $c=$s.ChartObjects().Add(200,80,240,160); $c.Chart.ChartType=51; $c.Chart.SetSourceData($s.Range('A1:B4'))
     [void]$s.Shapes.AddPicture("$Root\p.png",0,-1,460,80,60,60)
     [void]$s.Shapes.AddShape(1,540,80,60,60)
     $p=$b.Worksheets.Add([Type]::Missing,$s); $p.Name='Pivot'
     $pc=$b.PivotCaches().Create(1,'Data!R1C1:R4C2'); $pt=$pc.CreatePivotTable("Pivot!R3C1",'P1')
     $pt.PivotFields('Group').Orientation=1; [void]$pt.AddDataField($pt.PivotFields('Count'),'Sum',-4157)
     $t=$b.Worksheets.Add([Type]::Missing,$p); $t.Name='List'
     $t.Range('A1').Value2='K'; $t.Range('B1').Value2='V'; $t.Range('A2').Value2='k1'; $t.Range('B2').Value2=[double]7
     [void]$t.ListObjects.Add(1,$t.Range('A1:B2'),$null,1)
     $b.SaveAs("$Root\src\book.xlsx",51); $b.Close($false)
    } finally { $x.Quit(); [void][Runtime.InteropServices.Marshal]::ReleaseComObject($x) }
  }
  'excel-open' {
    $x=New-Object -ComObject Excel.Application; $x.DisplayAlerts=$false; $x.Visible=$false; $x.AutomationSecurity=3
    try { foreach($f in Get-ChildItem "$Root\cut\*" -Include *.xlsx, *.ods){
     foreach($mode in 0,1,2){
      $b=$null
      try { $b=$x.Workbooks.Open($f.FullName,0,$true,5,'','',$true,2,',',$false,$false,0,$false,$false,$mode) } catch { "$($f.BaseName)|$mode|ERROR $($_.Exception.Message.Split("`n")[0])"; continue }
      if($null -eq $b){"$($f.BaseName)|$mode|NULL";continue}
      $o=@(); foreach($s in $b.Worksheets){ $k=@($s.Shapes|%{"$($_.Type)"}); $o+="$($s.Name):sh[$($k -join ',')]ch$($s.ChartObjects().Count)co$($s.Comments.Count)pt$(try{$s.PivotTables().Count}catch{'?'})lo$($s.ListObjects.Count)" }
      $d=$b.Worksheets.Item(1); "$($f.BaseName)|$mode|$($b.Name)|$($o -join ' ')|A2=$($d.Range('A2').Text) D1=$($d.Range('D1').Text)"
      try{ $b.SaveCopyAs("$Root\saved\$($f.BaseName)-$mode.xlsx") }catch{"   save: $($_.Exception.Message)"}
      $b.Close($false)
     }}} finally { $x.Quit(); [void][Runtime.InteropServices.Marshal]::ReleaseComObject($x) }
  }
  'word-make' {
    $w=New-Object -ComObject Word.Application; $w.DisplayAlerts=0; $w.Visible=$false
    try {
     "build $($w.Build)"
     $d=$w.Documents.Add(); $d.Content.Text="First line`rSecond line with note`rThird line`rLast line"
     [void]$d.Comments.Add($d.Paragraphs.Item(1).Range,'remark one')
     $d.Footnotes.Add($d.Paragraphs.Item(2).Range.Words.Item(2)).Range.Text='foot text'
     [void]$d.InlineShapes.AddPicture("$Root\p.png",$false,$true,$d.Paragraphs.Item(3).Range)
     $d.Sections.Item(1).Headers.Item(1).Range.Text='head text'
     $d.Paragraphs.Item(4).Range.ListFormat.ApplyNumberDefault()
     $e=$d.Content; $e.InsertParagraphAfter(); $e.Collapse(0)
     $c=$d.InlineShapes.AddChart2(201,51,$e); Start-Sleep 2; try{$c.Chart.ChartData.Workbook.Close()}catch{"chart data: $_"}
     $d.SaveAs2("$Root\src\doc.docx",12); $d.Close(0)
    } finally { $w.Quit(0); [void][Runtime.InteropServices.Marshal]::ReleaseComObject($w) }
  }
  'word-open' {
    $w=New-Object -ComObject Word.Application; $w.DisplayAlerts=0; $w.Visible=$false; $w.AutomationSecurity=3
    try { foreach($f in Get-ChildItem "$Root\cut\*" -Include *.docx, *.odt){
     foreach($repair in $false,$true){
      $d=$null; $r=[int]$repair
      try { $d=$w.Documents.Open($f.FullName,$false,$true,$false,'','',$false,'','',0,0,$false,$repair,0,$true) } catch { "$($f.BaseName)|$r|ERROR $($_.Exception.Message.Split("`n")[0])"; continue }
      if($null -eq $d){"$($f.BaseName)|$r|NULL";continue}
      $i=@($d.InlineShapes|%{"$($_.Type):$([int]$_.Width)x$([int]$_.Height)"})
      "$($f.BaseName)|$r|p$($d.Paragraphs.Count) co$($d.Comments.Count) fn$($d.Footnotes.Count) in[$($i -join ',')] head='$($d.Sections.Item(1).Headers.Item(1).Range.Text.Trim())' num='$($d.Paragraphs.Item(4).Range.ListFormat.ListString)' font=$($d.Paragraphs.Item(1).Range.Font.Name)"
      if(-not $repair){ try{ $d.SaveAs2("$Root\saved\$($f.BaseName).docx",12) }catch{"   save: $($_.Exception.Message)"} }
      $d.Close(0)
     }}} finally { $w.Quit(0); [void][Runtime.InteropServices.Marshal]::ReleaseComObject($w) }
  }
  'powerpoint-make' {
    $p=New-Object -ComObject PowerPoint.Application
    try {
     "build $($p.Version).$($p.Build)"
     $d=$p.Presentations.Add(-1); $p.WindowState=2
     $s=$d.Slides.Add(1,11); $s.Shapes.Item(1).TextFrame.TextRange.Text='Title one'
     [void]$s.Shapes.AddPicture("$Root\p.png",0,-1,60,160,120,120)
     [void]$s.Shapes.AddShape(1,220,160,100,100)
     $s.NotesPage.Shapes.Placeholders.Item(2).TextFrame.TextRange.Text='note text'
     [void]$s.Comments.Add(10,10,'EOC','E','remark one')
     $s2=$d.Slides.Add(2,11); $s2.Shapes.Item(1).TextFrame.TextRange.Text='Title two'
     $c=$s2.Shapes.AddChart2(201,51,60,140,400,260); Start-Sleep 2; try{$c.Chart.ChartData.Workbook.Close()}catch{"chart data: $_"}
     $d.SaveAs("$Root\src\deck.pptx",24); $d.Close()
    } finally { $p.Quit(); [void][Runtime.InteropServices.Marshal]::ReleaseComObject($p) }
  }
  'powerpoint-open' {
    $p=New-Object -ComObject PowerPoint.Application; $p.DisplayAlerts=1; $p.AutomationSecurity=3
    try { foreach($f in Get-ChildItem "$Root\cut\*" -Include *.pptx, *.odp){
      $d=$null
      try { $d=$p.Presentations.Open($f.FullName,-1,0,0) } catch { "$($f.BaseName)|ERROR $($_.Exception.Message.Split("`n")[0])"; continue }
      if($null -eq $d){"$($f.BaseName)|NULL";continue}
      $o=@(); foreach($s in $d.Slides){ $k=@($s.Shapes|%{"$($_.Type):$([int]$_.Width)"}); $n=''; try{$n=$s.NotesPage.Shapes.Placeholders.Item(2).TextFrame.TextRange.Text}catch{$n='?'}; $o+="[$($k -join ',')] co$($s.Comments.Count) note='$n' lay=$($s.CustomLayout.Name)" }
      "$($f.BaseName)|$($d.Name)|$($o -join ' ')"
      try{ $d.SaveCopyAs("$Root\saved\$($f.BaseName).pptx",24) }catch{"   save: $($_.Exception.Message)"}
      $d.Close()
     }} finally { $p.Quit(); [void][Runtime.InteropServices.Marshal]::ReleaseComObject($p) }
  }
  'excel-odf' {
    $x = New-Object -ComObject Excel.Application; $x.DisplayAlerts = $false
    try { $b = $x.Workbooks.Open("$Root\src\book.xlsx"); $b.SaveAs("$Root\src\book.ods", 60); $b.Close($false) }
    finally { $x.Quit(); [void][Runtime.InteropServices.Marshal]::ReleaseComObject($x) }
  }
  'word-odf' {
    $w = New-Object -ComObject Word.Application; $w.DisplayAlerts = 0
    try { $d = $w.Documents.Open("$Root\src\doc.docx"); $d.SaveAs2("$Root\src\doc.odt", 23); $d.Close(0) }
    finally { $w.Quit(0); [void][Runtime.InteropServices.Marshal]::ReleaseComObject($w) }
  }
  'powerpoint-odf' {
    $p = New-Object -ComObject PowerPoint.Application
    try { $d = $p.Presentations.Open("$Root\src\deck.pptx", -1, 0, 0); $d.SaveAs("$Root\src\deck.odp", 35); $d.Close() }
    finally { $p.Quit(); [void][Runtime.InteropServices.Marshal]::ReleaseComObject($p) }
  }
}
