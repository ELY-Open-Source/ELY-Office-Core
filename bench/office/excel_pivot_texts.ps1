# Pivot tables over texts that differ only in capitals and over long texts, before (-Before) and after the source changes.
param([string]$Out, [string[]]$Only, [switch]$Before)
$ErrorActionPreference = 'Stop'
$app = New-Object -ComObject Excel.Application
try {
  $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.AskToUpdateLinks = $false
  "build $($app.Version).$($app.Build)"
  $c = { param([int[]]$codes) -join ($codes | ForEach-Object { [char]$_ }) }
  $spelled = 'North', 'NORTH', 'South', 'north', 'south'
  $letters = (& $c 0xE9), (& $c 0xC9), (& $c 0x3C3), (& $c 0x3C2), ('stra' + (& $c 0xDF) + 'e'), 'STRASSE', 'i', (& $c 0x131), (& $c 0x130), 'A', (& $c 0xFF21), (& $c 0xFF41), (& $c 0x304B), (& $c 0x30AB), 'a ', (& $c 0x65, 0x301)
  $long = ('x' * 300), ('X' * 300), ('y' * 255), ('y' * 256), ('q' * 255 + 'A'), ('q' * 255 + 'B'), 'North'
  function Report($wb, [string[]]$texts, $rows, $columns, $pages) {
    $ws = $wb.Worksheets.Item(1); $ws.Name = 'Data'; $k = 1
    foreach ($h in 'Region', 'Product', 'Size', 'Units') { $ws.Cells.Item(1, $k).Value2 = $h; $k++ }
    for ($i = 0; $i -lt 20; $i++) {
      $ws.Cells.Item($i + 2, 1).Value2 = $texts[($i * 3) % $texts.Count]; $ws.Cells.Item($i + 2, 2).Value2 = ('Pen', 'INK', 'Cap', 'ink')[$i % 4]; $ws.Cells.Item($i + 2, 3).Value2 = ('Big', 'Small')[$i % 2]
      $ws.Cells.Item($i + 2, 4).Formula = [string](1 + ($i * 11) % 17)
    }
    $wb.Worksheets.Add().Name = 'Report'
    $pt = $wb.PivotCaches().Create(1, "'Data'!R1C1:R21C4").CreatePivotTable("'Report'!R4C1", 'One')
    foreach ($f in $rows) { if ($f) { $pt.PivotFields($f).Orientation = 1 } }
    foreach ($f in $columns) { if ($f) { $pt.PivotFields($f).Orientation = 2 } }
    foreach ($f in $pages) { if ($f) { $pt.PivotFields($f).Orientation = 3 } }
    [void]$pt.AddDataField($pt.PivotFields('Units'), 'Sum', -4157)
    return $pt
  }
  function Case($name, [scriptblock]$body) {
    if ($Only -and $name -notin $Only) { return }
    $wb = $app.Workbooks.Add()
    try {
      $pt = @(& $body $wb)[-1]
      if (-not $Before) {
        $ws = $wb.Worksheets.Item('Data'); $ws.Range('D2').Formula = '30'; $ws.Range('A3').Formula = 'Centre'
        if ($name -like 'text_case*') { $ws.Range('A2').Formula = 'NORTH' }
        [void]$pt.RefreshTable()
      }
      $area = $pt.TableRange2; $name
      for ($r = 1; $r -le $area.Rows.Count; $r++) { '    ' + ((1..$area.Columns.Count | ForEach-Object { $v = $area.Cells.Item($r, $_).Value2; if ($null -eq $v) { '_' } elseif ("$v".Length -gt 30) { "$("$v".Substring(0, 3))*$("$v".Length)" } else { $v } }) -join '|') }
      $wb.RemovePersonalInformation = $true
      $wb.SaveAs((Join-Path $Out "$name.xlsx"), 51)
    } catch { "FAILED $name : $($_.Exception.Message)" }
    $wb.Close($false)
  }
  Case 'text_case' { param($wb) Report $wb $spelled @('Region') @('Product') }
  Case 'text_case_inner' { param($wb) Report $wb $spelled @('Region', 'Product') }
  Case 'text_case_hidden' { param($wb) $pt = Report $wb $spelled @('Region') @('Product'); $pt.PivotFields('Region').PivotItems('North').Visible = $false; $pt }
  Case 'text_case_page' { param($wb) $pt = Report $wb $spelled @('Product') @() @('Region'); $pt.PivotFields('Region').CurrentPage = 'North'; $pt }
  Case 'text_case_sorted' { param($wb) $pt = Report $wb $spelled @('Region') @('Product'); $pt.PivotFields('Product').AutoSort(2, 'Product'); $pt }
  Case 'text_case_absent' { param($wb) Report $wb $spelled @('Product') }
  function Slicer($wb, $pt) { $no = [Type]::Missing; $k = $wb.SlicerCaches.Add2($pt, 'Region'); [void]$k.Slicers.Add($wb.Worksheets.Item('Report'), $no, 'Region', 'Region', 10, 400, 144, 190); $k }
  Case 'text_case_slicer' { param($wb) $pt = Report $wb $spelled @('Region') @('Product'); [void](Slicer $wb $pt); $pt }
  Case 'text_case_slicer_out' { param($wb) $pt = Report $wb $spelled @('Region') @('Product'); $k = Slicer $wb $pt; $k.SlicerItems.Item('North').Selected = $false; $pt }
  Case 'text_case_group' { param($wb) $pt = Report $wb ($spelled + 'East', 'West') @('Region') @('Product'); $f = $pt.PivotFields('Region'); [void]$app.Union($f.PivotItems('North').LabelRange, $f.PivotItems('South').LabelRange).Group(); $pt }
  Case 'text_case_label' { param($wb) $pt = Report $wb ($spelled + 'East', 'West') @('Region') @('Product'); [void]$pt.PivotFields('Region').PivotFilters().Add2(17, [Type]::Missing, 'n'); $pt }
  Case 'text_case_top' { param($wb) $pt = Report $wb ($spelled + 'East', 'West') @('Region') @('Product'); [void]$pt.PivotFields('Region').PivotFilters().Add2(1, $pt.DataFields('Sum'), 1); $pt }
  Case 'text_case_renamed' { param($wb) $pt = Report $wb $spelled @('Region') @('Product'); $pt.PivotFields('Region').PivotItems('North').Caption = 'Top'; $pt }
  Case 'text_case_get' { param($wb) $pt = Report $wb $spelled @('Region') @('Product'); $i = 1; foreach ($q in 'north', 'NORTH', 'North') { $wb.Worksheets.Item('Report').Cells.Item($i, 9).Formula = "=GETPIVOTDATA(""Units"",`$A`$4,""Region"",""$q"",""Product"",""INK"")"; $i++ }; $pt }
  Case 'text_letters' { param($wb) Report $wb $letters @('Region') @('Size') }
  Case 'text_long' { param($wb) Report $wb $long @('Region') @('Size') }
  Case 'text_long_column' { param($wb) Report $wb $long @('Size') @('Region') }
  Case 'text_long_absent' { param($wb) Report $wb $long @('Product') }
} finally { $app.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($app); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
