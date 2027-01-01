# What a new paragraph takes over in Word. Every case is saved as a file, and word_paragraphs.py collects the answers.
# One set has a paragraph of every kind. The other has direct formats beside styles that name another one for the next paragraph.
param([Parameter(Mandatory)][string]$Out)
$ErrorActionPreference = 'Stop'
$first, $second = 'kinds', 'marks' | ForEach-Object { (New-Item -ItemType Directory -Force (Join-Path $Out $_)).FullName }
$word = New-Object -ComObject Word.Application
try {
  $word.Visible = $false; $word.DisplayAlerts = 0; $word.AutomationSecurity = 3
  $base = Join-Path $first 'base.docx'
  $doc = $word.Documents.Add()
  $texts = 'Heading', 'Centred', 'BoldRun', 'Bullet1', 'Bullet2', 'Number1', 'Number2', 'Nested', 'Broken', 'Quoted', 'Plain', 'Title', 'Last'
  $doc.Content.Text = ($texts -join "`r")
  $p = @{}; $i = 0; foreach ($t in $texts) { $i++; $p[$t] = $i }
  $doc.Paragraphs.Item($p.Heading).Style = -2
  $c = $doc.Paragraphs.Item($p.Centred); $c.Alignment = 1; $c.SpaceBefore = 18; $c.Range.Font.Color = 255; $c.KeepWithNext = -1
  $b = $doc.Paragraphs.Item($p.BoldRun).Range; [void]$b.MoveEnd(1, -1); $b.Font.Bold = 1
  $doc.Range($doc.Paragraphs.Item($p.Bullet1).Range.Start, $doc.Paragraphs.Item($p.Bullet2).Range.End).ListFormat.ApplyBulletDefault()
  $doc.Range($doc.Paragraphs.Item($p.Number1).Range.Start, $doc.Paragraphs.Item($p.Nested).Range.End).ListFormat.ApplyNumberDefault()
  $doc.Paragraphs.Item($p.Nested).Range.ListFormat.ListIndent()
  $doc.Paragraphs.Item($p.Broken).PageBreakBefore = -1
  $doc.Paragraphs.Item($p.Quoted).Style = -181
  $doc.Paragraphs.Item($p.Title).Style = -63
  $doc.SaveAs2($base, 12); $doc.Close($false)
  foreach ($t in $texts) {
    foreach ($how in 'before', 'after', 'enter-end', 'enter-start', 'enter-middle') {
      $doc = $word.Documents.Open($base, $false, $false, $false)
      $q = $doc.Paragraphs.Item($p[$t]); $at = $q.Range.Start; $end = $q.Range.End - 1
      switch ($how) {
        'before' { $doc.Range($at, $at).InsertBefore("NEW`r") }
        'after' { $q.Range.InsertParagraphAfter(); $doc.Paragraphs.Item($p[$t] + 1).Range.InsertBefore('NEW') }
        'enter-end' { $word.Selection.SetRange($end, $end); $word.Selection.TypeParagraph(); $word.Selection.TypeText('NEW') }
        'enter-start' { $word.Selection.SetRange($at, $at); $word.Selection.TypeParagraph(); $word.Selection.SetRange($at, $at); $word.Selection.TypeText('NEW') }
        'enter-middle' { $word.Selection.SetRange($at + 2, $at + 2); $word.Selection.TypeParagraph() }
      }
      $doc.SaveAs2((Join-Path $first "$t.$how.docx"), 12); $doc.Close($false)
    }
  }
  $doc = $word.Documents.Open($base, $false, $false, $false)
  $doc.Content.InsertParagraphAfter(); $doc.Paragraphs.Item($doc.Paragraphs.Count).Range.InsertBefore('NEW')
  $doc.SaveAs2((Join-Path $first 'zAppend.append.docx'), 12); $doc.Close($false)
  $texts = 'Centred heading', 'Red mark', 'Link', 'Char style', 'Mixed', '', 'Quote red', 'Numbered heading', 'After', 'Final heading'
  $base = Join-Path $second 'base.docx'
  $doc = $word.Documents.Add(); $doc.Content.Text = ($texts -join "`r")
  $q = { param($i) $doc.Paragraphs.Item($i) }
  $h = & $q 1; $h.Style = -2; $h.Alignment = 1; $h.SpaceAfter = 30; $h.Range.Font.Italic = 1
  $m = (& $q 2).Range; $doc.Range($m.End - 1, $m.End).Font.Color = 255
  $m = (& $q 3).Range; [void]$doc.Hyperlinks.Add($doc.Range($m.Start, $m.Start + 2), 'https://example.com/')
  $m = (& $q 4).Range; $doc.Range($m.Start, $m.Start + 4).Style = -88
  $m = (& $q 5).Range; $doc.Range($m.Start, $m.Start + 2).Font.Bold = 1; $doc.Range($m.End - 3, $m.End - 1).Font.Italic = 1
  $m = & $q 6; $m.Alignment = 2; $m.Range.Font.Size = 20
  $m = & $q 7; $m.Style = -181; $m.Range.Font.Color = 255
  $m = & $q 8; $m.Style = -3; $m.Range.ListFormat.ApplyNumberDefault()
  (& $q 10).Style = -2; (& $q 10).Alignment = 1
  $doc.SaveAs2($base, 12); $doc.Close($false)
  foreach ($i in 1..10) {
    foreach ($how in 'before', 'enter-end', 'enter-empty') {
      $doc = $word.Documents.Open($base, $false, $false, $false)
      $p = $doc.Paragraphs.Item($i); $at = $p.Range.Start; $end = $p.Range.End - 1
      switch ($how) {
        'before' { $doc.Range($at, $at).InsertBefore("NEW`r") }
        'enter-end' { $word.Selection.SetRange($end, $end); $word.Selection.TypeParagraph(); $word.Selection.TypeText('NEW') }
        'enter-empty' { $word.Selection.SetRange($end, $end); $word.Selection.TypeParagraph() }
      }
      $doc.SaveAs2((Join-Path $second "$('{0:d2}' -f $i).$how.docx"), 12); $doc.Close($false)
    }
  }
  $doc = $word.Documents.Open($base, $false, $false, $false)
  $doc.Content.InsertParagraphAfter(); $doc.Paragraphs.Item($doc.Paragraphs.Count).Range.InsertBefore('NEW')
  $doc.SaveAs2((Join-Path $second '99.append.docx'), 12); $doc.Close($false)
} finally { $word.Quit($false); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($word); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
