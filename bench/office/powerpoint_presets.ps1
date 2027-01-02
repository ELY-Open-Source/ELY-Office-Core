# Saves the preset deck of powerpoint_presets.py as PDF and notes where its letters stand.
# Run it only through the Office lock.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath $Folder).Path
$app = New-Object -ComObject PowerPoint.Application
$app.AutomationSecurity = 3
$app.DisplayAlerts = 1
$deck = $null
try {
    $deck = $app.Presentations.Open2007((Join-Path $root 'presets.pptx'), -1, 0, 0, 0)
    $deck.SaveCopyAs((Join-Path $root 'presets.pdf'), 32)
    $rows = foreach ($slide in $deck.Slides) {
        foreach ($s in $slide.Shapes) {
            $r = $s.TextFrame.TextRange
            [ordered]@{ slide = $slide.SlideIndex; name = $s.Name; left = $s.Left; top = $s.Top; text = @($r.BoundLeft, $r.BoundTop, $r.BoundWidth, $r.BoundHeight); adjust = @(for ($i = 1; $i -le $s.Adjustments.Count; $i++) { $s.Adjustments.Item($i) }) }
        }
    }
    @{ build = $app.Build; version = $app.Version; rows = @($rows) } | ConvertTo-Json -Depth 5 -Compress | Set-Content "$root/shapes.json" -Encoding utf8NoBOM
    "slides $($deck.Slides.Count) shapes $($rows.Count)"
} finally {
    if ($deck) { $deck.Close() }
    $app.Quit()
}
