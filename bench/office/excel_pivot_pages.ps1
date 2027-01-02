# Report filters in several columns, down then over and over then down, before (-Before) and after the source changes.
param([string]$Out, [string[]]$Only, [switch]$Before)
$ErrorActionPreference = 'Stop'
$app = New-Object -ComObject Excel.Application
try {
  $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.AskToUpdateLinks = $false
  "build $($app.Version).$($app.Build)"
  $heads = 'Region', 'Product', 'Size', 'Color', 'Year', 'Units'
  $lists = @('North', 'South', 'East', 'West'), @('Pen', 'Ink', 'Cap'), @('Big', 'Small'), @('Red', 'Blue', 'Green'), @('2023', '2024')
  function Report($wb, [string[]]$rows, [string[]]$columns, [string[]]$pages, $order, $wrap) {
    $ws = $wb.Worksheets.Item(1); $ws.Name = 'Data'
    for ($c = 0; $c -lt 6; $c++) { $ws.Cells.Item(1, $c + 1).Formula = $heads[$c] }
    for ($i = 0; $i -lt 24; $i++) {
      for ($c = 0; $c -lt 5; $c++) { $list = $lists[$c]; $ws.Cells.Item($i + 2, $c + 1).Formula = $list[($i * (7, 5, 3, 2, 1)[$c] + [math]::Floor($i / 4)) % $list.Count] }
      $ws.Cells.Item($i + 2, 6).Formula = "$(1 + ($i * 11) % 17)"
    }
    $wb.Worksheets.Add().Name = 'Report'
    $pt = $wb.PivotCaches().Create(1, "'Data'!R1C1:R25C6").CreatePivotTable("'Report'!R8C1", 'Totals')
    $pt.PageFieldOrder = $order; $pt.PageFieldWrapCount = $wrap
    foreach ($f in $rows) { $pt.PivotFields($f).Orientation = 1 }
    foreach ($f in $columns) { if ($f) { $pt.PivotFields($f).Orientation = 2 } }
    foreach ($f in $pages) { if ($f) { $pt.PivotFields($f).Orientation = 3 } }
    [void]$pt.AddDataField($pt.PivotFields('Units'), 'Sum', -4157)
    return $pt
  }
  function Change($pt) { if ($Before) { return }; $ws = $pt.Parent.Parent.Worksheets.Item('Data'); $ws.Range('F2').Formula = '30'; $ws.Range('A3').Formula = 'Centre'; [void]$pt.RefreshTable() }
  function Case($name, [scriptblock]$body) {
    if ($Only -and $name -notin $Only) { return }
    $wb = $app.Workbooks.Add()
    try {
      $pt = & $body $wb
      Change $pt
      $area = $pt.TableRange2
      "$name $($area.Address($false, $false)) body $($pt.TableRange1.Address($false, $false))"
      for ($r = 1; $r -le [math]::Min(9, $area.Rows.Count); $r++) { '  ' + ((1..$area.Columns.Count | ForEach-Object { $v = $area.Cells.Item($r, $_).Value2; if ($null -eq $v) { '_' } else { $v } }) -join '|') }
      $wb.RemovePersonalInformation = $true
      $wb.SaveAs((Join-Path $Out "$name.xlsx"), 51)
    } catch { "FAILED $name : $($_.Exception.Message)" }
    $wb.Close($false)
  }
  $two = 'Product', 'Size'; $three = 'Product', 'Size', 'Color'; $four = 'Product', 'Size', 'Color', 'Year'
  Case 'pages_down_1' { param($wb) Report $wb @('Region') @() $three 1 1 }
  Case 'pages_down_2' { param($wb) Report $wb @('Region') @() $three 1 2 }
  Case 'pages_down_2_four' { param($wb) Report $wb @('Region') @() $four 1 2 }
  Case 'pages_down_3_four' { param($wb) Report $wb @('Region') @() $four 1 3 }
  Case 'pages_down_9' { param($wb) Report $wb @('Region') @() $three 1 9 }
  Case 'pages_over_0' { param($wb) Report $wb @('Region') @() $three 2 0 }
  Case 'pages_over_1' { param($wb) Report $wb @('Region') @() $two 2 1 }
  Case 'pages_over_2' { param($wb) Report $wb @('Region') @() $three 2 2 }
  Case 'pages_over_2_four' { param($wb) Report $wb @('Region') @() $four 2 2 }
  Case 'pages_over_3_four' { param($wb) Report $wb @('Region') @() $four 2 3 }
  Case 'pages_over_wide' { param($wb) Report $wb @('Region') @('Color') $two 2 0 }
  Case 'pages_over_one' { param($wb) $pt = Report $wb @('Region') @() $three 2 0; $pt.PivotFields('Size').CurrentPage = 'Big'; $pt }
  Case 'pages_down_several' { param($wb) $pt = Report $wb @('Region') @() $three 1 2; $f = $pt.PivotFields('Color'); $f.EnableMultiplePageItems = $true; $f.PivotItems('Red').Visible = $false; $pt }
  Case 'pages_over_single' { param($wb) Report $wb @('Region') @() @('Size') 2 0 }
} finally { $app.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($app); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
