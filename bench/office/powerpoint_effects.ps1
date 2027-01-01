param([Parameter(Mandatory)][string]$Out, [Parameter(Mandatory)][string]$Video)
$ErrorActionPreference = 'Stop'
$folder = (Resolve-Path -LiteralPath $Out).Path
$clip = (Resolve-Path -LiteralPath $Video).Path
$app = $null; $deck = $null
try {
    $app = New-Object -ComObject PowerPoint.Application
    $app.AutomationSecurity = 3
    $app.DisplayAlerts = 1
    Write-Output "build $($app.Version).$($app.Build)"
    $deck = $app.Presentations.Add(0)
    $blank = $deck.SlideMaster.CustomLayouts.Item(7)
    $script:n = 0
    function New-Page { $script:n++; $deck.Slides.AddSlide($script:n, $blank) }
    function Add-Movie($Slide) { $m = $Slide.Shapes.AddMediaObject2($clip, 0, -1, 50, 50, 320, 180); while ($Slide.TimeLine.MainSequence.Count) { $Slide.TimeLine.MainSequence.Item(1).Delete() }; $m }
    function Add-Box($Slide, $Left) { $Slide.Shapes.AddShape(1, $Left, 300, 100, 60) }
    function Try-Case([string]$Name, [scriptblock]$Body) {
        try { & $Body; Write-Output "page $script:n $Name" } catch { Write-Output "page $script:n $Name FAILED $($_.Exception.Message)" }
    }
    Try-Case 'inserted video untouched' { $s = New-Page; [void]$s.Shapes.AddMediaObject2($clip, 0, -1, 50, 50, 320, 180) }
    Try-Case 'main: fade click, play with 700, pause after 300, stop click' {
        $s = New-Page; $m = Add-Movie $s; $b = Add-Box $s 50; $q = $s.TimeLine.MainSequence
        [void]$q.AddEffect($b, 10, 0, 1)
        $e = $q.AddEffect($m, 83, 0, 2); $e.Timing.TriggerDelayTime = 0.7
        $e = $q.AddEffect($m, 84, 0, 3); $e.Timing.TriggerDelayTime = 0.3
        [void]$q.AddEffect($m, 85, 0, 1)
    }
    Try-Case 'automatic play after previous 1200' {
        $s = New-Page; $m = Add-Movie $s; $e = $s.TimeLine.MainSequence.AddEffect($m, 83, 0, 3); $e.Timing.TriggerDelayTime = 1.2 }
    Try-Case 'other shape clicked: play, pause, stop' {
        $s = New-Page; $m = Add-Movie $s; $i = 50
        foreach ($kind in 83, 84, 85) { $b = Add-Box $s $i; $i += 120; [void]$s.TimeLine.InteractiveSequences.Add().AddTriggerEffect($m, $kind, 4, $b) }
    }
    Try-Case 'media clicked: toggle plus fade of a box' {
        $s = New-Page; $m = Add-Movie $s; $b = Add-Box $s 50; $q = $s.TimeLine.InteractiveSequences.Add()
        [void]$q.AddTriggerEffect($m, 84, 4, $m); [void]$s.TimeLine.InteractiveSequences.Add().AddTriggerEffect($b, 10, 4, $m)
    }
    Try-Case 'bookmark: fade, pause and play from bookmark' {
        $s = New-Page; $m = Add-Movie $s; $b = Add-Box $s 50; [void]$m.MediaFormat.MediaBookmarks.Add(500, 'A')
        [void]$s.TimeLine.InteractiveSequences.Add().AddTriggerEffect($b, 10, 5, $m, 'A')
        [void]$s.TimeLine.InteractiveSequences.Add().AddTriggerEffect($m, 84, 5, $m, 'A')
        [void]$s.TimeLine.InteractiveSequences.Add().AddTriggerEffect($m, 149, 4, $b, 'A')
    }
    Try-Case 'play settings: loop, rewind, hide, stop after 3 slides' {
        $s = New-Page; $m = Add-Movie $s; [void]$s.TimeLine.MainSequence.AddEffect($m, 83, 0, 2)
        $p = $m.AnimationSettings.PlaySettings; $p.LoopUntilStopped = -1; $p.RewindMovie = -1; $p.HideWhileNotPlaying = -1; $p.StopAfterSlides = 3
    }
    Try-Case 'play with repeat 3 and rewind' {
        $s = New-Page; $m = Add-Movie $s; $e = $s.TimeLine.MainSequence.AddEffect($m, 83, 0, 1); $e.Timing.RepeatCount = 3; $e.Timing.RewindAtEnd = -1 }
    foreach ($size in 25, 200, 400) { Try-Case "grow $size" {
        $s = New-Page; $b = Add-Box $s 50; $e = $s.TimeLine.MainSequence.AddEffect($b, 59, 0, 1); $e.EffectParameters.Size = $size } }
    Try-Case 'grow twice, repeated and reversed' {
        $s = New-Page; $b = Add-Box $s 50; $e = $s.TimeLine.MainSequence.AddEffect($b, 59, 0, 1); $e.Timing.RepeatCount = 2.5; $e.Timing.AutoReverse = -1; [void]$s.TimeLine.MainSequence.AddEffect($b, 59, 0, 3) }
    foreach ($id in 1..148) { foreach ($leaving in 0, 1) {
        $s = New-Page; $b = Add-Box $s 50; $b.TextFrame2.TextRange.Text = 'ab cd'
        try {
            $e = $s.TimeLine.MainSequence.AddEffect($b, $id, 0, 1)
            if ($leaving) { $e.Exit = -1 }
            Write-Output "page $script:n preset $id exit $leaving $($e.DisplayName)"
        } catch { $s.Delete(); $script:n-- }
    } }
    $deck.SaveCopyAs((Join-Path $folder 'authored.pptx'), 24)
} finally {
    if ($deck) { $deck.Saved = -1; $deck.Close(); [void][Runtime.InteropServices.Marshal]::ReleaseComObject($deck) }
    if ($app) { $app.Quit(); [void][Runtime.InteropServices.Marshal]::ReleaseComObject($app) }
    [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
