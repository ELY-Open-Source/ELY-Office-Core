# Lets Excel write one workbook per kind of interactive object and notes what it answers.
param([string]$Out, [string]$Only)
$ErrorActionPreference = 'Stop'
$no = [Type]::Missing
$log = [System.Collections.Generic.List[string]]::new()
function Note([string]$t) { $log.Add($t) }
$app = New-Object -ComObject Excel.Application
try {
  $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.AskToUpdateLinks = $false
  Note "build $($app.Version).$($app.Build)"
  function Fill-Sales($ws) {
    $rows = @(@('Region','Product','Date','Amount'),
      @('North','Pen',45292,10),@('South','Pen',45323,20),@('North','Ink',45352,30),
      @('East','Cap',45383,40),@('South','Ink',45413,50),@('East','Pen',45444,60),
      @('North','Cap',45474,70),@('West','Ink',45505,80))
    for ($r=0;$r -lt $rows.Count;$r++) { for ($c=0;$c -lt 4;$c++) { $ws.Cells.Item($r+1,$c+1).Formula = [string]$rows[$r][$c] } }
    $ws.Range('C2:C9').NumberFormat = 'yyyy-mm-dd'
  }
  function Save($wb, $name) {
    $wb.RemovePersonalInformation = $true
    $path = Join-Path $Out "$name.xlsx"
    if (Test-Path $path) { Remove-Item $path }
    $wb.SaveAs($path, 51)
    $wb.Close($false)
    Note "saved $name"
  }
  function Case($name, [scriptblock]$body) {
    if ($Only -and $Only -ne $name) { return }
    $wb = $app.Workbooks.Add()
    try { & $body $wb; Save $wb $name } catch { Note "FAILED $name : $($_.Exception.Message)"; $wb.Close($false) }
  }
  Case 'table_slicer' { param($wb)
    $ws = $wb.Worksheets.Item(1); Fill-Sales $ws
    $lo = $ws.ListObjects.Add(1, $ws.Range("A1:D9"), $no, 1); $lo.Name = 'Sales'; $lo.ShowTotals = $true
    $ws.Range('F1').Formula = '=SUBTOTAL(109,Sales[Amount])'
    $a = $wb.SlicerCaches.Add2($lo, 'Region'); [void]$a.Slicers.Add($ws, $no, 'Region', 'Region', 20, 420, 144, 190)
    $b = $wb.SlicerCaches.Add2($lo, 'Product'); $s = $b.Slicers.Add($ws, $no, 'Product', 'Goods', 20, 580, 200, 120)
    $s.NumberOfColumns = 2; $s.Style = 'SlicerStyleDark2'
    $a.SlicerItems.Item('South').Selected = $false
    $vis = (2..9 | Where-Object { -not $ws.Rows.Item($_).Hidden }) -join ','
    Note "table_slicer South off: visible rows $vis F1=$($ws.Range('F1').Value2) total=$($ws.Range('D10').Value2)"
    foreach ($i in $b.SlicerItems) { Note "  product $($i.Name) selected=$($i.Selected) data=$($i.HasData)" }
    foreach ($i in $a.SlicerItems) { Note "  region $($i.Name) selected=$($i.Selected) data=$($i.HasData)" }
  }
  Case 'slicer_items' { param($wb)
    $ws = $wb.Worksheets.Item(1)
    $rows = @(@('Key','Mixed','Day','Month','Amount'),
      @('b','10','45292','Mar','1'),@('B','2','45323','Jan','2'),@('a','x10','45292','may','3'),@('c','x2','45352','apple','4'),
      @('d','TRUE','45383','Dec','5'),@('e','','45413','','6'),@('f','=NA()','45444','7','7'),@('a','2.50','45474','Jan','8'),
      @('o','-3','45505.5','Feb','9'),@('z','A b','45505','zoo','10'),@('10',"'2",'','Jan','11'),@('10','=""',"'2024",'Jan','12'),@('5',"'TRUE",'1200.5','Jan','13'))
    for ($r=0;$r -lt $rows.Count;$r++) { for ($c=0;$c -lt 5;$c++) { $ws.Cells.Item($r+1,$c+1).Formula = [string]$rows[$r][$c] } }
    $ws.Range('C2:C13').NumberFormat = 'yyyy-mm-dd'; $ws.Range('C10').NumberFormat = 'yyyy-mm-dd hh:mm'; $ws.Range('C14').NumberFormat = '$#,##0.00'
    $ws.Range('B2:B3').NumberFormat = '0.00'
    $lo = $ws.ListObjects.Add(1, $ws.Range('A1:E14'), $no, 1); $lo.Name = 'Data'
    $i = 0
    foreach ($n in 'Key','Mixed','Day','Month') { $sc = $wb.SlicerCaches.Add2($lo, $n); [void]$sc.Slicers.Add($ws, $no, $n, $n, 10, 400 + 130*$i, 120, 320); $i++ }
    $c = @($wb.SlicerCaches | ForEach-Object { $_ })
    $c[1].CrossFilterType = 3; $c[2].SortItems = 3; $c[2].Slicers.Item(1).NumberOfColumns = 2; $c[2].Slicers.Item(1).DisplayHeader = $false
    function Show($t) { Note "slicer_items $t"; foreach ($x in $c) { Note "  $($x.SourceName): $(($x.SlicerItems | ForEach-Object { "$($_.Name)[$(if ($_.Selected) {'s'} else {'-'})$(if ($_.HasData) {'d'} else {'-'})]" }) -join ' ')" }; Note "  hidden $((2..14 | Where-Object { $ws.Rows.Item($_).Hidden }) -join ',')" }
    Show 'start'
    $c[1].SlicerItems.Item('2.00').Selected = $false; Show '2.00 off'; $c[1].ClearManualFilter()
    $c[1].SlicerItems.Item('TRUE').Selected = $false; $c[1].SlicerItems.Item('(blank)').Selected = $false; Show 'TRUE and blank off'; $c[1].ClearManualFilter()
    $c[0].SlicerItems.Item('b').Selected = $false; $c[3].SlicerItems.Item('Jan').Selected = $false; Show 'b and Jan off'; $c[0].ClearManualFilter(); $c[3].ClearManualFilter()
    foreach ($x in @($c[2].SlicerItems | ForEach-Object { $_.Name })) { if ($x -notin '2024-08-01 12:00','2024-01-01','2024','$1,200.50') { $c[2].SlicerItems.Item($x).Selected = $false } }; Show 'four days'
  }
  Case 'pivot_slicer' { param($wb)
    $ws = $wb.Worksheets.Item(1); Fill-Sales $ws
    $ps = $wb.Worksheets.Add(); $ps.Name = 'Report'
    $pc = $wb.PivotCaches().Create(1, "'$($ws.Name)'!R1C1:R9C4")
    $pt = $pc.CreatePivotTable("'Report'!R3C1", 'Totals')
    $pt.PivotFields('Product').Orientation = 1
    [void]$pt.AddDataField($pt.PivotFields('Amount'), 'Sum', -4157)
    $sc = $wb.SlicerCaches.Add2($pt, 'Region'); [void]$sc.Slicers.Add($ps, $no, 'Region', 'Region', 20, 300, 144, 190)
    $tc = $wb.SlicerCaches.Add2($pt, "Date", $no, 2); [void]$tc.Slicers.Add($ps, $no, 'Date', 'Date', 220, 300, 300, 130)
    $sc.SlicerItems.Item('East').Selected = $false
    Note "pivot_slicer East off: $(($ps.UsedRange.Value2 | ForEach-Object { $_ }) -join '|')"
    $tc.TimelineState.SetFilterDateRange('2024-01-01', '2024-06-30')
    Note "pivot_slicer + Jan..Jun: $(($ps.UsedRange.Value2 | ForEach-Object { $_ }) -join '|')"
  }
  Case 'form_controls' { param($wb)
    $ws = $wb.Worksheets.Item(1)
    1..5 | ForEach-Object { $ws.Cells.Item($_,8).Formula = "Item $_" }
    $add = { param($k,$t,$h) $ws.Shapes.AddFormControl($k, 20, $t, 120, $h) }
    $c = & $add 1 10 20; $c.ControlFormat.LinkedCell = '$E$1'; $c.ControlFormat.Value = 1; $c.TextFrame.Characters().Text = 'Check'
    $g = & $add 4 35 70; $g.TextFrame.Characters().Text = 'Group'
    $o1 = $ws.Shapes.AddFormControl(7, 30, 50, 90, 20); $o2 = $ws.Shapes.AddFormControl(7, 30, 75, 90, 20)
    $o1.ControlFormat.LinkedCell = '$E$2'; $o2.ControlFormat.Value = 1
    $l = & $add 6 115 70; $l.ControlFormat.ListFillRange = '$H$1:$H$5'; $l.ControlFormat.LinkedCell = '$E$3'; $l.ControlFormat.Value = 3
    $m = & $add 6 190 70; $m.ControlFormat.ListFillRange = '$H$1:$H$5'; $m.ControlFormat.MultiSelect = -4154
    $d = & $add 2 265 20; $d.ControlFormat.ListFillRange = '$H$1:$H$5'; $d.ControlFormat.LinkedCell = '$E$4'; $d.ControlFormat.DropDownLines = 4; $d.ControlFormat.Value = 2
    $s = & $add 8 295 18; $s.ControlFormat.Min = 5; $s.ControlFormat.Max = 50; $s.ControlFormat.SmallChange = 3; $s.ControlFormat.LargeChange = 10; $s.ControlFormat.LinkedCell = '$E$5'; $s.ControlFormat.Value = 20
    $p = $ws.Shapes.AddFormControl(9, 160, 10, 18, 40); $p.ControlFormat.Min = 0; $p.ControlFormat.Max = 9; $p.ControlFormat.SmallChange = 2; $p.ControlFormat.LinkedCell = '$E$6'; $p.ControlFormat.Value = 4
    $b = & $add 0 320 24; $b.TextFrame.Characters().Text = 'Run'; $b.OnAction = 'DoIt'
    $t = & $add 5 350 18; $t.TextFrame.Characters().Text = 'Label'
    Note "form_controls E1:E6 = $((1..6 | ForEach-Object { $ws.Cells.Item($_,5).Text }) -join '|')"
    $c.ControlFormat.Value = 2; Note "  check mixed: $($ws.Range('E1').Text)"
    $c.ControlFormat.Value = -4146; Note "  check off: $($ws.Range('E1').Text)"
    $c.ControlFormat.Value = 1
    foreach ($v in '0','1','2','3','TRUE','x','') { $ws.Range('E2').Formula = $v; Note "  E2='$v' -> option1=$($o1.ControlFormat.Value) option2=$($o2.ControlFormat.Value)" }
    $ws.Range('E2').Formula = '2'
    foreach ($v in '1','0','x','','=NA()') { $ws.Range('E1').Formula = $v; Note "  E1='$v' -> check=$($c.ControlFormat.Value)" }
    $ws.Range('E1').Formula = 'TRUE'
    foreach ($v in '-4','7','99') { $ws.Range('E5').Formula = $v; Note "  E5=$v -> scroll=$($s.ControlFormat.Value) cell=$($ws.Range('E5').Text)" }
    $ws.Range('E5').Formula = '20'
    foreach ($v in '0','5','6','-1') { $ws.Range('E3').Formula = $v; Note "  E3=$v -> list=$($l.ControlFormat.Value) cell=$($ws.Range('E3').Text)" }
    $ws.Range('E3').Formula = '3'
  }
  Case 'cell_checkbox' { param($wb)
    $ws = $wb.Worksheets.Item(1)
    $ws.Range('A1').Formula = 'TRUE'; $ws.Range('A2').Formula = 'FALSE'
    $ws.Range('A1:A4').CellControl.SetCheckbox()
    $ws.Range('B1').Formula = '=COUNTIF(A1:A4,TRUE)'
    $ws.Range('C1').Formula = '=B1>0'; $ws.Range('C1').CellControl.SetCheckbox()
    Note "cell_checkbox A3='$($ws.Range('A3').Formula)' text='$($ws.Range('A3').Text)' A1 text='$($ws.Range('A1').Text)' type=$($ws.Range('A1').CellControl.Type)"
  }
} finally {
  $app.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($app); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
  $log | Set-Content (Join-Path $Out 'answers.txt')
}
