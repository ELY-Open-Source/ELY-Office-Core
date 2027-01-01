# Calculated fields and items of pivot tables before (-Before) and after the source changes.
param([string]$Out, [string[]]$Only, [switch]$Before)
$ErrorActionPreference = 'Stop'
$app = New-Object -ComObject Excel.Application
try {
  $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.AskToUpdateLinks = $false
  "build $($app.Version).$($app.Build)"
  $regions = 'North', 'South', 'East', 'West'; $products = 'Pen', 'Ink', 'Cap'
  function Report($wb, [string[]]$rows, [string[]]$columns) {
    $ws = $wb.Worksheets.Item(1); $ws.Name = 'Data'; $c = 1
    foreach ($h in 'Region', 'Product', 'Units', 'Price', 'Unit Cost') { $ws.Cells.Item(1, $c).Formula = $h; $c++ }
    for ($i = 0; $i -lt 16; $i++) {
      $line = $regions[($i * 7) % 4], $products[($i * 5) % 3], (1 + ($i * 11) % 17), (2.5 + ($i * 13) % 9), (($i * 3) % 4)
      for ($c = 0; $c -lt 5; $c++) { $ws.Cells.Item($i + 2, $c + 1).Formula = [Convert]::ToString($line[$c], [cultureinfo]::InvariantCulture) }
    }
    $wb.Worksheets.Add().Name = 'Report'
    $pt = $wb.PivotCaches().Create(1, "'Data'!R1C1:R17C5").CreatePivotTable("'Report'!R1C1", 'Totals')
    foreach ($f in $rows) { $pt.PivotFields($f).Orientation = 1 }
    foreach ($f in $columns) { if ($f) { $pt.PivotFields($f).Orientation = 2 } }
    return $pt
  }
  function Value($pt, $field, $caption, $function = (-4157)) { [void]$pt.AddDataField($pt.PivotFields($field), $caption, $function) }
  function Field($pt, $name, $formula, $caption) { [void]$pt.CalculatedFields().Add($name, $formula, $true); Value $pt $name $caption }
  function Change($pt) { if ($Before) { return }; $ws = $pt.Parent.Parent.Worksheets.Item('Data'); $ws.Range('C2').Formula = '30'; $ws.Range('A3').Formula = 'Centre'; [void]$pt.RefreshTable() }
  function Case($name, [scriptblock]$body) {
    if ($Only -and $name -notin $Only) { return }
    $wb = $app.Workbooks.Add()
    try {
      $pt = & $body $wb
      "  $(($pt.TableRange1.Value2 | ForEach-Object { if ($null -eq $_) { '_' } else { $_ } }) -join '|')"
      $wb.RemovePersonalInformation = $true
      $wb.SaveAs((Join-Path $Out "$name.xlsx"), 51); "saved $name"
    } catch { "FAILED $name : $($_.Exception.Message)" }
    $wb.Close($false)
  }
  Case 'made_field' { param($wb) $pt = Report $wb 'Region' 'Product'; Field $pt 'Sales' '=Units*Price' 'Made'; Change $pt; $pt }
  Case 'made_field_functions' { param($wb) $pt = Report $wb 'Region' @(); Field $pt 'Kind' '=IF(Units>30,ROUND(Price/3,1),-1)' 'Made'; Field $pt 'Top' "=MAX(Units,Price)+'Unit Cost'^2" 'Most'; Change $pt; $pt }
  Case 'made_field_zero' { param($wb) $pt = Report $wb 'Region', 'Product' @(); Field $pt 'Share' "=Units/'Unit Cost'" 'Made'; Change $pt; $pt }
  Case 'made_field_text' { param($wb) $pt = Report $wb 'Region' @(); Field $pt 'Odd' '=Units*Product' 'Made'; $pt }
  Case 'made_field_nested' { param($wb) $pt = Report $wb 'Region' @(); [void]$pt.CalculatedFields().Add('Sales', '=Units*Price', $true); Field $pt 'Net' "=Sales-Units*'Unit Cost'" 'Made'; Change $pt; $pt }
  Case 'made_field_average' { param($wb) $pt = Report $wb 'Region' @(); [void]$pt.CalculatedFields().Add('Sales', '=Units*Price', $true); Value $pt 'Sales' 'Made' (-4106); Value $pt 'Sales' 'Number' (-4112); $pt }
  Case 'made_field_share' { param($wb) $pt = Report $wb 'Region' @(); Field $pt 'Sales' '=Units*Price' 'Made'; $pt.DataFields('Made').Calculation = 8; $pt }
  Case 'made_field_error' { param($wb) $pt = Report $wb 'Region' @(); $pt.Parent.Parent.Worksheets.Item('Data').Range('C2').Formula = '=1/0'; [void]$pt.RefreshTable(); Field $pt 'Sales' '=Units*Price' 'Made'; $pt }
  Case 'made_item' { param($wb) $pt = Report $wb 'Region' 'Product'; Value $pt 'Units' 'Sum'; [void]$pt.PivotFields('Region').CalculatedItems().Add('Poles', '=North+South', $true); Change $pt; $pt }
  Case 'made_item_ratio' { param($wb) $pt = Report $wb 'Region' 'Product'; Value $pt 'Units' 'Sum'; [void]$pt.PivotFields('Product').CalculatedItems().Add('Rate', '=Pen/Ink', $true); $pt }
  Case 'made_item_both' { param($wb) $pt = Report $wb 'Region' 'Product'; Value $pt 'Units' 'Sum'; [void]$pt.PivotFields('Region').CalculatedItems().Add('Poles', '=North+South', $true); [void]$pt.PivotFields('Product').CalculatedItems().Add('Rate', '=Pen/Ink', $true); $pt }
  Case 'made_item_inner' { param($wb) $pt = Report $wb 'Region', 'Product' @(); Value $pt 'Units' 'Sum'; [void]$pt.PivotFields('Product').CalculatedItems().Add('Rate', '=Pen-Ink', $true); $pt }
  Case 'made_item_average' { param($wb) $pt = Report $wb 'Region' 'Product'; Value $pt 'Units' 'Mean' (-4106); [void]$pt.PivotFields('Region').CalculatedItems().Add('Poles', '=North+South', $true); $pt }
} finally { $app.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($app); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
