# What Excel shows in every cell of pivot tables with built-in styles: fill, bold, font color and borders.
param([string]$Out)
$ErrorActionPreference = 'Stop'
$app = New-Object -ComObject Excel.Application
try {
  $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.AskToUpdateLinks = $false
  $lines = [Collections.Generic.List[string]]::new(); $lines.Add("# Excel $($app.Version).$($app.Build): sheet, style, cell, fill, bold, font, left, top, bottom, right")
  $wb = $app.Workbooks.Add(); $data = $wb.Worksheets.Item(1); $data.Name = 'Data'; $c = 1
  foreach ($h in 'Region', 'Product', 'Seller', 'Units') { $data.Cells.Item(1, $c).Formula = $h; $c++ }
  $regions = 'North', 'South', 'East'; $products = 'Pen', 'Ink'; $sellers = 'Ada', 'Bo'
  for ($i = 0; $i -lt 18; $i++) { $line = $regions[($i * 7) % 3], $products[($i * 5) % 2], $sellers[[int][Math]::Floor($i / 3) % 2], (1 + ($i * 11) % 17); for ($c = 0; $c -lt 4; $c++) { $data.Cells.Item($i + 2, $c + 1).Formula = [string]$line[$c] } }
  $cache = $wb.PivotCaches().Create(1, "'Data'!R1C1:R19C4")
  function Pivot($name, [string[]]$rows, [string[]]$columns, [int]$form = 0, [int]$values = 1) {
    $ws = $wb.Worksheets.Add([Type]::Missing, $wb.Worksheets.Item($wb.Worksheets.Count)); $ws.Name = $name
    $pt = $cache.CreatePivotTable("'$name'!R4C2", "P-$name")
    foreach ($f in $rows) { $pt.PivotFields($f).Orientation = 1 }; foreach ($f in $columns) { if ($f) { $pt.PivotFields($f).Orientation = 2 } }
    [void]$pt.AddDataField($pt.PivotFields('Units'), 'Sum', -4157); if ($values -gt 1) { [void]$pt.AddDataField($pt.PivotFields('Units'), 'Count', -4112) }
    $pt.RowAxisLayout($form); return $pt
  }
  function Rgb($v) { $v = [int]$v; '{0:x2}{1:x2}{2:x2}' -f ($v -band 255), (($v -shr 8) -band 255), (($v -shr 16) -band 255) }
  function Look($pt, $style) {
    $pt.TableStyle2 = $style; $ws = $pt.Parent; $area = $pt.TableRange2; $r0 = $area.Row - 1; $c0 = $area.Column - 1
    for ($r = $r0; $r -le $r0 + $area.Rows.Count + 1; $r++) { for ($c = $c0; $c -le $c0 + $area.Columns.Count + 1; $c++) {
      $f = $ws.Cells.Item($r, $c).DisplayFormat
      $edges = foreach ($e in 7, 8, 9, 10) { $b = $f.Borders.Item($e); if ($b.LineStyle -eq -4142) { '-' } else { "$($b.LineStyle):$($b.Weight):$(Rgb $b.Color)" } }
      $fill = if ($f.Interior.Pattern -eq -4142) { '-' } else { Rgb $f.Interior.Color }
      $script:lines.Add((@($ws.Name, $style, "$r,$c", $fill, [int][bool]$f.Font.Bold, (Rgb $f.Font.Color)) + $edges) -join "`t")
    } }
  }
  $kinds = @(
    (Pivot 'one' 'Region' @()), (Pivot 'compact' 'Region', 'Product', 'Seller' @()), (Pivot 'tabular' 'Region', 'Product', 'Seller' @() 1), (Pivot 'outline' 'Region', 'Product', 'Seller' @() 2),
    (Pivot 'columns' 'Region' 'Product'), (Pivot 'two-columns' 'Region' 'Product', 'Seller'), (Pivot 'values' 'Region', 'Seller' @() 0 2), (Pivot 'values-columns' 'Region' 'Product' 0 2))
  $pt = Pivot 'striped' 'Region', 'Product' 'Seller'; $pt.ShowTableStyleRowStripes = $true; $pt.ShowTableStyleColumnStripes = $true; $kinds += $pt
  $pt = Pivot 'plain-headers' 'Region', 'Product' 'Seller'; $pt.ShowTableStyleRowHeaders = $false; $pt.ShowTableStyleColumnHeaders = $false; $kinds += $pt
  $pt = Pivot 'pages' 'Region' 'Product'; $pt.PivotFields('Seller').Orientation = 3; $kinds += $pt
  $pt = Pivot 'bottom' 'Region', 'Product' @(); $pt.SubtotalLocation(2); $kinds += $pt
  $pt = Pivot 'closed' 'Region', 'Product' @(); $pt.PivotFields('Region').PivotItems('North').ShowDetail = $false; $kinds += $pt
  $pt = Pivot 'blank-lines' 'Region', 'Product' @(); $pt.PivotFields('Region').LayoutBlankLine = $true; $kinds += $pt
  foreach ($pt in $kinds) { foreach ($style in 'PivotStyleMedium2', 'PivotStyleMedium10', 'PivotStyleMedium20', 'PivotStyleDark3', 'PivotStyleDark17', 'PivotStyleLight1', 'PivotStyleLight8', 'PivotStyleLight22', 'PivotStyleLight16') { Look $pt $style } }
  $wb.RemovePersonalInformation = $true; $wb.SaveAs((Join-Path $Out 'pivot_looks.xlsx'), 51); $wb.Close($false)
  [IO.File]::WriteAllText((Join-Path $Out 'pivot_looks.tsv'), ($lines -join "`n") + "`n"); "rows $($lines.Count)"
} finally { $app.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($app); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
