# Say where PowerPoint draws the first shape of the second slide of each deck in $Root/cut, and draw that slide.
# Run through .tools/office.py powerpoint.
param([Parameter(Mandatory)][string]$Root)
$Root = $Root.Replace('/', '\')
$app = New-Object -ComObject PowerPoint.Application; $app.DisplayAlerts = 1; $app.AutomationSecurity = 3
try {
  "build $($app.Version).$($app.Build)"
  foreach ($file in Get-ChildItem "$Root\cut\*.pptx") {
    $deck = $null
    try { $deck = $app.Presentations.Open($file.FullName, -1, 0, 0) } catch { "$($file.BaseName)|no|$($_.Exception.Message.Split("`n")[0])"; continue }
    $slide = $deck.Slides.Item(2)
    if ($slide.Shapes.Count -eq 0) { "$($file.BaseName)|no|0" } else {
      $s = $slide.Shapes.Item(1); $n = { param($v) ([double]$v).ToString('0.###', [Globalization.CultureInfo]::InvariantCulture) }
      $slide.Export("$Root\cut\$($file.BaseName).png", 'PNG', 1280, 720)
      "$($file.BaseName)|$(& $n $s.Left)|$(& $n $s.Top)|$(& $n $s.Width)|$(& $n $s.Height)|size $(& $n $s.TextFrame.TextRange.Font.Size) visible $($s.Visible) text $($s.TextFrame.TextRange.Text)"
    }
    $deck.Close()
  }
} finally { $app.Quit(); [void][Runtime.InteropServices.Marshal]::ReleaseComObject($app) }
