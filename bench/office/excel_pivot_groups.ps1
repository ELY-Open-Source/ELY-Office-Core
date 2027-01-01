# Grouped pivot fields before (-Before) and after the source changes. The cells Excel shows are the expected answers.
param([string]$Out, [string[]]$Only, [switch]$Before)
$ErrorActionPreference = 'Stop'
$no = [Type]::Missing
$log = [System.Collections.Generic.List[string]]::new()
function Note([string]$t) { $log.Add($t) }
$app = New-Object -ComObject Excel.Application
try {
  $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.AskToUpdateLinks = $false
  Note "build $($app.Version).$($app.Build)"
  $regions = 'North', 'South', 'East', 'West'; $products = 'Pen', 'Ink', 'Cap'; $sellers = 'Ada', 'Bo', 'Cy', 'Di', 'Ed'
  function Report($wb, [string[]]$rows, [string[]]$columns, [string[]]$pages) {
    $ws = $wb.Worksheets.Item(1); $ws.Name = 'Data'
    $c = 1
    foreach ($h in 'Region', 'Product', 'Seller', 'Date', 'Units', 'Price') { $ws.Cells.Item(1, $c).Formula = $h; $c++ }
    for ($i = 0; $i -lt 40; $i++) {
      $line = $regions[($i * 7) % 4], $products[($i * 5) % 3], $sellers[($i * 3) % 5], (45000 + $i * 23), (1 + ($i * 11) % 17), (2.5 + ($i * 13) % 9)
      for ($c = 0; $c -lt 6; $c++) { $ws.Cells.Item($i + 2, $c + 1).Formula = [Convert]::ToString($line[$c], [cultureinfo]::InvariantCulture) }
    }
    $ws.Range('D2:D41').NumberFormat = 'yyyy-mm-dd'
    $ps = $wb.Worksheets.Add(); $ps.Name = 'Report'
    $pt = $wb.PivotCaches().Create(1, "'Data'!R1C1:R41C6").CreatePivotTable("'Report'!R6C1", 'Totals')
    foreach ($set in @($rows, 1), @($columns, 2), @($pages, 3)) { foreach ($f in $set[0]) { if ($f) { $pt.PivotFields($f).Orientation = $set[1] } } }
    return $pt
  }
  function Value($pt, $field, $caption, $function) { return $pt.AddDataField($pt.PivotFields($field), $caption, $function) }
  function Case($name, [scriptblock]$body) {
    if ($Only -and $name -notin $Only) { return }
    $wb = $app.Workbooks.Add()
    try {
      & $body $wb
      $wb.RemovePersonalInformation = $true
      $path = Join-Path $Out "$name.xlsx"
      if (Test-Path $path) { Remove-Item $path }
      $wb.SaveAs($path, 51)
      Note "saved $name"
    } catch { Note "FAILED $name : $($_.Exception.Message)" }
    $wb.Close($false)
  }
  $sum = -4157
  function Shown($pt) { ($pt.TableRange1.Value2 | ForEach-Object { if ($null -eq $_) { '_' } else { $_ } }) -join '|' }
  function Grow($pt, $cells) { if ($Before) { return }; $ws = $pt.Parent.Parent.Worksheets.Item('Data'); foreach ($c in $cells) { $ws.Range($c[0]).Formula = $c[1] }; [void]$pt.RefreshTable(); Note "  refreshed $(Shown $pt)" }
  function Dates($pt, $by, $p, $from = $true, $to = $true) { [void]$pt.PivotFields('Date').DataRange.Cells.Item(1, 1).Group($from, $to, $by, $p) }
  $off = @($false) * 7
  Case 'grow_months' { param($wb) $pt = Report $wb @('Date') @() @(); [void](Value $pt 'Units' 'Sum' $sum); $p = $off.Clone(); $p[4] = $true; $p[6] = $true; Dates $pt $no $p; Grow $pt @(@('D2', '46400'), @('D3', '44000.5')) }
  Case 'grow_days' { param($wb) $pt = Report $wb @('Date') @() @(); [void](Value $pt 'Units' 'Sum' $sum); $p = $off.Clone(); $p[3] = $true; Dates $pt 30 $p; Grow $pt @(@('D2', '45940'), @('D3', '44990')) }
  Case 'grow_fixed' { param($wb) $pt = Report $wb @('Date') @() @(); [void](Value $pt 'Units' 'Sum' $sum); $p = $off.Clone(); $p[4] = $true; Dates $pt $no $p 45200 45500; Note "  first $(Shown $pt)"; Grow $pt @(,@('D2', '46400')) }
  Case 'grow_days_one' { param($wb) $pt = Report $wb @('Date') @() @(); [void](Value $pt 'Units' 'Sum' $sum); $p = $off.Clone(); $p[3] = $true; $p[4] = $true; Dates $pt $no $p; Note "  first $((Shown $pt).Substring(0, 200))" }
  Case 'grow_hours' { param($wb) $pt = Report $wb @('Date') @() @(); [void](Value $pt 'Units' 'Sum' $sum); $ws = $wb.Worksheets.Item('Data'); for ($i = 2; $i -le 41; $i++) { $ws.Cells.Item($i, 4).Formula = [Convert]::ToString(45000 + $i / 16, [cultureinfo]::InvariantCulture) }; [void]$pt.RefreshTable(); $p = $off.Clone(); $p[2] = $true; Dates $pt $no $p; Note "  first $(Shown $pt)" }
  Case 'grow_blank_date' { param($wb) $pt = Report $wb @('Date') @() @(); [void](Value $pt 'Units' 'Sum' $sum); $p = $off.Clone(); $p[4] = $true; Dates $pt $no $p; Grow $pt @(,@('D2', '')); Grow $pt @(,@('D2', 'soon')) }
  Case 'grow_numbers' { param($wb) $pt = Report $wb @('Units') @() @(); [void](Value $pt 'Price' 'Sum' $sum); [void]$pt.PivotFields('Units').DataRange.Cells.Item(1, 1).Group($true, $true, 4); Grow $pt @(@('E2', '30'), @('E3', '-3')) }
  Case 'grow_numbers_fixed' { param($wb) $pt = Report $wb @('Units') @() @(); [void](Value $pt 'Price' 'Sum' $sum); [void]$pt.PivotFields('Units').DataRange.Cells.Item(1, 1).Group(5, 12, 5); Note "  first $(Shown $pt)"; Grow $pt @(@('E2', '30'), @('E3', '-3')) }
  Case 'grow_numbers_fraction' { param($wb) $pt = Report $wb @('Price') @() @(); [void](Value $pt 'Units' 'Sum' $sum); [void]$pt.PivotFields('Price').DataRange.Cells.Item(1, 1).Group($true, $true, 1.5); Note "  first $(Shown $pt)"; Grow $pt @(@('F2', '20.25'), @('F3', '10')) }
  Case 'grow_items' { param($wb) $pt = Report $wb @('Region') @() @(); [void](Value $pt 'Units' 'Sum' $sum); $r = $pt.PivotFields('Region').DataRange; [void]$pt.Parent.Range($r.Cells.Item(1, 1), $r.Cells.Item(2, 1)).Group(); Grow $pt @(,@('A2', 'Centre')) }
  Case 'grow_tabular' { param($wb) $pt = Report $wb @('Date') @() @(); [void](Value $pt 'Units' 'Sum' $sum); $p = $off.Clone(); $p[4] = $true; $p[6] = $true; Dates $pt $no $p; $pt.RowAxisLayout(1); Note "  first $((Shown $pt).Substring(0, 160))" }
  Case 'grow_date_kept' { param($wb) $pt = Report $wb @('Date') @() @(); [void](Value $pt 'Units' 'Sum' $sum); $p = $off.Clone(); $p[4] = $true; $p[6] = $true; Dates $pt $no $p; foreach ($f in $pt.PivotFields()) { Note "  field '$($f.Name)' caption '$($f.Caption)' orientation $($f.Orientation)" }; $pt.PivotFields('Date').Orientation = 1; $pt.PivotFields('Date').Position = 3; Note "  with dates $((Shown $pt).Substring(0, 160))" }
  # A selection among the labels of a group. The dates lie between March and June 2023, so most months are empty.
  function Near($pt) { $ws = $pt.Parent.Parent.Worksheets.Item('Data'); for ($i = 0; $i -lt 40; $i++) { $ws.Cells.Item($i + 2, 4).Formula = [string](45000 + $i * 2) }; [void]$pt.RefreshTable() }
  function Hide($pt, $field, $names) { foreach ($n in $names) { $pt.PivotFields($field).PivotItems($n).Visible = $false } }
  function Seen($pt, $field) { Note "  items $(($pt.PivotFields($field).PivotItems() | ForEach-Object { "$($_.Name)=$($_.Visible)" }) -join ' ')" }
  Case 'select_months' { param($wb) $pt = Report $wb @('Date') @() @(); [void](Value $pt 'Units' 'Sum' $sum); Near $pt; $p = $off.Clone(); $p[4] = $true; Dates $pt $no $p; Hide $pt 'Months (Date)' 'Apr'; Note "  first $(Shown $pt)"; Grow $pt @(@('D2', '45148'), @('D3', '45035'), @('D4', '45070.5')); Seen $pt 'Months (Date)' }
  Case 'select_years' { param($wb) $pt = Report $wb @('Date') @() @(); [void](Value $pt 'Units' 'Sum' $sum); $p = $off.Clone(); $p[6] = $true; Dates $pt $no $p; Hide $pt 'Years (Date)' '2024'; Note "  first $(Shown $pt)"; Grow $pt @(@('D2', '46400'), @('D3', '44500'), @('D4', '45400.5')); Seen $pt 'Years (Date)' }
  Case 'select_page' { param($wb) $pt = Report $wb @('Date') @() @(); [void](Value $pt 'Units' 'Sum' $sum); Near $pt; $p = $off.Clone(); $p[4] = $true; Dates $pt $no $p; $pt.PivotFields('Months (Date)').Orientation = 3; $pt.PivotFields('Region').Orientation = 1; $pt.PivotFields('Months (Date)').CurrentPage = 'May'; Note "  first $($pt.PageRange.Value2 -join '|') $(Shown $pt)"; Grow $pt @(@('D2', '45148'), @('D3', '45070.5')); Note "  page $($pt.PageRange.Value2 -join '|')" }
  Case 'select_pages' { param($wb) $pt = Report $wb @('Date') @() @(); [void](Value $pt 'Units' 'Sum' $sum); Near $pt; $p = $off.Clone(); $p[4] = $true; Dates $pt $no $p; $pt.PivotFields('Months (Date)').Orientation = 3; $pt.PivotFields('Region').Orientation = 1; $pt.PivotFields('Months (Date)').EnableMultiplePageItems = $true; Hide $pt 'Months (Date)' 'Mar', 'Jun'; Note "  first $($pt.PageRange.Value2 -join '|') $(Shown $pt)"; Grow $pt @(@('D2', '45148'), @('D3', '45070.5'), @('D4', '45010')); Seen $pt 'Months (Date)' }
  Case 'select_numbers' { param($wb) $pt = Report $wb @('Units') @() @(); [void](Value $pt 'Price' 'Sum' $sum); [void]$pt.PivotFields('Units').DataRange.Cells.Item(1, 1).Group($true, $true, 4); Hide $pt 'Units' '5-8'; Note "  first $(Shown $pt)"; Grow $pt @(@('E2', '30'), @('E3', '6'), @('E4', '10')); Seen $pt 'Units' }
} finally {
  $app.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($app); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
  $log | Add-Content (Join-Path $Out 'answers.txt') -Encoding utf8
}
