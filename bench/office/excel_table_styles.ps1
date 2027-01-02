# List every built-in table and pivot style of Excel: the font, fill and borders of each element by theme color and tint.
# Run through .tools/office.py.
param([Parameter(Mandatory)][string]$Out)
$ErrorActionPreference = 'Stop'
function Show($Value) { if ($null -eq $Value -or $Value -is [DBNull]) { '-' } else { [string]::Format([cultureinfo]::InvariantCulture, '{0}', $Value) } }
function Show-Color($Item) {
  try { $theme = $Item.ThemeColor } catch { $theme = $null }
  $tint = try { $Item.TintAndShade } catch { $null }
  $rgb = try { $v = [int]$Item.Color; '{0:X2}{1:X2}{2:X2}' -f ($v -band 255), (($v -shr 8) -band 255), (($v -shr 16) -band 255) } catch { '-' }
  "$(Show $theme) $(Show $tint) $rgb"
}
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.EnableEvents = $false
  $book = $excel.Workbooks.Add()
  $to = [IO.StreamWriter]::new($Out, $false, [Text.UTF8Encoding]::new($false)); $to.NewLine = "`n"
  try {
    $to.WriteLine("build $($excel.Version).$($excel.Build)")
    foreach ($style in $book.TableStyles) {
      for ($kind = 0; $kind -le 28; $kind++) {
        $element = try { $style.TableStyleElements.Item($kind) } catch { $null }
        if ($null -eq $element -or -not $element.HasFormat) { continue }
        $parts = @($style.Name, $kind, "stripe=$(Show $element.StripeSize)",
          "font=$(Show $element.Font.Bold) $(Show $element.Font.Italic) $(Show-Color $element.Font)",
          "fill=$(Show $element.Interior.Pattern) $(Show-Color $element.Interior)")
        foreach ($edge in 7..12) {
          $line = $element.Borders.Item($edge)
          if ($line.LineStyle -isnot [DBNull] -and $line.LineStyle -ne -4142) { $parts += "edge$edge=$($line.LineStyle) $(Show $line.Weight) $(Show-Color $line)" }
        }
        $to.WriteLine($parts -join "`t")
      }
    }
  } finally { $to.Dispose() }
  $book.Close($false)
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
