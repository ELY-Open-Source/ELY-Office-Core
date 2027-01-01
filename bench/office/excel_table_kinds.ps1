# Tables that do not hold typed data: loaded by a query, mapped to XML, and with unusual totals.
param([string]$Out)
$ErrorActionPreference = 'Stop'
$no = [Type]::Missing
$app = New-Object -ComObject Excel.Application
try {
  $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.AskToUpdateLinks = $false
  "build $($app.Version).$($app.Build)"
  function Case($name, [scriptblock]$body) {
    $wb = $app.Workbooks.Add()
    try {
      $ws = $wb.Worksheets.Item(1); $ws.Name = 'Data'
      & $body $wb $ws
      $wb.RemovePersonalInformation = $true
      $wb.SaveAs((Join-Path $Out "$name.xlsx"), 51)
      "saved $name"
    } catch { "FAILED $name : $($_.Exception.Message)" }
    $wb.Close($false)
  }
  function Query($wb, $ws) {
    [void]$wb.Queries.Add('Stock', 'let Source = #table({"Item", "Units"}, {{"Pen", 4}, {"Ink", 7}, {"Cap", 2}}) in Source')
    $lo = $ws.ListObjects.Add(0, 'OLEDB;Provider=Microsoft.Mashup.OleDb.1;Data Source=$Workbook$;Location=Stock;Extended Properties=""', $no, 1, $ws.Range('A1'))
    $lo.QueryTable.CommandType = 2; $lo.QueryTable.CommandText = [object[]]@('SELECT * FROM [Stock]')
    [void]$lo.QueryTable.Refresh($false); $lo.Name = 'Stock'
    return $lo
  }
  Case 'table_query' { param($wb, $ws) $lo = Query $wb $ws; $ws.Range('D1').Formula = '=SUM(Stock[Units])'; "  $($lo.Range.Address()) total $($ws.Range('D1').Text)" }
  Case 'table_query_column' { param($wb, $ws) $lo = Query $wb $ws; $c = $lo.ListColumns.Add(); $c.Name = 'Double'; $c.DataBodyRange.Formula = '=[@Units]*2'; "  $($lo.Range.Address()) $($ws.Range('C2').Text)" }
  Case 'table_xml' { param($wb, $ws)
    $text = '<stock><line><item>Pen</item><units>4</units></line><line><item>Ink</item><units>7</units></line></stock>'
    $map = $wb.XmlMaps.Add($text); $ws.Range('A1').Formula = 'item'; $ws.Range('B1').Formula = 'units'
    $lo = $ws.ListObjects.Add(1, $ws.Range('A1:B3'), $no, 1); $lo.Name = 'Lines'
    $lo.ListColumns.Item(1).XPath.SetValue($map, '/stock/line/item'); $lo.ListColumns.Item(2).XPath.SetValue($map, '/stock/line/units')
    "  import $($map.ImportXml($text, $true))"
    $ws.Range('D1').Formula = "=SUM($($ws.ListObjects.Item(1).Name)[units])"; "  $($ws.ListObjects.Item(1).Range.Address()) total $($ws.Range('D1').Text)" }
  Case 'table_totals' { param($wb, $ws)
    $r = 1; foreach ($line in @('A', 'B', 'C', 'D', 'E'), @('1', '2', '3', '4', '5'), @('6', '7', '8', '9', '10')) { $c = 1; foreach ($v in $line) { $ws.Cells.Item($r, $c).Formula = $v; $c++ }; $r++ }
    $lo = $ws.ListObjects.Add(1, $ws.Range('A1:E3'), $no, 1); $lo.Name = 'Lines'; $lo.ShowTotals = $true
    $ws.Range('A4').Formula = '12'; $ws.Range('B4').Formula = 'Text'; $ws.Range('C4').Formula = '=12+1'; $ws.Range('D4').Formula = '=SUM(Lines[D])+1'; $lo.ListColumns.Item(5).TotalsCalculation = 2
    "  totals $((1..5 | ForEach-Object { $ws.Cells.Item(4, $_).Formula }) -join ' | ')" }
  Case 'table_totals_hidden' { param($wb, $ws)
    $r = 1; foreach ($line in @('A', 'B'), @('1', '2'), @('6', '7')) { $c = 1; foreach ($v in $line) { $ws.Cells.Item($r, $c).Formula = $v; $c++ }; $r++ }
    $lo = $ws.ListObjects.Add(1, $ws.Range('A1:B3'), $no, 1); $lo.Name = 'Lines'; $lo.ShowTotals = $true; $lo.ListColumns.Item(1).TotalsCalculation = 1; $lo.ShowTotals = $false; $lo.ShowAutoFilter = $false }
  Case 'table_no_header' { param($wb, $ws)
    $r = 1; foreach ($line in @('A', 'B'), @('1', '2'), @('6', '7')) { $c = 1; foreach ($v in $line) { $ws.Cells.Item($r, $c).Formula = $v; $c++ }; $r++ }
    $lo = $ws.ListObjects.Add(1, $ws.Range('A1:B3'), $no, 1); $lo.Name = 'Lines'; $lo.ShowHeaders = $false; $ws.Range('D1').Formula = '=SUM(Lines[B])'; "  total $($ws.Range('D1').Text)" }
} finally { $app.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($app); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
