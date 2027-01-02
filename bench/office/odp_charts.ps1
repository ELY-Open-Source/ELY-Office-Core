param([Parameter(Mandatory)][string]$Dir)
# PowerPoint takes the slide of each deck into a new deck of its own, saves that as ODP and opens it again.
# For every chart: kind, names and values of the series before and after.
$ErrorActionPreference = 'Stop'
function Get-Charts($deck) {
  foreach ($slide in $deck.Slides) { foreach ($shape in $slide.Shapes) { if ($shape.HasChart) {
    $chart = $shape.Chart; $all = @()
    for ($i = 1; $i -le $chart.SeriesCollection().Count; $i++) { $s = $chart.SeriesCollection($i); $all += "$($s.Name)[$($s.ChartType),$($s.AxisGroup)]=$($s.Values -join ',')" }
    $all -join ' ; '
  } } }
}
$app = New-Object -ComObject PowerPoint.Application
try {
  $app.DisplayAlerts = 1; $app.AutomationSecurity = 3
  "# PowerPoint $($app.Version).$($app.Build)"
  foreach ($file in Get-ChildItem $Dir -Filter *.pptx | Sort-Object Name) {
    $deck = $null
    try {
      $deck = $app.Presentations.Add(0); [void]$deck.Slides.InsertFromFile($file.FullName, 0, 1, 1)
      $made = Get-Charts $deck; $deck.RemovePersonalInformation = -1
      $deck.SaveAs("$Dir\$($file.BaseName).odp", 35); $deck.Close(); $deck = $null
      $deck = $app.Presentations.Open("$Dir\$($file.BaseName).odp", -1, 0, 0); $back = Get-Charts $deck
      if ($made -eq $back) { "$($file.BaseName) | same | $made" } else { "$($file.BaseName) | made $made | back $back" }
      $deck.Slides.Item(1).Export("$Dir\$($file.BaseName).png", 'PNG', 1280, 720)
    } catch { "failed $($file.BaseName) $($_.Exception.Message)" } finally { if ($deck) { $deck.Close() } }
  }
} finally { $app.Quit() }
