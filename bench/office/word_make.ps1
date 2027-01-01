# Let Word write one document per feature (L1), everyday documents (L2) and combined ones (L3).
# Run through .tools/office.py. Existing files are kept, so the same command goes on after a stop.
param([Parameter(Mandatory)][string]$Out, [string]$Only = '*', [int]$Seconds = 900, [string]$Font, [switch]$List)
# Office's own default font Aptos is not installed everywhere. -Font replaces it, so that both sides draw with the same file.
$ErrorActionPreference = 'Stop'
$clock = [Diagnostics.Stopwatch]::StartNew(); $made = [ordered]@{}
function Add-File([string]$Name, [scriptblock]$Build) { $made.Add($Name, $Build) }
$zh = '本合同由甲乙双方在平等自愿的基础上签订，双方应当按照约定全面履行自己的义务。未经对方书面同意，任何一方不得将合同的权利和义务转让给第三人。'
$en = 'The quick brown fox jumps over the lazy dog while the committee reviews the annual report, and every line of this paragraph has to break where the reader expects it.'
$mix = '项目 Alpha 于 2024 年 5 月启动，预算为 1,250,000 元（约 USD 175,000），由 North Team 与华东办事处 共同负责；详见 Section 3.2。'
# PowerShell remembers the type of the first style it set, so a number after a name would arrive as text.
# A negative number written as an argument arrives as text, too.
function global:Set-Style($Target, $Style) { if ("$Style" -match '^-\d+$') { $Style = [int]"$Style" }; [void]$Target.GetType().InvokeMember('Style', [Reflection.BindingFlags]::SetProperty, $null, $Target, [object[]]@($Style)) }
# Adds a paragraph at the end and returns it.
function global:Add-Text($Doc, [string]$Text, $Style) {
  $range = $Doc.Content; if ($range.Text.Length -gt 1 -or $Doc.Tables.Count) { $range.InsertParagraphAfter() }
  $p = $Doc.Paragraphs.Item($Doc.Paragraphs.Count); $p.Range.InsertBefore($Text); $p = $Doc.Paragraphs.Item($Doc.Paragraphs.Count)
  if ($null -ne $Style) { Set-Style $p $Style }
  $p
}
function global:Add-Filler($Doc, [int]$Count) { for ($i = 0; $i -lt $Count; $i++) { [void](Add-Text $Doc (@($zh, $en, $mix)[$i % 3]) -1) } }
function global:Get-End($Doc) { $r = $Doc.Content; $r.Collapse(0); $r }
function global:Add-Table($Doc, [int]$Rows, [int]$Columns, [int]$Fit = 0) {
  $Doc.Content.InsertParagraphAfter(); $t = $Doc.Tables.Add($Doc.Paragraphs.Item($Doc.Paragraphs.Count).Range, $Rows, $Columns, 1, $Fit)
  for ($r = 1; $r -le $Rows; $r++) { for ($c = 1; $c -le $Columns; $c++) { $t.Cell($r, $c).Range.Text = @("项目 $r-$c", "Cell $r.$c", "$($r * $c * 12.5)")[($r + $c) % 3] } }
  $t
}

# Paragraphs and characters.
Add-File 'L1/alignment' { param($d) foreach ($a in 0, 1, 2, 3, 4) { foreach ($t in $zh, $en) { (Add-Text $d $t -1).Alignment = $a } } }
Add-File 'L1/indents' { param($d) $n = 0; foreach ($i in @(0, 0, 21), @(36, 0, 0), @(36, 36, -18), @(0, 72, 42)) { $n++; $p = Add-Text $d @($zh, $en)[$n % 2] -1; $p.LeftIndent = $i[0]; $p.RightIndent = $i[1]; $p.FirstLineIndent = $i[2] }; $p = Add-Text $d $zh -1; $p.CharacterUnitFirstLineIndent = 2 }
Add-File 'L1/paragraph-spacing' { param($d) foreach ($s in @(0, 0), @(12, 6), @(24, 24), @(6, 18)) { $p = Add-Text $d $mix -1; $p.SpaceBefore = $s[0]; $p.SpaceAfter = $s[1] }; $p = Add-Text $d $zh -1; $p.SpaceBeforeAuto = -1; $p.SpaceAfterAuto = -1; $p = Add-Text $d $zh -1; $p.LineUnitBefore = 0.5; $p.LineUnitAfter = 1 }
Add-File 'L1/line-spacing' { param($d) foreach ($s in @(0, 12), @(1, 18), @(2, 24), @(3, 20), @(4, 15), @(5, 33)) { foreach ($t in $zh, $en) { $p = Add-Text $d $t -1; $p.LineSpacingRule = $s[0]; if ($s[0] -ge 3) { $p.LineSpacing = $s[1] } } } }
Add-File 'L1/tabs' { param($d) foreach ($l in 0..5) { $p = Add-Text $d "左`t中 centre`t右`t12.75" -1; [void]$p.TabStops.Add(100, 1, 0); [void]$p.TabStops.Add(250, 2, $l); [void]$p.TabStops.Add(350, 3, $l) } }
Add-File 'L1/borders-shading' { param($d) foreach ($line in 1, 7, 3, 10) { $p = Add-Text $d $mix -1; foreach ($side in -1, -2, -3, -4) { $p.Borders.Item($side).LineStyle = $line; $p.Borders.Item($side).Color = 0x993300 }; $p.Shading.BackgroundPatternColor = 0xE0F0FF; [void](Add-Text $d 'between 之间' -1).Borders.Enable } }
Add-File 'L1/drop-cap' { param($d) Add-Filler $d 3; $c = $d.Paragraphs.Item(2).DropCap; $c.Position = 1; $c.LinesToDrop = 3; $c = $d.Paragraphs.Item(4).DropCap; $c.Position = 2; $c.LinesToDrop = 2 }
Add-File 'L1/keep-together' { param($d) for ($i = 0; $i -lt 40; $i++) { $p = Add-Text $d "$i $mix" -1; $p.KeepWithNext = $(if ($i % 5 -eq 0) { -1 } else { 0 }); $p.KeepTogether = $(if ($i % 7 -eq 0) { -1 } else { 0 }); $p.WidowControl = $(if ($i % 2) { -1 } else { 0 }) } }
Add-File 'L1/page-break-before' { param($d) Add-Filler $d 3; (Add-Text $d '新的一页 New page' -2).PageBreakBefore = -1; Add-Filler $d 2; (Get-End $d).InsertBreak(7); Add-Filler $d 1 }
Add-File 'L1/bullets' { param($d) $g = $d.Application.ListGalleries.Item(1); foreach ($i in 1, 2, 3) { $from = $d.Paragraphs.Count + 1; foreach ($t in '第一项', 'Second item', $mix) { [void](Add-Text $d $t -1) }; $d.Range($d.Paragraphs.Item($d.Paragraphs.Count - 2).Range.Start, $d.Content.End).ListFormat.ApplyListTemplate($g.ListTemplates.Item($i), $false); [void](Add-Text $d '间隔 gap' -1); $d.Paragraphs.Item($d.Paragraphs.Count).Range.ListFormat.RemoveNumbers() } }
Add-File 'L1/numbering-levels' { param($d) $t = $d.ListTemplates.Add($true); $forms = @('%1、', 37, 0), @('%1.%2', 0, 21), @('（%3）', 4, 42); for ($i = 1; $i -le 3; $i++) { $l = $t.ListLevels.Item($i); $l.NumberFormat = $forms[$i - 1][0]; $l.NumberStyle = $forms[$i - 1][1]; $l.NumberPosition = $forms[$i - 1][2]; $l.TextPosition = $forms[$i - 1][2] + 36; $l.TabPosition = $l.TextPosition }
  foreach ($x in @(1, '总则'), @(2, 'Scope'), @(3, '甲方'), @(3, '乙方'), @(2, $mix), @(1, 'Terms'), @(2, '价款'), @(3, $zh)) { $p = Add-Text $d $x[1] -1; $p.Range.ListFormat.ApplyListTemplate($t, $true, 2); $p.Range.ListFormat.ListLevelNumber = $x[0] } }
Add-File 'L1/numbering-restart' { param($d) $g = $d.Application.ListGalleries.Item(2).ListTemplates.Item(1); foreach ($part in 1, 2) { foreach ($i in 1..4) { $p = Add-Text $d "条目 item $i" -1; $p.Range.ListFormat.ApplyListTemplate($g, $i -gt 1) }; $p = Add-Text $d '中断 break' -1; $p.Range.ListFormat.RemoveNumbers() } }
Add-File 'L1/headings' { param($d) foreach ($i in 1..6) { [void](Add-Text $d "标题 Heading $i" (-1 - $i)); [void](Add-Text $d $mix -1) } }
Add-File 'L1/styles' { param($d) $s = $d.Styles.Add('正文缩进样式', 1); $s.BaseStyle = -1; $s.ParagraphFormat.FirstLineIndent = 24; $s.Font.Size = 12; $c = $d.Styles.Add('Strong Red', 2); $c.Font.Color = 255; $c.Font.Bold = 1; $k = $d.Styles.Add('Child', 1); $k.BaseStyle = '正文缩进样式'; $k.Font.Italic = 1; foreach ($n in '正文缩进样式', 'Child') { $p = Add-Text $d $mix $n; Set-Style ($p.Range.Words.Item(3)) 'Strong Red' }; foreach ($n in -63, -75, -181, -182) { [void](Add-Text $d $mix $n) } }
Add-File 'L1/east-asian-breaks' { param($d) $n = 0; foreach ($f in 0, -1) { foreach ($h in 0, -1) { foreach ($w in 0, -1) { $n++; $p = Add-Text $d "（$n）$([char]0x201C)引号$([char]0x201D)，标点、符号；《书名》……——长长的一段文字，用来检查行首行尾的禁则处理与标点悬挂，ABCdef123以及中英文之间的距离。$zh" -1; $p.FarEastLineBreakControl = $f; $p.HangingPunctuation = $h; $p.AddSpaceBetweenFarEastAndAlpha = $w; $p.AddSpaceBetweenFarEastAndDigit = $w; $p.Alignment = 3 } } } }
Add-File 'L1/document-grid' { param($d) $s = $d.PageSetup; $s.LayoutMode = 1; $s.LinesPage = 30; Add-Filler $d 9; $d.Paragraphs.Item(4).DisableLineHeightGrid = -1 }
Add-File 'L1/fonts-mixed' { param($d) foreach ($f in @('Times New Roman', '宋体', 10.5), @('Arial', '黑体', 14), @('Calibri', '微软雅黑', 9), @('Cambria', '楷体', 16), @('Courier New', '仿宋', 12)) { $p = Add-Text $d $mix -1; $p.Range.Font.Name = $f[0]; $p.Range.Font.NameFarEast = $f[1]; $p.Range.Font.Size = [double]$f[2] } }
Add-File 'L1/character-formats' { param($d) $p = Add-Text $d 'bold italic under strike double super sub small caps hidden 上标 着重 突出 缩放 间距 提升' -1; $w = $p.Range.Words; $n = 0; foreach ($act in { $f.Bold = 1 }, { $f.Italic = 1 }, { $f.Underline = 1 }, { $f.StrikeThrough = 1 }, { $f.DoubleStrikeThrough = 1 }, { $f.Superscript = 1 }, { $f.Subscript = 1 }, { $f.SmallCaps = 1 }, { $f.AllCaps = 1 }, { $f.Hidden = 1 }, { $f.Superscript = 1 }, { $f.EmphasisMark = 1 }, { $r.HighlightColorIndex = 7 }, { $f.Scaling = 150 }, { $f.Spacing = 3 }, { $f.Position = 6 }) { $n++; if ($n -gt $w.Count) { break }; $r = $w.Item($n); $f = $r.Font; . $act }
  foreach ($u in 1, 2, 3, 4, 6, 7, 9, 10, 11, 25) { $q = Add-Text $d "下划线 underline $u" -1; $q.Range.Font.Underline = $u; $q.Range.Font.UnderlineColor = 255 } }
Add-File 'L1/phonetic-guide' { param($d) $p = Add-Text $d '汉字注音示例' -1; $p.Range.PhoneticGuide('hàn zì', 1, 8, 9, '宋体'); Add-Filler $d 1 }
Add-File 'L1/right-to-left' { param($d) foreach ($t in 'مرحبا بالعالم 2024 English inside', 'שלום עולם (test) 123', $en) { $p = Add-Text $d $t -1; $p.ReadingOrder = 0; $p.Alignment = 0 } }
Add-File 'L1/spaces-hyphens' { param($d) [void](Add-Text $d "no$([char]0xA0)break$([char]0xA0)space and non$([char]0x2011)breaking hy$([char]0x1F)phen$([char]0x1F)ation, trailing   " -1); [void](Add-Text $d "行一`v行二 manual line`vthird" -1); $p = Add-Text $d "averyveryveryverylongwordwithoutanyplacetobreak$('x' * 120) end" -1; $d.AutoHyphenation = $true; Add-Filler $d 4 }

# Pages.
Add-File 'L1/margins-mirror-gutter' { param($d) $s = $d.PageSetup; $s.MirrorMargins = -1; $s.Gutter = 28; $s.TopMargin = 50; $s.LeftMargin = 90; $s.RightMargin = 54; Add-Filler $d 30 }
Add-File 'L1/sections-orientation' { param($d) Add-Filler $d 4; (Get-End $d).InsertBreak(2); Add-Filler $d 3; $d.Sections.Item(2).PageSetup.Orientation = 1; (Get-End $d).InsertBreak(2); $d.Sections.Item(3).PageSetup.Orientation = 0; $d.Sections.Item(3).PageSetup.PaperSize = 9; Add-Filler $d 3 }
Add-File 'L1/sections-odd-even' { param($d) foreach ($k in 5, 4, 3) { Add-Filler $d 2; (Get-End $d).InsertBreak($k) }; Add-Filler $d 2 }
Add-File 'L1/columns-equal' { param($d) Add-Filler $d 12; $c = $d.PageSetup.TextColumns; $c.SetCount(3); $c.LineBetween = -1; $c.Spacing = 18 }
Add-File 'L1/columns-unequal-break' { param($d) Add-Filler $d 3; (Get-End $d).InsertBreak(3); Add-Filler $d 4; (Get-End $d).InsertBreak(8); Add-Filler $d 3; $c = $d.Sections.Item(2).PageSetup.TextColumns; $c.SetCount(2); $c.EvenlySpaced = 0; $c.Item(1).Width = 130; (Get-End $d).InsertBreak(3); $d.Sections.Item(3).PageSetup.TextColumns.SetCount(1); Add-Filler $d 1 }
Add-File 'L1/page-borders-line-numbers' { param($d) Add-Filler $d 12; $s = $d.Sections.Item(1); foreach ($side in -1, -2, -3, -4) { $s.Borders.Item($side).LineStyle = 7 }; $s.PageSetup.LineNumbering.Active = -1; $s.PageSetup.LineNumbering.CountBy = 5 }
Add-File 'L1/vertical-text' { param($d) Add-Filler $d 4; $d.Content.Orientation = 1 }
Add-File 'L1/vertical-alignment' { param($d) Add-Filler $d 2; $d.PageSetup.VerticalAlignment = 1; (Get-End $d).InsertBreak(2); Add-Filler $d 2; $d.Sections.Item(2).PageSetup.VerticalAlignment = 3 }
Add-File 'L1/headers-first-even' { param($d) Add-Filler $d 40; $d.PageSetup.DifferentFirstPageHeaderFooter = -1; $d.PageSetup.OddAndEvenPagesHeaderFooter = -1; $s = $d.Sections.Item(1); $s.Headers.Item(1).Range.Text = '奇数页 odd'; $s.Headers.Item(2).Range.Text = '首页 first'; $s.Headers.Item(3).Range.Text = '偶数页 even'; $s.Footers.Item(1).Range.Text = "two`rlines" }
Add-File 'L1/page-numbers' { param($d) Add-Filler $d 25; $f = $d.Sections.Item(1).Footers.Item(1); [void]$f.PageNumbers.Add(1); $f.PageNumbers.NumberStyle = 2; (Get-End $d).InsertBreak(2); Add-Filler $d 20; $g = $d.Sections.Item(2).Footers.Item(1); $g.LinkToPrevious = $false; $g.PageNumbers.NumberStyle = 0; $g.PageNumbers.RestartNumberingAtSection = $true; $g.PageNumbers.StartingNumber = 5; $r = $d.Sections.Item(2).Headers.Item(1); $r.LinkToPrevious = $false; $r.Range.Text = '共 '; $e = $r.Range; $e.Collapse(0); [void]$d.Fields.Add($e, 26) }

# Tables.
Add-File 'L1/table-grid' { param($d) Add-Filler $d 1; $t = Add-Table $d 5 4; $t.Borders.Enable = 1; Add-Filler $d 1 }
Add-File 'L1/table-merged' { param($d) $t = Add-Table $d 6 5; $t.Borders.Enable = 1; $t.Cell(1, 1).Merge($t.Cell(1, 3)); $t.Cell(2, 1).Merge($t.Cell(4, 1)); $t.Cell(5, 2).Split(2, 2) }
Add-File 'L1/table-nested' { param($d) $t = Add-Table $d 3 2; $t.Borders.Enable = 1; $i = $d.Tables.Add($t.Cell(2, 2).Range, 2, 3); $i.Borders.Enable = 1; $i.Cell(1, 1).Range.Text = '内层 inner'; $i.Cell(2, 3).Range.Text = '9.5' }
Add-File 'L1/table-autofit' { param($d) foreach ($fit in 0, 1, 2) { $t = Add-Table $d 3 4 $fit; $t.Borders.Enable = 1; $t.Cell(2, 2).Range.Text = $mix; [void](Add-Text $d "方式 $fit" -1) } }
Add-File 'L1/table-widths-heights' { param($d) $t = Add-Table $d 5 3; $t.Borders.Enable = 1; $t.AllowAutoFit = $false; $t.Columns.Item(1).Width = 60; $t.Columns.Item(2).Width = 200; $t.Columns.Item(3).Width = 120; $t.Rows.Item(2).HeightRule = 2; $t.Rows.Item(2).Height = 20; $t.Cell(2, 2).Range.Text = $zh; $t.Rows.Item(3).HeightRule = 1; $t.Rows.Item(3).Height = 50; $t.Rows.Alignment = 1 }
Add-File 'L1/table-header-across-pages' { param($d) $t = Add-Table $d 90 3; $t.Borders.Enable = 1; $t.Rows.Item(1).HeadingFormat = -1; $t.Rows.AllowBreakAcrossPages = 0; $t.Cell(40, 2).Range.Text = "$zh$zh$zh" }
Add-File 'L1/table-row-across-pages' { param($d) Add-Filler $d 12; $t = Add-Table $d 4 2; $t.Borders.Enable = 1; $t.Cell(2, 1).Range.Text = ($zh * 12); $t.Cell(2, 2).Range.Text = ($en * 5) }
Add-File 'L1/table-style' { param($d) foreach ($s in -155, 'Grid Table 4 - Accent 1', 'List Table 3 - Accent 2') { $t = Add-Table $d 5 4; Set-Style $t $s; $t.ApplyStyleHeadingRows = $true; $t.ApplyStyleRowBands = $true; $t.ApplyStyleLastRow = $true; [void](Add-Text $d '间隔' -1) } }
Add-File 'L1/table-cells' { param($d) $t = Add-Table $d 4 4; $t.Borders.Enable = 1; $t.Rows.HeightRule = 1; $t.Rows.Height = 60; foreach ($i in 1..3) { $t.Cell(1, $i).VerticalAlignment = @(0, 1, 3)[$i - 1]; $t.Cell(2, $i).Range.Orientation = @(0, 2, 3)[$i - 1] }; $t.Cell(3, 1).Shading.BackgroundPatternColor = 0xCCE5FF; $t.TopPadding = 5; $t.LeftPadding = 12; $t.Cell(3, 2).FitText = $true; $b = $t.Cell(4, 2).Borders.Item(-7); $b.LineStyle = 1; $t.Cell(4, 4).Borders.Item(-1).LineStyle = 7 }
Add-File 'L1/table-floating' { param($d) Add-Filler $d 2; $t = Add-Table $d 3 2 1; $t.Borders.Enable = 1; $t.Rows.WrapAroundText = -1; $t.Rows.HorizontalPosition = 200; $t.Rows.VerticalPosition = 40; $t.Rows.DistanceLeft = 9; Add-Filler $d 4 }
Add-File 'L1/table-formula' { param($d) $t = Add-Table $d 4 2; $t.Borders.Enable = 1; foreach ($i in 1..3) { $t.Cell($i, 2).Range.Text = "$($i * 10.5)" }; $t.Cell(4, 2).Formula('=SUM(ABOVE)', '#,##0.00') }

# Floating objects and pictures.
$wraps = [ordered]@{ 'square' = 0; 'tight' = 1; 'through' = 2; 'top-bottom' = 4; 'behind' = 5; 'front' = 3 }
foreach ($kind in $wraps.GetEnumerator()) {
  $wrap = $kind.Value
  Add-File "L1/textbox-$($kind.Key)" { param($d) Add-Filler $d 5; $s = $d.Shapes.AddTextbox(1, 150, 90, 160, 80, $d.Paragraphs.Item(2).Range); $s.TextFrame.TextRange.Text = '文本框 text box 里的文字'; $s.WrapFormat.Type = $wrap; $s.Line.Weight = 1.5 }.GetNewClosure()
}
Add-File 'L1/shapes-positions' { param($d) Add-Filler $d 6; $n = 0; foreach ($k in @(1, 0, 0), @(9, 1, 1), @(5, 2, 2), @(4, 0, 1)) { $n++; $s = $d.Shapes.AddShape($k[0], 40 * $n, 60 * $n, 70, 45, $d.Paragraphs.Item($n).Range); $s.RelativeHorizontalPosition = $k[1]; $s.RelativeVerticalPosition = $k[2]; $s.WrapFormat.Type = 0; $s.Fill.ForeColor.RGB = 0x30 * $n * 0x10101; $s.Rotation = 10 * $n } }
Add-File 'L1/picture-inline-float' { param($d, $png) Add-Filler $d 2; $p = Add-Text $d '图片 ' -1; $e = $p.Range; $e.Collapse(0); $i = $d.InlineShapes.AddPicture($png, $false, $true, $d.Range($p.Range.End - 1, $p.Range.End - 1)); $i.Width = 90; $i.Height = 60; Add-Filler $d 2; $s = $d.Shapes.AddPicture($png, $false, $true, 300, 20, 120, 80, $d.Paragraphs.Item(1).Range); $s.WrapFormat.Type = 0; $s.PictureFormat.CropLeft = 15 }
Add-File 'L1/equation' { param($d) foreach ($t in 'x=(-b±√(b^2-4ac))/2a', '∑_(i=1)^n i^2=n(n+1)(2n+1)/6', '∫_0^1 x^2 dx=1/3') { $p = Add-Text $d $t -1; $r = $d.Range($p.Range.Start, $p.Range.End - 1); [void]$d.OMaths.Add($r); $d.OMaths.Item($d.OMaths.Count).BuildUp() } }

# Long documents, fields and review.
function global:Add-Chapters($Doc) { foreach ($c in 1..4) { [void](Add-Text $Doc "第${c}章 Chapter $c" -2); foreach ($s in 1, 2) { [void](Add-Text $Doc "小节 $c.$s Part" -3); Add-Filler $Doc 5 } } }
Add-File 'L1/contents' { param($d) Add-Chapters $d; $d.Range(0, 0).InsertParagraphBefore(); Set-Style ($d.Paragraphs.Item(1)) (-1); [void]$d.TablesOfContents.Add($d.Range(0, 0), $true, 1, 3); $d.TablesOfContents.Item(1).Update() }
Add-File 'L1/bookmarks-references' { param($d) Add-Chapters $d; [void]$d.Bookmarks.Add('目标_A', $d.Paragraphs.Item(20).Range); $p = Add-Text $d '见 ' -1; foreach ($code in 'REF 目标_A \h', 'PAGEREF 目标_A \h') { $e = $d.Range($d.Content.End - 1, $d.Content.End - 1); [void]$d.Fields.Add($e, -1, $code, $false); (Get-End $d).InsertAfter(' / ') }; [void]$d.Hyperlinks.Add($d.Paragraphs.Item(2).Range, 'https://example.com/', '', 'tip 提示') }
Add-File 'L1/footnotes' { param($d) Add-Filler $d 24; foreach ($i in 2, 5, 9, 14, 20) { $r = $d.Paragraphs.Item($i).Range; $r.MoveEnd(1, -1) > $null; $r.Collapse(0); $note = $d.Footnotes.Add($r); $note.Range.Text = "脚注 note $i $(if ($i -eq 9) { $zh * 3 })" }; $d.Footnotes.NumberStyle = 0 }
Add-File 'L1/endnotes' { param($d) Add-Filler $d 9; foreach ($i in 2, 5) { $r = $d.Paragraphs.Item($i).Range; $r.MoveEnd(1, -1) > $null; $r.Collapse(0); $note = $d.Endnotes.Add($r); $note.Range.Text = "尾注 end $i" }; $d.Endnotes.Location = 1 }
Add-File 'L1/captions-figures' { param($d) Add-Filler $d 2; foreach ($i in 1..3) { $t = Add-Table $d 2 2; $t.Borders.Enable = 1; $t.Range.InsertCaption('Table', "：表格 $i", '', 0) ; Add-Filler $d 1 }; $e = Get-End $d; [void]$d.TablesOfFigures.Add($e, 'Table') }
Add-File 'L1/index' { param($d) Add-Filler $d 9; foreach ($i in 1, 4, 7) { $r = $d.Paragraphs.Item($i).Range; [void]$d.Indexes.MarkEntry($d.Range($r.Start, $r.Start + 2), "条目$i") }; $d.ActiveWindow.View.ShowAll = $false; [void]$d.Indexes.Add((Get-End $d), 1, $false, 0, 2) }
Add-File 'L1/fields' { param($d) foreach ($code in 'DATE \@ "yyyy-MM-dd"', 'SEQ 图 \* ARABIC', 'SEQ 图 \* CHINESENUM3', 'IF 1 = 1 "是 yes" "no"', '= 12 * 3 \# "0.00"', 'NUMPAGES', 'SECTIONPAGES', 'MERGEFIELD 姓名', 'QUOTE "quoted 引用"', 'DOCPROPERTY Title') { [void](Add-Text $d "$($code.Split(' ')[0]): " -1); [void]$d.Fields.Add($d.Range($d.Content.End - 1, $d.Content.End - 1), -1, $code, $false) }; $d.Fields.Item(2).Locked = $true }
Add-File 'L1/tracked-changes' { param($d) Add-Filler $d 6; $d.TrackRevisions = $true; $d.Paragraphs.Item(1).Range.InsertBefore('新增 inserted '); [void]$d.Paragraphs.Item(2).Range.Words.Item(3).Delete(); $d.Paragraphs.Item(3).Range.Font.Bold = 1; $d.Paragraphs.Item(4).Alignment = 1; [void]$d.Paragraphs.Item(5).Range.Delete(); $d.TrackRevisions = $false }
Add-File 'L1/comments' { param($d) Add-Filler $d 4; foreach ($i in 1, 3) { [void]$d.Comments.Add($d.Paragraphs.Item($i).Range.Words.Item(2), "批注 comment $i") } }
Add-File 'L1/content-controls' { param($d) foreach ($k in 0, 1, 3, 4, 6, 8) { $p = Add-Text $d "控件 $k " -1; $c = $d.ContentControls.Add($k, $d.Range($d.Content.End - 1, $d.Content.End - 1)); $c.Title = "标题 $k"; $c.Tag = "tag$k"; if ($k -in 3, 4) { [void]$c.DropdownListEntries.Add('甲'); [void]$c.DropdownListEntries.Add('B'); $c.DropdownListEntries.Item(1).Select() } elseif ($k -eq 8) { $c.Checked = $true } elseif ($k -in 0, 1) { $c.Range.Text = '内容 content' } } }
foreach ($mode in 11, 12, 14) { $level = $mode; Add-File "L1/compatibility-$mode" { param($d) Add-Filler $d 12; $t = Add-Table $d 3 3; $t.Borders.Enable = 1; $d.SetCompatibilityMode($level) }.GetNewClosure() }

# Everyday documents.
Add-File 'L2/letter-en' { param($d) foreach ($t in '12 Example Street', 'Sample Town', '', 'Dear Ms Example,', $en, "$en $en", 'Yours sincerely,', '', 'A. Sample') { (Add-Text $d $t -1).SpaceAfter = 6 }; $d.Paragraphs.Item(1).Alignment = 2; $d.Paragraphs.Item(2).Alignment = 2 }
Add-File 'L2/official-notice-zh' { param($d) $s = $d.PageSetup; $s.PaperSize = 7; $s.TopMargin = 105; $s.BottomMargin = 99; $s.LeftMargin = 79; $s.RightMargin = 74; $s.LayoutMode = 1; $s.LinesPage = 22; $p = Add-Text $d '关于开展年度检查工作的通知' -1; $p.Alignment = 1; $p.Range.Font.NameFarEast = '黑体'; $p.Range.Font.Size = 22; foreach ($t in '各有关单位：', $zh, "一、检查范围。$zh", "二、时间安排。$zh", '特此通知。') { $p = Add-Text $d $t -1; $p.Range.Font.NameFarEast = '仿宋'; $p.Range.Font.Size = 16; $p.Alignment = 3; if ($t -ne '各有关单位：') { $p.CharacterUnitFirstLineIndent = 2 } }; $p = Add-Text $d '二〇二四年五月六日' -1; $p.Range.Font.Size = 16; $p.Alignment = 2 }
Add-File 'L2/invoice-zh' { param($d) $p = Add-Text $d '报价单 Quotation' -1; $p.Alignment = 1; $p.Range.Font.Size = 18; $t = Add-Table $d 6 5; Set-Style $t (-155); $n = 0; foreach ($h in '序号', '品名', '数量', '单价', '金额') { $n++; $t.Cell(1, $n).Range.Text = $h }; $t.Rows.Item(1).Range.Font.Bold = 1; $t.Cell(6, 1).Merge($t.Cell(6, 4)); $t.Cell(6, 1).Range.Text = '合计'; [void](Add-Text $d '有效期 30 天。' -1) }
Add-File 'L2/minutes' { param($d) [void](Add-Text $d '会议纪要 Minutes' -2); [void](Add-Text $d "时间：2024-05-06`t地点：Room 3`t主持：Lee" -1); foreach ($i in 1..3) { [void](Add-Text $d "议题 $i Topic" -3); [void](Add-Text $d $mix -1); foreach ($x in 'Action A', '行动 B') { [void](Add-Text $d $x -49) } } }
Add-File 'L2/resume' { param($d) $p = Add-Text $d '李示例 Sample Li' -63; $t = Add-Table $d 4 2; $t.Columns.Item(1).Width = 110; $t.Columns.Item(2).Width = 330; foreach ($i in 1..4) { $t.Cell($i, 1).Range.Text = "20$(16 + $i)–20$(17 + $i)"; $t.Cell($i, 2).Range.Text = @($mix, $en)[$i % 2] }; foreach ($x in 'Skills', '语言') { [void](Add-Text $d $x -3); [void](Add-Text $d $mix -1) } }
Add-File 'L2/report-en' { param($d) [void](Add-Text $d 'Quarterly report' -63); Add-Chapters $d; [void]$d.Sections.Item(1).Footers.Item(1).PageNumbers.Add(1); $d.Sections.Item(1).Headers.Item(1).Range.Text = 'Sample Company' }

# Combined documents.
Add-File 'L3/contract-zh' { param($d) $p = Add-Text $d '采购合同 Purchase contract' -63; [void](Add-Text $d '甲方：示例公司　乙方：Sample Ltd.' -1); $t = $d.ListTemplates.Add($true); foreach ($i in 1, 2) { $l = $t.ListLevels.Item($i); $l.NumberFormat = @('第%1条', '%1.%2')[$i - 1]; $l.NumberStyle = @(37, 0)[$i - 1]; $l.TextPosition = 42; $l.TabPosition = 42 }; $d.Application.ActiveDocument > $null
  foreach ($c in 1..8) { $p = Add-Text $d "条款 Clause $c" -3; $p.Range.ListFormat.ApplyListTemplate($t, $true, 2); $p.Range.ListFormat.ListLevelNumber = 1; foreach ($s in 1..3) { $p = Add-Text $d @($zh, $mix, $en)[($c + $s) % 3] -1; $p.Range.ListFormat.ApplyListTemplate($t, $true, 2); $p.Range.ListFormat.ListLevelNumber = 2 } }
  foreach ($i in 5, 12, 20) { $r = $d.Paragraphs.Item($i).Range; $r.MoveEnd(1, -1) > $null; $r.Collapse(0); $note = $d.Footnotes.Add($r); $note.Range.Text = "说明 $i $mix" }; (Get-End $d).InsertBreak(2); $d.Sections.Item(2).PageSetup.Orientation = 1; $b = Add-Table $d 30 5; $b.Borders.Enable = 1; $b.Rows.Item(1).HeadingFormat = -1; $d.Sections.Item(1).Headers.Item(1).Range.Text = '合同编号 2024-001'; [void]$d.Sections.Item(1).Footers.Item(1).PageNumbers.Add(1)
  $d.TrackRevisions = $true; $d.Paragraphs.Item(6).Range.InsertBefore('（修订）'); [void]$d.Paragraphs.Item(10).Range.Words.Item(2).Delete(); $d.TrackRevisions = $false; [void]$d.Comments.Add($d.Paragraphs.Item(8).Range.Words.Item(1), '请确认 please check') }
Add-File 'L3/thesis-zh' { param($d) Add-Chapters $d; foreach ($i in 3, 9, 15, 22) { $r = $d.Paragraphs.Item($i).Range; $r.MoveEnd(1, -1) > $null; $r.Collapse(0); $note = $d.Footnotes.Add($r); $note.Range.Text = "作者，《书名》，第 $i 页。" }; foreach ($i in 1, 2) { $t = Add-Table $d 4 3; Set-Style $t (-155); $t.Range.InsertCaption('Table', " 数据 $i", '', 0); Add-Filler $d 2 }; $e = $d.Paragraphs.Item(6).Range; $d.Range(0, 0).InsertParagraphBefore(); Set-Style ($d.Paragraphs.Item(1)) (-1); [void]$d.TablesOfContents.Add($d.Range(0, 0), $true, 1, 3); $d.PageSetup.OddAndEvenPagesHeaderFooter = -1; $d.Sections.Item(1).Headers.Item(1).Range.Text = '论文题目'; $d.Sections.Item(1).Headers.Item(3).Range.Text = 'Thesis title'; [void]$d.Sections.Item(1).Footers.Item(1).PageNumbers.Add(1); $d.TablesOfContents.Item(1).Update() }
Add-File 'L3/newsletter' { param($d) $p = Add-Text $d '部门通讯 Newsletter' -63; (Get-End $d).InsertBreak(3); Add-Filler $d 14; $c = $d.Sections.Item(2).PageSetup.TextColumns; $c.SetCount(2); $c.LineBetween = -1; $s = $d.Shapes.AddTextbox(1, 180, 200, 130, 90, $d.Paragraphs.Item(6).Range); $s.TextFrame.TextRange.Text = "摘要 $mix"; $s.WrapFormat.Type = 0; $s.Fill.ForeColor.RGB = 0xCCFFFF; $x = $d.Paragraphs.Item(4).DropCap; $x.Position = 1; (Get-End $d).InsertBreak(3); $d.Sections.Item(3).PageSetup.TextColumns.SetCount(1); $t = Add-Table $d 4 4; Set-Style $t 'Grid Table 4 - Accent 1' }

if ($List) { $made.Keys; exit 0 }
$folder = (New-Item -ItemType Directory -Force $Out).FullName
$work = @($made.Keys | Where-Object { $_ -like $Only -and -not (Test-Path -LiteralPath (Join-Path $folder "$_.docx")) }); $left = $work.Count
# A small picture with four colours, made here so that nothing foreign gets into the files.
Add-Type -AssemblyName System.Drawing.Common
$png = Join-Path $folder 'picture.png'; $image = [Drawing.Bitmap]::new(60, 40)
for ($x = 0; $x -lt 60; $x++) { for ($y = 0; $y -lt 40; $y++) { $image.SetPixel($x, $y, [Drawing.Color]::FromArgb(255, $x * 4, $y * 6, $(if (($x / 15 + $y / 10) % 2 -lt 1) { 200 } else { 40 }))) } }
$image.Save($png); $image.Dispose()
$word = New-Object -ComObject Word.Application
try {
  $word.Visible = $false; $word.DisplayAlerts = 0; $word.AutomationSecurity = 3; $word.ScreenUpdating = $false
  "Word $($word.Version) build $($word.Build), $left of $($made.Count) files to write"; [IO.File]::WriteAllText((Join-Path $folder 'build.txt'), $word.Build)
  foreach ($name in $work) {
    if ($clock.Elapsed.TotalSeconds -gt $Seconds) { "$left files left, run the command again"; break }
    Set-Content -LiteralPath (Join-Path $folder 'step.txt') -Value $name
    $doc = $null; $path = Join-Path $folder "$name.docx"; [void](New-Item -ItemType Directory -Force (Split-Path $path))
    try {
      $doc = $word.Documents.Add('Normal', $false, 0, $true)
      if ($Font) { foreach ($part in $doc.DocumentTheme.ThemeFontScheme.MajorFont, $doc.DocumentTheme.ThemeFontScheme.MinorFont) { $part.Item(1).Name = $Font } }
      & $made[$name] $doc $png
      [void]$doc.Fields.Update()
      # The files must not name the person at this PC.
      $doc.RemovePersonalInformation = $true
      $mode = if ($name -match 'compatibility-(\d+)') { [int]$Matches[1] } else { 15 }
      $doc.SaveAs2($path, 12, $false, '', $false, '', $false, $false, $false, $false, $false, 0, $false, $false, 0, $false, $mode); $left--
    } catch { Add-Content -LiteralPath (Join-Path $folder 'failed.tsv') -Encoding utf8 -Value "$name`t$($_.Exception.Message.Replace("`r", ' ').Replace("`n", ' '))`t$($_.InvocationInfo.ScriptLineNumber):$($_.InvocationInfo.OffsetInLine)"; "failed $name" }
    finally { if ($doc) { $doc.Close(0) } }
  }
} finally {
  $word.Quit(0); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($word); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
"$left left after $([int]$clock.Elapsed.TotalSeconds)s"
