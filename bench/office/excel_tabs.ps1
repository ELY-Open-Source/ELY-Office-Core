# Lets Excel write the workbooks below tests/fixtures/tabs and tests/fixtures/threads. clean_package.py then takes the names of people out.
param([string]$Out)
$ErrorActionPreference = 'Stop'
$excel = New-Object -ComObject Excel.Application
try {
    $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3
    "build $($excel.Version).$($excel.Build)"
    function Fill($sheet, $factor) {
        for ($r = 1; $r -le 5; $r++) { $sheet.Cells.Item($r, 1).Value2 = "K$r"; $sheet.Cells.Item($r, 2).Value2 = $r * $factor; $sheet.Cells.Item($r, 3).Formula = "=B$r*2" }
    }
    function Base() {
        $wb = $excel.Workbooks.Add(-4167)
        $a = $wb.Worksheets.Item(1); $a.Name = 'Data'; Fill $a 10
        $b = $wb.Worksheets.Add([Type]::Missing, $a); $b.Name = 'Second'; Fill $b 7
        $c = $wb.Worksheets.Add([Type]::Missing, $b); $c.Name = 'Third'; Fill $c 3
        $c.Range('E1').Formula = '=SUM(Data!B1:B5)+Second!B1'
        return $wb
    }
    function Finish($wb) {
        $b = $wb.Worksheets.Item('Second')
        [void]$b.Names.Add('local_name', '=Second!$B$1:$B$5')
        [void]$wb.Names.Add('global_name', '=Data!$B$1')
        $b.Range('E1').Formula = '=SUM(local_name)'
        $b.PageSetup.PrintTitleRows = '$1:$1'; $b.PageSetup.PrintArea = '$A$1:$C$5'
        $b.Activate()
    }
    function Save($wb, $name, $format) {
        $path = Join-Path $Out $name
        if (Test-Path $path) { Remove-Item $path }
        $wb.SaveAs($path, $format); $wb.Close($false); "saved $name"
    }
    $wb = Base
    $data = $wb.Worksheets.Item('Data')
    $chart = $wb.Charts.Add([Type]::Missing, $data)
    $chart.ChartType = 51; $chart.SetSourceData($data.Range('A1:B5')); $chart.Name = 'Diagram'
    $chart.HasTitle = $true; $chart.ChartTitle.Text = 'Chart tab'
    Finish $wb; Save $wb 'chart.xlsx' 51

    $wb = Base
    $dialog = $wb.DialogSheets.Add([Type]::Missing); $dialog.Name = 'Dialog'
    $dialog.Move([Type]::Missing, $wb.Worksheets.Item('Data'))
    Finish $wb; Save $wb 'dialog.xlsx' 51

    $wb = Base
    $macro = $wb.Excel4MacroSheets.Add(); $macro.Name = 'Macro'
    $macro.Range('A1').Value2 = 'double'; $macro.Range('A2').Formula = '=ARGUMENT("x",1)'; $macro.Range('A3').Formula = '=RETURN(x*2)'
    $macro.Move([Type]::Missing, $wb.Worksheets.Item('Data'))
    [void]$wb.Names.Add('double', '=Macro!$A$1', $true, 1)
    Finish $wb; Save $wb 'macro.xlsm' 52

    $wb = Base
    $data = $wb.Worksheets.Item('Data')
    $first = $wb.Charts.Add($data); $first.ChartType = 4; $first.SetSourceData($data.Range('A1:B5')); $first.Name = 'First'
    $last = $wb.Charts.Add([Type]::Missing, $wb.Worksheets.Item('Third')); $last.ChartType = 5; $last.SetSourceData($data.Range('A1:B5')); $last.Name = 'Last'
    $last.Visible = 0
    Finish $wb; $first.Activate(); Save $wb 'ends.xlsx' 51

    $wb = $excel.Workbooks.Add(-4167)
    $a = $wb.Worksheets.Item(1); $a.Name = 'Data'
    $a.Range('A1').Value2 = 'Key'; $a.Range('B1').Value2 = 'Value'; $a.Range('C1').Value2 = 'Double'
    for ($r = 2; $r -le 7; $r++) { $a.Cells.Item($r, 1).Value2 = "K$r"; $a.Cells.Item($r, 2).Value2 = $r * 10; $a.Cells.Item($r, 3).Formula = "=B$r*2" }
    Add-Type -AssemblyName System.Drawing
    $dot = New-Object System.Drawing.Bitmap 6, 4; $dot.SetPixel(2, 1, [System.Drawing.Color]::Red); $dot.Save((Join-Path $Out 'dot.png')); $dot.Dispose()
    $shape = $a.Shapes.AddChart2(201, 51, 250, 10, 300, 180)
    $shape.Chart.SetSourceData($a.Range('A1:B7')); $shape.Chart.HasTitle = $true; $shape.Chart.ChartTitle.Text = 'Values'
    $pie = $a.Shapes.AddChart2(251, 5, 250, 210, 220, 160); $pie.Chart.SetSourceData($a.Range('A1:A7,C1:C7'))
    [void]$a.Shapes.AddPicture((Join-Path $Out 'dot.png'), 0, -1, 20, 200, 72, 48)
    $box = $a.Shapes.AddShape(5, 110, 200, 100, 48); $box.TextFrame2.TextRange.Text = 'Shape'
    [void]$a.Range('B3').AddComment('First note'); [void]$a.Range('C5').AddComment("Second note`nwith two lines"); $a.Range('C5').Comment.Visible = $true
    $rule = $a.Range('B2:B7').FormatConditions.Add(1, 5, '=40'); $rule.Interior.Color = 65535
    [void]$a.Range('A10').Validation.Add(3, 1, 1, '=$A$2:$A$7')
    [void]$a.Hyperlinks.Add($a.Range('A12'), 'https://example.invalid/', '', 'tip', 'Link'); [void]$a.Hyperlinks.Add($a.Range('A13'), '', 'Data!B2', '', 'Inside')
    $b = $wb.Worksheets.Add([Type]::Missing, $a); $b.Name = 'Report'
    $b.Range('A1').Formula = '=SUM(Data!B2:B7)'; $b.Range('A2').Formula = '=SUM(Data:Report!E1)'
    $a.PageSetup.PrintArea = '$A$1:$H$30'; $a.Activate()
    Save $wb 'rich.xlsx' 51

    $wb = $excel.Workbooks.Add(); $s = $wb.Worksheets.Item(1); $s.Name = 'Data'
    for ($i = 1; $i -le 5; $i++) { $s.Cells.Item($i, 1).Value2 = "K$i"; $s.Cells.Item($i, 2).Value2 = $i * 10 }
    $t = $s.Range('A1').AddCommentThreaded('First question')
    [void]$t.AddReply('First answer'); [void]$t.AddReply("Second answer`nwith two lines")
    [void]$s.Range('B3').AddCommentThreaded('  Spaces & <signs> ')
    $d = $s.Range('D4').AddCommentThreaded('Settled')
    $d.Resolved = $true
    $n = $s.Range('C2').AddComment('A note'); $n.Visible = $true
    $two = $wb.Worksheets.Add([Type]::Missing, $s); $two.Name = 'Second'
    [void]$two.Range('A1').AddCommentThreaded('On the second sheet')
    Save $wb 'threads.xlsx' 51
    $wb = $excel.Workbooks.Add(); $s = $wb.Worksheets.Item(1); $s.Name = 'Data'
    $s.Range('A1').Value2 = 'K1'
    [void]$s.Range('A1').AddComment('Hidden note'); $n = $s.Range('C5').AddComment('Shown note'); $n.Visible = $true
    Save $wb 'strict_notes.xlsx' 61
    $wb = $excel.Workbooks.Add(); $s = $wb.Worksheets.Item(1); $s.Name = 'Data'
    [void]$s.Range('A1').AddCommentThreaded('Strict question').AddReply('Strict answer')
    Save $wb 'strict_threads.xlsx' 61
} finally {
    $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel)
    [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
