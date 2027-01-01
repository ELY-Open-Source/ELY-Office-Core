# Word makes tracked files, then accepts all and rejects all in a copy of each. word_review.py starts this.
param([Parameter(Mandatory)][string]$Moved, [Parameter(Mandatory)][string]$Out)
$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory -Force $Out | Out-Null
$word = $null
$results = [ordered]@{}
function State($doc) {
    [ordered]@{
        paragraphs = @(foreach ($p in $doc.Paragraphs) { [ordered]@{ text = $p.Range.Text; align = $p.Alignment; left = $p.LeftIndent
            style = $p.Style.NameLocal; bold = $p.Range.Bold; list = $p.Range.ListFormat.ListType; table = [bool]$p.Range.Information(12) } })
        revisions = @(foreach ($r in $doc.Revisions) { [ordered]@{ kind = $r.Type; start = $r.Range.Start; end = $r.Range.End; text = $r.Range.Text } })
        rows = @(foreach ($t in $doc.Tables) { $t.Rows.Count }); sections = $doc.Sections.Count
    }
}
# The user's name must not get into a file that is kept.
function Store($doc, $name) { $doc.RemovePersonalInformation = $true; $doc.SaveAs2((Join-Path $Out "$name.docx"), 12, $false, '', $false) }
function Case($name, $text, [scriptblock]$prepare, [scriptblock]$change) {
    $doc = $null
    try {
        if ($text) {
            $doc = $word.Documents.Add(); $doc.TrackRevisions = $false; $doc.Content.Text = $text
            . $prepare $doc; $doc.TrackRevisions = $true; . $change $doc; $doc.TrackRevisions = $false
        } else { $doc = $word.Documents.Open($Moved, $false, $true, $false) }
        $found = [ordered]@{ before = State $doc }
        Store $doc $name
        $doc.Revisions.AcceptAll(); $found.accept = State $doc; Store $doc "$name-accept"
        $doc.Close(0); $doc = $null
        $doc = $word.Documents.Open((Join-Path $Out "$name.docx"), $false, $true, $false)
        $doc.Revisions.RejectAll(); $found.reject = State $doc; Store $doc "$name-reject"
        $script:results[$name] = $found
    } catch { $script:results[$name] = [ordered]@{ error = "$($_.Exception.Message) at $($_.InvocationInfo.ScriptLineNumber)" } }
    finally { if ($doc) { $doc.Close(0) } }
}
$three = "First one`rSecond two`rThird three`rFourth four"
$look = { param($d) $d.Paragraphs.Item(1).Alignment = 1; $d.Paragraphs.Item(2).Alignment = 2; $d.Paragraphs.Item(2).LeftIndent = 36
    $d.Paragraphs.Item(2).Style = $d.Styles.Item(-2); $d.Paragraphs.Item(3).LeftIndent = 72 }
$grid = { param($d) $t = $d.Tables.Add($d.Paragraphs.Item(2).Range, 3, 2)
    foreach ($r in 1..3) { foreach ($c in 1, 2) { $t.Cell($r, $c).Range.Text = "R${r}C$c" } } }
try {
    $word = New-Object -ComObject Word.Application
    $word.Visible = $false; $word.DisplayAlerts = 0; $word.AutomationSecurity = 3
    Case 'mark' $three $look { param($d) [void]$d.Range(9, 10).Delete() }
    Case 'mark-and-tail' $three $look { param($d) [void]$d.Range(5, 10).Delete() }
    Case 'mark-and-head' $three $look { param($d) [void]$d.Range(9, 17).Delete() }
    Case 'whole-first' $three $look { param($d) [void]$d.Range(0, 10).Delete() }
    Case 'whole-second' $three $look { param($d) [void]$d.Paragraphs.Item(2).Range.Delete() }
    Case 'two-marks' $three $look { param($d) [void]$d.Range(5, 24).Delete() }
    Case 'last' $three $look { param($d) $r = $d.Paragraphs.Item(4).Range; [void]$d.Range($r.Start - 1, $r.End - 1).Delete() }
    Case 'empty-first' "`rSecond two`rThird three" $look { param($d) [void]$d.Range(0, 1).Delete() }
    Case 'split' $three $look { param($d) $d.Range(15, 15).InsertParagraphAfter() }
    Case 'new-paragraph' $three $look { param($d) $d.Range(10, 10).InsertBefore("New text`r") }
    Case 'paragraph-format' $three $look { param($d) $d.Paragraphs.Item(1).Alignment = 3; $d.Paragraphs.Item(2).Style = $d.Styles.Item(-3)
        $d.Paragraphs.Item(3).LeftIndent = 18; $d.Paragraphs.Item(3).SpaceAfter = 30; [void]$d.Paragraphs.Item(4).Range.ListFormat.ApplyBulletDefault() }
    Case 'format-and-text' $three $look { param($d) $d.Range(0, 5).Bold = 1; [void]$d.Range(2, 4).Delete(); $d.Range(7, 7).InsertAfter('abc'); $d.Range(6, 9).Italic = 1 }
    Case 'row-deleted' $three $grid { param($d) $d.Tables.Item(1).Rows.Item(2).Delete() }
    Case 'row-inserted' $three $grid { param($d) $r = $d.Tables.Item(1).Rows.Add(); $r.Cells.Item(1).Range.Text = 'new' }
    Case 'table-deleted' $three $grid { param($d) $d.Tables.Item(1).Delete() }
    Case 'cell-text' $three $grid { param($d) $d.Tables.Item(1).Cell(2, 1).Range.Text = 'other' }
    Case 'relocated' $three $look { param($d) $d.TrackMoves = $true; $d.ActiveWindow.View.Type = 2; $d.Paragraphs.Item(3).Range.Relocate(0); $d.ActiveWindow.View.Type = 3 }
    Case 'moved' '' $null $null
} catch { $results['error'] = "$($_.Exception.Message) at $($_.InvocationInfo.ScriptLineNumber)" }
finally {
    $results | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $Out 'results.json') -Encoding utf8
    if ($word) { $word.Quit(0); [void][Runtime.InteropServices.Marshal]::ReleaseComObject($word) }
}
foreach ($pass in 1, 2) { [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
foreach ($key in $results.Keys) { if ($results[$key].error) { "${key}: $($results[$key].error)" } }
if ($results['error']) { $results['error']; exit 1 }
'finished'
