# Records what Word finds in each file. Run it through the machine's Office lock.
# It closes Word by itself after about -Seconds and exits with 10 while work is left. The same command then goes on.
param([Parameter(Mandatory)][string]$List, [Parameter(Mandatory)][string]$Out, [switch]$NoText, [switch]$Pdf, [switch]$Lines,
    [switch]$Boxes, [switch]$Points, [int]$Seconds = 240, [int]$Section = 25, [ValidateSet('content', 'pages', 'all')][string]$Depth = 'all')
$ErrorActionPreference = 'Stop'
$session = [Diagnostics.Stopwatch]::StartNew()
if (-not $IsWindows -or -not [type]::GetTypeFromProgID('Word.Application')) { 'skipped: Microsoft Word is not installed'; exit 0 }
$files = @(Get-Content -LiteralPath $List -Encoding utf8 | Where-Object { $_ })
$Out = (New-Item -ItemType Directory -Force $Out).FullName
$trace = Join-Path $Out 'step.txt'
# The last step survives a crash of Word.
function Step($text) { $script:step = $text; Set-Content -LiteralPath $trace -Value $text -Encoding utf8 }
function Read-Items($items, [scriptblock]$read) { $found = @(foreach ($item in $items) { & $read $item }); , $found }
function Read-Story($doc) {
    $parts = @(foreach ($story in $doc.StoryRanges) {
        $at = $story
        while ($at) { [ordered]@{ kind = $at.StoryType; text = $at.Text }; $at = $at.NextStoryRange }
    })
    , $parts
}
function Save($value, $path) {
    # A renamed file is complete, so a stopped session never leaves half a result.
    $value | ConvertTo-Json -Depth 8 -Compress | Set-Content -LiteralPath "$path.new" -Encoding utf8
    Move-Item -LiteralPath "$path.new" -Destination $path -Force
}
# Fragments come from the page rectangles. Range.Information is about 100 times slower on long files,
# so it only checks samples. Document.GoTo crashes Word 16.0.20625 without a window.
function Read-Section($doc, $from, $to, $total, $begin) {
    $fragments = [System.Collections.Generic.List[object]]::new()
    $end = $begin
    for ($n = $from; $n -le $to; $n++) {
        foreach ($box in $doc.ActiveWindow.ActivePane.Pages.Item($n).Rectangles) {
            if ($box.RectangleType -ne 0) { continue }
            $range = $box.Range
            $story = $range.StoryType
            $starts = @(if ($story -eq 1) { if ($Lines) { foreach ($line in $box.Lines) { $line.Range.Start } } else { $range.Start } })
            $boxes = @(if ($Boxes) { foreach ($line in $box.Lines) { , @($line.Range.Start, $line.Range.End, $line.Left, $line.Top, $line.Width, $line.Height) } })
            if ($story -eq 1) { $end = [Math]::Max($end, $range.End) }
            $fragments.Add(@($n, $story, $range.Start, $range.End, ($Lines ? $box.Lines.Count : $null), $box.Left, $box.Top, $box.Width, $box.Height, $starts, $boxes))
        }
    }
    if ($to -eq $total) { $end = $doc.Content.End }
    $paragraphs = [System.Collections.Generic.List[object]]::new()
    if ($end -gt $begin) {
        foreach ($p in $doc.Range($begin, $end).Paragraphs) {
            $r = $p.Range
            if ($r.Start -lt $begin) { continue }
            $text = $r.Text
            $paragraphs.Add(@($r.Start, $r.End, $text) + @(if ($text -eq "`r`a") { [bool]$r.Information(31) }))
        }
    }
    $every = [Math]::Max(1, [Math]::Ceiling($paragraphs.Count / 15))
    $checks = @(for ($i = 0; $i -lt $paragraphs.Count; $i += $every) {
        $start, $stop = $paragraphs[$i][0], $paragraphs[$i][1]
        $first, $last = $doc.Range($start, $start), $doc.Range($stop - 1, $stop - 1)
        , @($start, $first.Information(3), $last.Information(3), $doc.Range($start, $stop).ComputeStatistics(1), $first.Information(6))
    })
    # Word starts and East Asian characters, for small files whose text has no hidden field codes.
    $points = @(if ($Points) { foreach ($p in $paragraphs) {
        for ($i = 0; $i -lt $p[2].Length; $i++) {
            if ($i -gt 0 -and $p[2][$i - 1] -notin ' ', "`t" -and [int]$p[2][$i] -lt 0x2e80 -or $p[0] + $i -ge $p[1]) { continue }
            $at = $doc.Range($p[0] + $i, $p[0] + $i)
            , @(($p[0] + $i), $at.Information(3), $at.Information(5), $at.Information(6))
        }
    } })
    [ordered]@{ from = $from; to = $to; end = $end; points = $points; fragments = $fragments; paragraphs = $paragraphs; checks = $checks }
}
function Read-Layout($doc, $name) {
    Step 'count pages'
    $total = $doc.ComputeStatistics(2)
    if ($Depth -eq 'pages') { return [ordered]@{ pages = $total } }
    $folder = Join-Path $Out "$name.sections"
    New-Item -ItemType Directory -Force $folder | Out-Null
    $layout = [ordered]@{ pages = $total; lines = [bool]$Lines; fragments = @(); paragraphs = @(); checks = @(); points = @() }
    $begin = 0
    for ($from = 1; $from -le $total; $from += $Section) {
        $path = Join-Path $folder ('{0:d5}.json' -f $from)
        if (-not (Test-Path -LiteralPath $path)) {
            if ($session.Elapsed.TotalSeconds -gt $Seconds) { return $null }
            Step "$name page $from"
            $to = [Math]::Min($total, $from + $Section - 1)
            Save (Read-Section $doc $from $to $total $begin) $path
        }
        $part = Get-Content -LiteralPath $path -Raw -Encoding utf8 | ConvertFrom-Json -NoEnumerate
        if ($part.to -ne [Math]::Min($total, $from + $Section - 1)) { throw "section $from belongs to another run" }
        foreach ($key in 'fragments', 'paragraphs', 'checks', 'points') { $layout[$key] += $part.$key }
        $begin = $part.end
    }
    $layout
}
$script:code = 0
function Read-Files {
    $word = $null
    $crashed = $false
    try {
        Step 'start Word'
        $word = New-Object -ComObject Word.Application
        $word.Visible = $false
        $word.DisplayAlerts = 0
        $word.AutomationSecurity = 3
        $word.ScreenUpdating = $false
        $build = "$($word.Version) $($word.Build)"
        $printer = $word.ActivePrinter
        foreach ($file in $files) {
            $name = [IO.Path]::GetFileName($file)
            if (Test-Path -LiteralPath (Join-Path $Out "$name.json")) { continue }
            if ($session.Elapsed.TotalSeconds -gt $Seconds) { $script:code = 10; break }
            $clock = [Diagnostics.Stopwatch]::StartNew()
            $record = [ordered]@{ file = $name; build = $build; printer = $printer; opened = $false }
            $doc = $null
            try {
                # A damaged file is refused here because repair is off.
                Step "open"
                $doc = $word.Documents.Open($file, $false, $true, $false, '', '', $false, '', '', 0, 0, $true, $false, 0, $true)
                $record.opened = $true
                Step 'view'
                $doc.ActiveWindow.View.Type = 3
                $filter = $doc.ActiveWindow.View.RevisionsFilter
                $kept = $filter.Markup, $filter.View
                $filter.Markup = 0
                $filter.View = 0
                Step 'repaginate'
                $doc.Repaginate()
                Step 'counts'
                $doc.Bookmarks.ShowHidden = $true
                $record.mode = $doc.CompatibilityMode
                $record.counts = [ordered]@{
                    paragraphs = $doc.Paragraphs.Count; tables = $doc.Tables.Count; inline = $doc.InlineShapes.Count
                    shapes = $doc.Shapes.Count; footnotes = $doc.Footnotes.Count; endnotes = $doc.Endnotes.Count
                    comments = $doc.Comments.Count; revisions = $doc.Revisions.Count; bookmarks = $doc.Bookmarks.Count
                    fields = $doc.Fields.Count; sections = $doc.Sections.Count; equations = $doc.OMaths.Count
                    controls = $doc.ContentControls.Count; contents = $doc.TablesOfContents.Count
                }
                if ($Depth -ne 'pages' -and -not $NoText) {
                    Step 'content'
                    $record.stories = Read-Story $doc
                    $record.tables = Read-Items $doc.Tables { param($t)
                        [ordered]@{ rows = $t.Rows.Count; columns = $t.Columns.Count; uniform = $t.Uniform; level = $t.NestingLevel
                            cells = Read-Items $t.Range.Cells { param($c)
                                [ordered]@{ row = $c.RowIndex; column = $c.ColumnIndex; width = $c.Width; text = $c.Range.Text } } } }
                    $record.footnotes = Read-Items $doc.Footnotes { param($n) [ordered]@{ at = $n.Reference.Start; text = $n.Range.Text } }
                    $record.endnotes = Read-Items $doc.Endnotes { param($n) [ordered]@{ at = $n.Reference.Start; text = $n.Range.Text } }
                    $record.comments = Read-Items $doc.Comments { param($c)
                        [ordered]@{ author = $c.Author; text = $c.Range.Text; scope = $c.Scope.Text; replies = $c.Replies.Count
                            reply = [bool]$c.Ancestor; done = $c.Done } }
                    $record.revisions = Read-Items $doc.Revisions { param($r)
                        [ordered]@{ kind = $r.Type; author = $r.Author; text = $r.Range.Text } }
                    $record.bookmarks = Read-Items $doc.Bookmarks { param($b) [ordered]@{ name = $b.Name; text = $b.Range.Text } }
                    $record.fields = Read-Items $doc.Fields { param($f)
                        [ordered]@{ kind = $f.Type; code = $f.Code.Text; result = $f.Result.Text; locked = $f.Locked } }
                    $record.sections = Read-Items $doc.Sections { param($s)
                        $page = $s.PageSetup
                        [ordered]@{ width = $page.PageWidth; height = $page.PageHeight; top = $page.TopMargin; left = $page.LeftMargin
                            columns = $page.TextColumns.Count; start = $page.SectionStart
                            headers = Read-Items $s.Headers { param($h) [ordered]@{ kind = $h.Index; own = -not $h.LinkToPrevious; exists = $h.Exists; text = $h.Range.Text } }
                            footers = Read-Items $s.Footers { param($h) [ordered]@{ kind = $h.Index; own = -not $h.LinkToPrevious; exists = $h.Exists; text = $h.Range.Text } } } }
                    $record.inline = Read-Items $doc.InlineShapes { param($i)
                        [ordered]@{ kind = "inline $($i.Type)"; width = $i.Width; height = $i.Height } }
                    $record.shapes = Read-Items $doc.Shapes { param($i)
                        [ordered]@{ kind = "float $($i.Type)"; width = $i.Width; height = $i.Height; wrap = $i.WrapFormat.Type
                            x = $i.Left; y = $i.Top; page = $i.Anchor.Information(3) } }
                }
                if ($Depth -ne 'content') {
                    $record.layout = Read-Layout $doc $name
                    if (-not $record.layout) { $script:code = 10 }
                }
                if ($Pdf) { $doc.ExportAsFixedFormat((Join-Path $Out "$name.pdf"), 17) }
                $filter.Markup, $filter.View = $kept
            } catch {
                $record.error = "$($_.Exception.Message) at $($_.InvocationInfo.ScriptLineNumber)"
                $record.step = $script:step
                # RPC failures mean that Word is gone. Later files are not tried.
                $crashed = $_.Exception.HResult -in -2147023174, -2147023170, -2147417848
            } finally {
                if ($doc -and -not $crashed) { $doc.Close(0) }
                if ($doc -and [Runtime.InteropServices.Marshal]::IsComObject($doc)) { [void][Runtime.InteropServices.Marshal]::ReleaseComObject($doc) }
            }
            $record.seconds = $clock.Elapsed.TotalSeconds
            if ($script:code -eq 10) { "$name unfinished after $([int]$record.seconds)s"; break }
            Save $record (Join-Path $Out "$name.json")
            "$name opened=$($record.opened) pages=$($record.layout.pages) $([int]$record.seconds)s $($record.step) $($record.error)"
            if ($crashed) { $script:code = 4; break }
        }
    } finally {
        if ($word) {
            if (-not $crashed) { $word.Quit(0) }
            if ([Runtime.InteropServices.Marshal]::IsComObject($word)) { [void][Runtime.InteropServices.Marshal]::ReleaseComObject($word) }
        }
    }
}
Read-Files
# Wrappers of the function above keep Word alive until they are collected.
foreach ($pass in 1, 2) { [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
exit $script:code
