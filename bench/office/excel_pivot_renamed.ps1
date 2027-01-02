# Items, groups, fields and totals with captions of their own, before (-Before) and after the source changes.
param([string]$Out, [string[]]$Only, [switch]$Before)
$ErrorActionPreference = 'Stop'
$app = New-Object -ComObject Excel.Application
try {
  $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.AskToUpdateLinks = $false
  "build $($app.Version).$($app.Build)"
  $regions = 'North', 'South', 'East', 'West'; $products = 'Pen', 'Ink', 'Cap'
  function Book($wb) {
    $ws = $wb.Worksheets.Item(1); $ws.Name = 'Data'; $c = 1
    foreach ($h in 'Region', 'Product', 'Date', 'Units', 'Price') { $ws.Cells.Item(1, $c).Formula = $h; $c++ }
    for ($i = 0; $i -lt 16; $i++) {
      $line = $regions[($i * 7) % 4], $products[($i * 5) % 3], (45000 + $i * 37), (1 + ($i * 11) % 17), (2.5 + ($i * 13) % 9)
      for ($c = 0; $c -lt 5; $c++) { $ws.Cells.Item($i + 2, $c + 1).Formula = [Convert]::ToString($line[$c], [cultureinfo]::InvariantCulture) }
    }
    $ws.Range('C2:C17').NumberFormat = 'yyyy-mm-dd'
    $wb.Worksheets.Add().Name = 'Second'; $wb.Worksheets.Add().Name = 'Report'
  }
  function Report($cache, $sheet, $name, [string[]]$rows, [string[]]$columns, [string[]]$pages) {
    $pt = $cache.CreatePivotTable("'$sheet'!R4C1", $name)
    foreach ($f in $rows) { if ($f) { $x = $pt.PivotFields($f); $x.Orientation = 1; $x.Position = [array]::IndexOf($rows, $f) + 1 } }
    foreach ($f in $columns) { if ($f) { $pt.PivotFields($f).Orientation = 2 } }
    foreach ($f in $pages) { if ($f) { $pt.PivotFields($f).Orientation = 3 } }
    [void]$pt.AddDataField($pt.PivotFields('Units'), 'Sum', -4157)
    return $pt
  }
  function Single($wb, [string[]]$rows, [string[]]$columns = @(), [string[]]$pages = @(), $layout = 0) {
    Book $wb; $cache = $wb.PivotCaches().Create(1, "'Data'!R1C1:R17C5"); $pt = Report $cache 'Report' 'One' $rows $columns $pages; $pt.RowAxisLayout($layout); return $pt
  }
  function Table($pt) {
    $area = $pt.TableRange2
    "  $($pt.Name) $($area.Address($false, $false))"
    for ($r = 1; $r -le $area.Rows.Count; $r++) { '    ' + ((1..$area.Columns.Count | ForEach-Object { $v = $area.Cells.Item($r, $_).Value2; if ($null -eq $v) { '_' } else { $v } }) -join '|') }
  }
  function Change($pt) { if ($Before) { return }; $ws = $pt.Parent.Parent.Worksheets.Item('Data'); $ws.Range('D2').Formula = '30'; $ws.Range('A3').Formula = 'Centre'; [void]$pt.RefreshTable() }
  function Case($name, [scriptblock]$body) {
    if ($Only -and $name -notin $Only) { return }
    $wb = $app.Workbooks.Add()
    try {
      $name
      $made = @(& $body $wb); $pt = $made[-1]
      foreach ($note in $made | Where-Object { $_ -is [string] }) { "  note $note" }
      Change $pt
      foreach ($sheet in 'Report', 'Second') { foreach ($t in $wb.Worksheets.Item($sheet).PivotTables()) { Table $t } }
      $wb.RemovePersonalInformation = $true
      $wb.SaveAs((Join-Path $Out "$name.xlsx"), 51)
    } catch { "FAILED $name : $($_.Exception.Message)" }
    $wb.Close($false)
  }
  function Name($pt, $field, $item, $caption) { $pt.PivotFields($field).PivotItems($item).Caption = $caption }
  Case 'renamed_item' { param($wb) $pt = Single $wb @('Region', 'Product'); Name $pt 'Region' 'East' 'Zone'; $pt }
  Case 'renamed_item_sorted' { param($wb) $pt = Single $wb @('Region', 'Product'); Name $pt 'Region' 'East' 'Zone'; $pt.PivotFields('Region').AutoSort(1, 'Region'); $pt }
  Case 'renamed_item_descending' { param($wb) $pt = Single $wb @('Region'); Name $pt 'Region' 'West' 'Alpha'; $pt.PivotFields('Region').AutoSort(2, 'Region'); $pt }
  Case 'renamed_tabular' { param($wb) $pt = Single $wb @('Region', 'Product') @() @() 1; Name $pt 'Region' 'East' 'Zone'; Name $pt 'Product' 'Ink' 'Fluid'; $pt }
  Case 'renamed_column' { param($wb) $pt = Single $wb @('Region') @('Product', 'Price'); Name $pt 'Product' 'Ink' 'Fluid'; $pt }
  Case 'renamed_number' { param($wb) $pt = Single $wb @('Price'); Name $pt 'Price' '4.5' 'Cheap'; $pt }
  Case 'renamed_date' { param($wb) $pt = Single $wb @('Date'); $f = $pt.PivotFields('Date'); $f.PivotItems(3).Caption = 'Day three'; $pt }
  Case 'renamed_page' { param($wb) $pt = Single $wb @('Product') @() @('Region'); Name $pt 'Region' 'East' 'Zone'; $pt.PivotFields('Region').CurrentPage = 'Zone'; $pt }
  Case 'renamed_hidden' { param($wb) $pt = Single $wb @('Region'); Name $pt 'Region' 'East' 'Zone'; $pt.PivotFields('Region').PivotItems('North').Visible = $false; $pt }
  Case 'renamed_group' { param($wb) $pt = Single $wb @('Region'); $r = $pt.PivotFields('Region').DataRange; [void]$app.Union($r.Cells.Item(1, 1), $r.Cells.Item(2, 1)).Group(); Name $pt 'Region2' 'Group1' 'Coast'; $pt }
  Case 'renamed_group_shared' { param($wb) Book $wb; $cache = $wb.PivotCaches().Create(1, "'Data'!R1C1:R17C5"); $a = Report $cache 'Report' 'One' @('Region'); $b = Report $cache 'Second' 'Two' @('Region'); $r = $a.PivotFields('Region').DataRange; [void]$app.Union($r.Cells.Item(1, 1), $r.Cells.Item(2, 1)).Group(); $b.PivotFields('Region2').Orientation = 1; $b.PivotFields('Region2').Position = 1; Name $a 'Region2' 'Group1' 'Coast'; $a }
  Case 'renamed_item_shared' { param($wb) Book $wb; $cache = $wb.PivotCaches().Create(1, "'Data'!R1C1:R17C5"); $a = Report $cache 'Report' 'One' @('Region'); $b = Report $cache 'Second' 'Two' @('Region'); Name $a 'Region' 'East' 'Zone'; $a }
  Case 'renamed_month' { param($wb) $pt = Single $wb @('Date'); [void]$pt.PivotFields('Date').DataRange.Cells.Item(1, 1).Group($true, $true, 1, [bool[]]($false, $false, $false, $false, $true, $false, $false)); Name $pt 'Months (Date)' 'Mar' 'March'; $pt }
  Case 'renamed_range' { param($wb) $pt = Single $wb @('Price'); [void]$pt.PivotFields('Price').DataRange.Cells.Item(1, 1).Group(2, 12, 5); $pt.PivotFields('Price').PivotItems(1).Caption = 'Low'; $pt }
  Case 'renamed_filter' { param($wb) $pt = Single $wb @('Region'); Name $pt 'Region' 'East' 'Zone'; [void]$pt.PivotFields('Region').PivotFilters().Add2(21, [Type]::Missing, 'Zone'); $pt }
  Case 'renamed_filter_old' { param($wb) $pt = Single $wb @('Region'); Name $pt 'Region' 'East' 'Zone'; try { [void]$pt.PivotFields('Region').PivotFilters().Add2(21, [Type]::Missing, 'East') } catch { "filter: $($_.Exception.Message)" }; $pt }
  Case 'renamed_gone' { param($wb) $pt = Single $wb @('Region'); Name $pt 'Region' 'South' 'Deep'; $pt }
  Case 'renamed_taken' { param($wb) $pt = Single $wb @('Region'); try { Name $pt 'Region' 'East' 'West' } catch { "taken: $($_.Exception.Message)" }; $pt }
  Case 'renamed_field' { param($wb) $pt = Single $wb @('Region', 'Product') @('Price') @() 1; $pt.PivotFields('Region').Caption = 'Area'; $pt.PivotFields('Price').Caption = 'Cost'; $pt }
  Case 'renamed_subtotal' { param($wb) $pt = Single $wb @('Region', 'Product') @() @() 1; $pt.PivotFields('Region').SubtotalName = 'All of ?'; $pt }
  Case 'renamed_get' { param($wb) $pt = Single $wb @('Region'); Name $pt 'Region' 'East' 'Zone'; $ws = $wb.Worksheets.Item('Report'); foreach ($w in 'East', 'Zone') { $ws.Range('H1').Formula = "=GETPIVOTDATA(""Units"",`$A`$4,""Region"",""$w"")"; "get $w $($ws.Range('H1').Text)" }; [void]$ws.Range('H1').Clear(); $pt }
} finally { $app.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($app); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
