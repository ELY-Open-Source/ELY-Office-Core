# Records what Microsoft PowerPoint reads from each deck. Run it only through the Office lock.
param(
    [Parameter(Mandatory)][string]$Out,
    [Parameter(Mandatory)][string[]]$Decks,
    [switch]$Images,
    [int]$Width = 1920,
    [int]$Height = 1080
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 3
$yes = -1
$no = 0
# RPC_S_SERVER_UNAVAILABLE and RPC_S_CALL_FAILED: PowerPoint itself ended.
$gone = 0x800706BA, 0x800706BE

function Read-Value([scriptblock]$Get) {
    try { $value = & $Get } catch {
        $cause = $_.Exception
        while ($cause.InnerException) { $cause = $cause.InnerException }
        if ($cause.HResult -in $gone) { throw }
        return [ordered]@{ unreadable = ('0x{0:X8}' -f $cause.HResult) }
    }
    if ($value -is [single]) { return [math]::Round([double]$value, 4) }
    if ($value -is [double]) { return [math]::Round($value, 6) }
    # A list keeps its form even with one item or none.
    if ($value -is [array]) { return , $value }
    return $value
}

function Read-Fields($Source, [string[]]$Names) {
    $result = [ordered]@{}
    foreach ($name in $Names) { $result[$name] = Read-Value { $Source.$name } }
    return $result
}

function Read-Text($Frame) {
    $result = Read-Fields $Frame @('AutoSize', 'WordWrap', 'MarginLeft', 'MarginTop', 'MarginRight', 'MarginBottom',
        'VerticalAnchor', 'Orientation')
    $range = $Frame.TextRange
    $result.text = $range.Text
    $result.bounds = Read-Fields $range @('BoundLeft', 'BoundTop', 'BoundWidth', 'BoundHeight')
    $result.corners = Read-Value {
        [single]$x1 = [single]$y1 = [single]$x2 = [single]$y2 = 0
        [single]$x3 = [single]$y3 = [single]$x4 = [single]$y4 = 0
        # References to array elements are not written back, so each value needs its own variable.
        $range.RotatedBounds([ref]$x1, [ref]$y1, [ref]$x2, [ref]$y2, [ref]$x3, [ref]$y3, [ref]$x4, [ref]$y4)
        , @(($x1, $y1, $x2, $y2, $x3, $y3, $x4, $y4) | ForEach-Object { [math]::Round([double]$_, 4) })
    }
    $result.lines = @(for ($i = 1; $i -le $range.Lines().Count; $i++) {
        $line = $range.Lines($i, 1)
        $item = Read-Fields $line @('Text', 'Start', 'Length', 'BoundLeft', 'BoundTop', 'BoundWidth', 'BoundHeight')
        $item
    })
    $result.runs = @(for ($i = 1; $i -le $range.Runs().Count; $i++) {
        $run = $range.Runs($i, 1)
        $item = Read-Fields $run @('Start', 'Length')
        $item.font = Read-Fields $run.Font @('Name', 'NameFarEast', 'Size', 'Bold', 'Italic')
        $item.color = Read-Value { $run.Font.Fill.ForeColor.RGB }
        $item
    })
    $result.paragraphs = @(for ($i = 1; $i -le $range.Paragraphs().Count; $i++) {
        $paragraph = $range.Paragraphs($i, 1)
        $format = $paragraph.ParagraphFormat
        $item = Read-Fields $format @('Alignment', 'IndentLevel', 'FirstLineIndent', 'LeftIndent', 'SpaceBefore',
            'SpaceAfter', 'SpaceWithin', 'LineRuleWithin')
        $item.bullet = Read-Fields $format.Bullet @('Visible', 'Type', 'Style', 'Character')
        $item
    })
    return $result
}

function Read-Media($Shape) {
    $result = [ordered]@{ kind = Read-Value { $Shape.MediaType } }
    $format = $Shape.MediaFormat
    $result += Read-Fields $format @('Length', 'StartPoint', 'EndPoint', 'FadeInDuration', 'FadeOutDuration', 'Volume',
        'Muted', 'IsEmbedded', 'IsLinked')
    $result.bookmarks = @(for ($i = 1; $i -le $format.MediaBookmarks.Count; $i++) {
        Read-Fields $format.MediaBookmarks.Item($i) @('Name', 'Position')
    })
    $result.play = Read-Value {
        Read-Fields $Shape.AnimationSettings.PlaySettings @('PlayOnEntry', 'LoopUntilStopped', 'RewindMovie',
            'HideWhileNotPlaying', 'StopAfterSlides')
    }
    return $result
}

# Series.Formula ends PowerPoint 16.0.20625 unless the workbook is open, so ranges are checked in the file.
function Read-Chart($Chart) {
    $result = Read-Fields $Chart @('ChartType', 'HasTitle', 'HasLegend')
    $result.title = Read-Value { if ($Chart.HasTitle) { $Chart.ChartTitle.Text } }
    $result.series = Read-Value {
        , @(for ($i = 1; $i -le $Chart.SeriesCollection().Count; $i++) {
            $series = $Chart.SeriesCollection($i)
            [ordered]@{
                name = Read-Value { $series.Name }
                values = Read-Value { , @($series.Values) }
                categories = Read-Value { , @($series.XValues) }
            }
        })
    }
    $result.areas = [ordered]@{
        plot = Read-Fields $Chart.PlotArea @('InsideLeft', 'InsideTop', 'InsideWidth', 'InsideHeight')
        title = Read-Value { if ($Chart.HasTitle) { Read-Fields $Chart.ChartTitle @('Left', 'Top') } }
        legend = Read-Value { if ($Chart.HasLegend) { Read-Fields $Chart.Legend @('Left', 'Top', 'Width', 'Height') } }
    }
    return $result
}

function Read-Table($Table) {
    $rows = @(for ($r = 1; $r -le $Table.Rows.Count; $r++) { Read-Value { $Table.Rows.Item($r).Height } })
    $columns = @(for ($c = 1; $c -le $Table.Columns.Count; $c++) { Read-Value { $Table.Columns.Item($c).Width } })
    $cells = @(for ($r = 1; $r -le $rows.Count; $r++) {
        for ($c = 1; $c -le $columns.Count; $c++) {
            $cell = $Table.Cell($r, $c)
            [ordered]@{ row = $r; column = $c; merged = Read-Value { $cell.Merged }; text = Read-Value { $cell.Shape.TextFrame2.TextRange.Text } }
        }
    })
    return [ordered]@{ rows = $rows; columns = $columns; cells = $cells }
}

function Read-Shape($Shape) {
    $result = Read-Fields $Shape @('Id', 'Name', 'Type', 'AutoShapeType', 'Left', 'Top', 'Width', 'Height', 'Rotation',
        'HorizontalFlip', 'VerticalFlip', 'ZOrderPosition', 'Visible', 'AlternativeText')
    $kind = $Shape.Type
    if ($kind -eq 14) { $result.placeholder = Read-Fields $Shape.PlaceholderFormat @('Type', 'ContainedType') }
    if ($Shape.Connector -eq $yes) {
        $link = $Shape.ConnectorFormat
        $result.connector = Read-Fields $link @('Type', 'BeginConnected', 'EndConnected')
        if ($link.BeginConnected -eq $yes) {
            $result.connector.begin = @($link.BeginConnectedShape.Id, $link.BeginConnectionSite)
        }
        if ($link.EndConnected -eq $yes) { $result.connector.end = @($link.EndConnectedShape.Id, $link.EndConnectionSite) }
    } else {
        $result.sites = Read-Value { $Shape.ConnectionSiteCount }
    }
    if ($kind -eq 6) { $result.members = @(foreach ($item in $Shape.GroupItems) { Read-Shape $item }) }
    if ($kind -eq 13 -or $kind -eq 16) {
        $result.crop = Read-Value {
            Read-Fields $Shape.PictureFormat @('CropLeft', 'CropTop', 'CropRight', 'CropBottom')
        }
    }
    if ($kind -eq 16) { $result.media = Read-Media $Shape }
    $result.action = Read-Value {
        $click = $Shape.ActionSettings.Item(1)
        $action = [ordered]@{ action = $click.Action }
        if ($click.Action -eq 7) { $action.link = Read-Fields $click.Hyperlink @('Address', 'SubAddress') }
        if ($click.Action -eq 10) { $action.show = $click.SlideShowName }
        $action
    }
    if ($Shape.HasTable -eq $yes) { $result.table = Read-Table $Shape.Table }
    elseif ($Shape.HasChart -eq $yes) { $result.chart = Read-Chart $Shape.Chart }
    elseif ($kind -ne 6 -and $Shape.HasTextFrame -eq $yes -and $Shape.TextFrame2.HasText -eq $yes) {
        $result.textFrame = Read-Text $Shape.TextFrame2
    }
    return $result
}

function Read-Behavior($Behavior) {
    $kind = $Behavior.Type
    $result = [ordered]@{ type = $kind; timing = Read-Fields $Behavior.Timing @('Duration', 'TriggerDelayTime') }
    $detail = switch ($kind) {
        1 { Read-Fields $Behavior.MotionEffect @('FromX', 'FromY', 'ToX', 'ToY', 'ByX', 'ByY', 'Path') }
        3 { Read-Fields $Behavior.ScaleEffect @('FromX', 'FromY', 'ToX', 'ToY', 'ByX', 'ByY') }
        5 { Read-Fields $Behavior.PropertyEffect @('Property', 'From', 'To') }
        6 { Read-Fields $Behavior.CommandEffect @('Type', 'Command') }
        7 { Read-Fields $Behavior.FilterEffect @('Type', 'Subtype', 'Reveal') }
        8 { Read-Fields $Behavior.SetEffect @('Property', 'To') }
    }
    if ($detail) { $result.detail = $detail }
    return $result
}

function Read-Effect($Effect) {
    $result = Read-Fields $Effect @('Index', 'EffectType', 'Exit', 'DisplayName', 'Paragraph', 'TextRangeStart',
        'TextRangeLength')
    $result.shape = Read-Value { $Effect.Shape.Id }
    $timing = $Effect.Timing
    $result.timing = Read-Fields $timing @('TriggerType', 'TriggerDelayTime', 'Duration', 'RepeatCount', 'RepeatDuration',
        'RewindAtEnd', 'Restart', 'AutoReverse', 'Accelerate', 'Decelerate', 'TriggerBookmark')
    $result.timing.trigger = Read-Value { $trigger = $timing.TriggerShape; if ($trigger) { $trigger.Id } }
    $result.parameters = Read-Fields $Effect.EffectParameters @('Direction', 'Size', 'Relative')
    $result.information = Read-Fields $Effect.EffectInformation @('AfterEffect', 'BuildByLevelEffect', 'TextUnitEffect',
        'AnimateBackground', 'AnimateTextInReverse')
    $result.behaviors = Read-Value {
        , @(for ($i = 1; $i -le $Effect.Behaviors.Count; $i++) { Read-Behavior $Effect.Behaviors.Item($i) })
    }
    return $result
}

function Read-Sequence($Sequence) {
    , @(for ($i = 1; $i -le $Sequence.Count; $i++) { Read-Effect $Sequence.Item($i) })
}

function Read-Transition($Transition) {
    $result = Read-Fields $Transition @('EntryEffect', 'Duration', 'AdvanceOnClick', 'AdvanceOnTime', 'AdvanceTime', 'Speed',
        'Hidden', 'LoopSoundUntilNext')
    $result.sound = Read-Value { [ordered]@{ type = $Transition.SoundEffect.Type; name = $Transition.SoundEffect.Name } }
    return $result
}

function Read-Slide($Slide) {
    $result = Read-Fields $Slide @('SlideID', 'SlideIndex', 'SlideNumber', 'FollowMasterBackground', 'DisplayMasterShapes')
    $result.layout = Read-Value { $Slide.CustomLayout.Name }
    $result.design = Read-Value { $Slide.Design.Name }
    $result.shapes = @(foreach ($shape in $Slide.Shapes) { Read-Shape $shape })
    $result.notes = Read-Value {
        if ($Slide.HasNotesPage -ne $yes) { return $null }
        foreach ($shape in $Slide.NotesPage.Shapes) {
            if ($shape.Type -eq 14 -and $shape.PlaceholderFormat.Type -eq 2) { return $shape.TextFrame2.TextRange.Text }
        }
    }
    $result.comments = @(for ($i = 1; $i -le $Slide.Comments.Count; $i++) {
        $comment = $Slide.Comments.Item($i)
        $item = Read-Fields $comment @('Author', 'Text', 'Left', 'Top')
        $item.replies = Read-Value { , @(for ($j = 1; $j -le $comment.Replies.Count; $j++) { $comment.Replies.Item($j).Text }) }
        $item
    })
    $result.transition = Read-Transition $Slide.SlideShowTransition
    $timeline = $Slide.TimeLine
    $result.main = Read-Value { Read-Sequence $timeline.MainSequence }
    $result.interactive = Read-Value {
        , @(for ($i = 1; $i -le $timeline.InteractiveSequences.Count; $i++) {
            , (Read-Sequence $timeline.InteractiveSequences.Item($i))
        })
    }
    return $result
}

function Read-Deck($Presentation) {
    $setup = $Presentation.PageSetup
    $result = [ordered]@{ size = Read-Fields $setup @('SlideWidth', 'SlideHeight', 'FirstSlideNumber', 'NotesOrientation') }
    $result.masters = @(foreach ($design in $Presentation.Designs) {
        [ordered]@{
            name = Read-Value { $design.Name }
            shapes = Read-Value { $design.SlideMaster.Shapes.Count }
            layouts = Read-Value { , @(foreach ($layout in $design.SlideMaster.CustomLayouts) { $layout.Name }) }
            colors = Read-Value { , @(1..12 | ForEach-Object { $design.SlideMaster.Theme.ThemeColorScheme.Colors($_).RGB }) }
            fonts = Read-Value {
                $fonts = $design.SlideMaster.Theme.ThemeFontScheme
                [ordered]@{ major = $fonts.MajorFont.Item(1).Name; minor = $fonts.MinorFont.Item(1).Name }
            }
        }
    })
    $sections = $Presentation.SectionProperties
    $result.sections = @(for ($i = 1; $i -le $sections.Count; $i++) {
        [ordered]@{ name = $sections.Name($i); first = $sections.FirstSlide($i); count = $sections.SlidesCount($i) }
    })
    $show = $Presentation.SlideShowSettings
    $result.show = Read-Fields $show @('ShowType', 'LoopUntilStopped', 'ShowWithNarration', 'ShowWithAnimation', 'RangeType',
        'StartingSlide', 'EndingSlide', 'AdvanceMode')
    $named = $show.NamedSlideShows
    $result.customShows = @(for ($i = 1; $i -le $named.Count; $i++) {
        [ordered]@{ name = $named.Item($i).Name; slides = Read-Value { , @($named.Item($i).SlideIDs) } }
    })
    $result.slides = @(foreach ($slide in $Presentation.Slides) { Read-Slide $slide })
    return $result
}

$folder = (New-Item -ItemType Directory -Force $Out).FullName
function Start-Application {
    $app = New-Object -ComObject PowerPoint.Application
    $app.AutomationSecurity = 3
    $app.DisplayAlerts = 1
    return $app
}

$app = $null
$failed = 0
try {
    foreach ($deck in $Decks) {
        if (-not $app) { $app = Start-Application }
        $build = (Get-Item -LiteralPath (Join-Path $app.Path 'POWERPNT.EXE')).VersionInfo.FileVersion
        $path = (Resolve-Path -LiteralPath $deck).Path
        $name = [IO.Path]::GetFileNameWithoutExtension($path)
        $record = [ordered]@{
            application = "Microsoft PowerPoint $build"
            system = [Environment]::OSVersion.VersionString
            file = [IO.Path]::GetFileName($path)
            sha256 = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()
        }
        $presentation = $null
        $clock = [Diagnostics.Stopwatch]::StartNew()
        try {
            # The last argument forbids repair, so a damaged deck raises instead of opening changed.
            $presentation = $app.Presentations.Open2007($path, $yes, $no, $no, $no)
            $record.opened = $true
            $record += Read-Deck $presentation
            if ($Images) {
                $pages = (New-Item -ItemType Directory -Force (Join-Path $folder $name)).FullName
                foreach ($slide in $presentation.Slides) {
                    $slide.Export((Join-Path $pages ('{0:d3}.png' -f $slide.SlideIndex)), 'PNG', $Width, $Height)
                }
            }
        } catch {
            $failed++
            if (-not $record.Contains('opened')) { $record.opened = $false }
            $record.error = "$($_.Exception.Message) at line $($_.InvocationInfo.ScriptLineNumber)"
            if ($_.Exception.GetBaseException().HResult -in $gone) {
                $record.crashed = $true
                $presentation = $app = $null
            }
        } finally {
            if ($presentation) {
                $presentation.Close()
                [void][Runtime.InteropServices.Marshal]::ReleaseComObject($presentation)
            }
        }
        $record | ConvertTo-Json -Depth 32 | Set-Content -LiteralPath (Join-Path $folder "$name.json") -Encoding utf8NoBOM
        $state = if ($record.Contains('error')) { $record.error } else { 'read' }
        Write-Output ('{0} {1} {2:n1}s' -f $name, $state, $clock.Elapsed.TotalSeconds)
    }
} finally {
    if ($app) {
        $app.Quit()
        [void][Runtime.InteropServices.Marshal]::ReleaseComObject($app)
    }
    [GC]::Collect()
    [GC]::WaitForPendingFinalizers()
}
exit $(if ($failed) { 1 } else { 0 })
