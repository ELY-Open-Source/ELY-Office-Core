# What the fill handle of Excel writes: .\excel_fill.ps1 -Out crates\eoc-table\tests\excel
# Run it through .tools\office.py excel. Columns: direction, format of the source, formats afterwards, source, and all cells from the first to the last
# one as formulas, with | between them. The third column is "=" when every cell has the format of the source.
param([Parameter(Mandatory)][string]$Out)
$ErrorActionPreference = 'Stop'
function Get-Fill([string]$case, [string]$format, [int]$more, [string]$way) {
  $seeds = $case.Split('|'); $n = $seeds.Count; $first = 20
  $sheet.Cells.Clear() | Out-Null
  $source = $sheet.Range($sheet.Cells.Item($first, 2), $sheet.Cells.Item($first + $n - 1, 2))
  for ($i = 0; $i -lt $n; $i++) { $cell = $sheet.Cells.Item($first + $i, 2); $cell.Formula = $seeds[$i]; $cell.NumberFormat = $format }
  $from = if ($way -eq 'up') { $first - $more } else { $first }; $to = if ($way -eq 'up') { $first + $n - 1 } else { $first + $n - 1 + $more }
  $all = $sheet.Range($sheet.Cells.Item($from, 2), $sheet.Cells.Item($to, 2))
  $answer = try { [void]$source.AutoFill($all, 0); @($from..$to | ForEach-Object { $c = $sheet.Cells.Item($_, 2); "$(if ($c.PrefixCharacter) { "'" })$($c.Formula)" }) -join '|' } catch { 'refused' }
  $formats = @($from..$to | ForEach-Object { $sheet.Cells.Item($_, 2).NumberFormat } | Select-Object -Unique)
  return (@($way, $format, $(if ($formats.Count -eq 1 -and $formats[0] -eq $format) { '=' } else { $formats -join '|' }), $case, $answer) -join "`t")
}
$log = [System.Collections.Generic.List[string]]::new()
$app = New-Object -ComObject Excel.Application
try {
  $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.AskToUpdateLinks = $false
  $log.Add("# Excel $($app.Version).$($app.Build), written by bench/office/excel_fill.ps1")
  $book = $app.Workbooks.Add(); $sheet = $book.Worksheets.Item(1)
  $cases = @(
    '1', '5', '-2', '0.5', '1|2', '1|3', '3|1', '1|2|4', '1|4|9|16', '10|10', '1.5|2', '0.1|0.2', '1|2|3|10', '1E15|2E15', '2|4|8',
    'a', 'a|b', 'a|b|c', 'Item 1', 'Item 1|Item 3', 'Item 3|Item 1', 'Item 1|Item 2|Item 4', 'Item 1|Item 1', 'Item 009', 'Item 09|Item 11', 'Item 1|Thing 1', 'Item 1|Thing 5', 'Item1', '1 Item', '1Item|3Item', 'a1b2', 'a1b', '1a2', 'Item -1',
    'Item 0', 'Item 2|Item 1', 'v1.9', 'v1.09', 'No. 5!', 'Week 1, Day 2', '12-34x', "'5", "'5|'7", "'05", 'Item 99999999999', 'Item 2147483647', 'x1|y2|x3', 'x1|y2|x3|y4', 'a 1|b', 'a|1', 'a|1|2', '1|a', '1|2|a', '1|a|2', '1|a|3|b', '1||3', '1|', '|1', 'a|',
    'Jan', 'JAN', 'jan', 'January', 'Jan|Feb', 'Jan|Mar', 'Mar|Jan', 'January|March|May', 'Nov', 'Jan|a', 'Jan|January', 'May', 'May|June', 'May|Jun', 'Mon', 'Monday', 'Mon|Wed', 'Fri', 'Sat|Mon', 'mon', 'Mon|Jan', 'Sun|Sun', 'January 1', 'Jan 5', 'Jan 1|Jan 3',
    'Q1', 'Q3', 'q2', 'Q4|Q1', 'Q1|Q3', 'Qtr 2', 'Quarter 4', 'Qtr1', 'Q5', 'Q1 2024', '1st Quarter', 'Q 3', 'QTR3', 'Quarter 1|Quarter 3', 'Q01', 'Q2x', '1st', '2nd', '1st|3rd', '11th', '1st Place', '21st', '9th', '3rd x', '1ST', '2th',
    'TRUE', 'TRUE|FALSE', '#N/A', '=1', '=A1', '=ROW()', '=1|=2', '1|=5', '=ROW()|a', '=ROW()|1|2', '1|2|=7',
    'Jan|Mar|Apr', 'Jan|Mar|May|Jul', '1 Item|3 Item', '1 Item|3 Thing', 'Item 1|Item 3|Item 5', '1st|1st', 'Item 1|Item 10', 'Q1|Q2|Q4', 'Q1|Q2|Q3', 'Q1|Qtr 2', 'Item 1||Item 3', 'Jan||Mar', '2nd Quarter|4th Quarter', '4th Quarter', '4th quarter', '5th Quarter', '1Item', '10th Item 3', '3 Item 4', "'1 ", '5 a 7', 'sUN', 'JAn', 'JAN|Feb',
    'May|JUN', 'Jun|May', 'June|May', 'May|May', 'May|a', 'Item 9|Item 10', 'Item 08|Item 9', "'Item 1 ", 'Item 1|Item', 'Item  7', 'Item 1234567890', 'Item 9999999999', 'Item 12345678901', 'Item 00000000001', '0 Item', '12 Item|10 Item', '05 Item', '1.5 Item', '-3 Item', '1,000 Item', '1st|3rd|4th', '1st|2nd Place', '101st', '111th', '1st quarter|2nd quarter',
    'Q1-24', "'Q3 ", 'FY1', 'Quarter1', 'Quarters 1', 'Qtr. 1', 'Trimester 3', 'Monday 1', 'Tues', 'Sept', 'Jan.', 'TRUE|1', 'TRUE|1|2', '#N/A|1', '1|2||a', '|1|2', '1||2||3', '1|||2', 'a||b', '||5', '1|2|3||', '0|0', '1|2|1', '5|4|3', '100|90', '1E-10|2E-10', '123456789012345|123456789012346', '0.1|0.3', '1|1|2', '0.5|a', '1.5 Item 2', 'Item 4294967295', 'Item 4294967296', 'JAN.|MAR.', 'JUNE|july', 'Jan |Feb')
  foreach ($case in $cases) { $log.Add((Get-Fill $case 'General' 7 'down')); $log.Add((Get-Fill $case 'General' 5 'up')) }
  foreach ($dated in @('45292', 'yyyy-mm-dd'), @('45292|45293', 'yyyy-mm-dd'), @('45292|45299', 'yyyy-mm-dd'), @('45292|45323', 'yyyy-mm-dd'), @('45322|45351', 'yyyy-mm-dd'), @('45322|45351|45382', 'yyyy-mm-dd'), @('45292|45383', 'yyyy-mm-dd'), @('45292|45658', 'yyyy-mm-dd'),
    @('45351|45716', 'yyyy-mm-dd'), @('45306|45337', 'yyyy-mm-dd'), @('45306|45338', 'yyyy-mm-dd'), @('45337|45306', 'yyyy-mm-dd'), @('45306|45337|45366', 'yyyy-mm-dd'), @('45306|45337|45367', 'yyyy-mm-dd'), @('45292|45292', 'yyyy-mm-dd'), @('45292.5', 'yyyy-mm-dd hh:mm'), @('45292.5|45293', 'yyyy-mm-dd hh:mm'),
    @('0.5', 'h:mm'), @('0.5|0.75', 'h:mm'), @('0.5', 'h:mm:ss'), @('1.5', '[h]:mm'), @('45292', 'mmm-yy'), @('45292|45323', 'mmm-yy'), @('45292', 'mmm'), @('45292', 'yyyy'), @('45292', 'd'), @('45292', 'dddd'), @('0.1', '0%'), @('5', '0.00'), @('5', '$#,##0.00'), @('1|2', '0.00'), @('5', '@'), @('45292|x', 'yyyy-mm-dd'), @('45292|45383|45474', 'yyyy-mm-dd'),
    @('45322', 'yyyy-mm-dd'), @('1', 'yyyy-mm-dd'), @('45292.25|45323.25', 'yyyy-mm-dd hh:mm'), @('45293|45324|45353', 'yyyy-mm-dd'),
    @('45412|45473', 'yyyy-mm-dd'), @('45322', 'mmm-yy'), @('45306', 'mmm-yy'), @('45322|45351', 'mmm-yy'), @('45321|45350', 'yyyy-mm-dd'), @('45321|45381', 'yyyy-mm-dd'), @('45320|45351', 'yyyy-mm-dd'), @('0.75|0.5', 'h:mm'), @('0.9', 'h:mm'), @('0.25|0.5|0.6', 'h:mm'), @('0.25|0.5|0.75', 'h:mm'), @('45292||45294', 'yyyy-mm-dd'), @('45292|45294|45297', 'yyyy-mm-dd'),
    @('45292', 'yyyy-mm'), @('45292', 'm/d'), @('45292', 'mmm yyyy h:mm'), @('45292', 'yyyy h:mm'), @('45292.5', 'd h:mm'), @('45292.5|45323.5', 'd h:mm'), @('45292|45323.5', 'yyyy-mm-dd'), @('0.5', 'mm:ss'), @('0.5', '[mm]:ss'), @('0.5', 'h:mm AM/PM'), @('2|4', 'h:mm'), @('45292|45323|45352', 'mmm-yy'), @('45292|45306', 'mmm-yy'), @('45292|45323', 'General'), @('45292', 'General'),
    @('1|2|4', '0.00'), @('45322|45351|45381', 'yyyy-mm-dd'), @('45292|46023', 'yyyy-mm-dd'), @('45658|45292', 'yyyy-mm-dd'), @('45323|45292', 'yyyy-mm-dd'), @('60|61', 'yyyy-mm-dd'), @('45292|45320', 'yyyy-mm-dd'),
    @('45292', 'mmm yyyy'),
    @('45292', 'mmmm-yy'),
    @('45292', 'mmmm yyyy'),
    @('45292', 'mmm yy'),
    @('45292', 'yyyy mmm'),
    @('45292', 'yy-mmm'),
    @('45292', 'mm-yy'),
    @('45292', 'mm/yyyy'),
    @('45292', 'm/yy'),
    @('45292', '[$-409]mmm-yy'),
    @('45292', 'mmm-yy;@'),
    @('45292', '[$-en-US]mmmm-yy;@'),
    @('45292', 'mmm-yy hh'),
    @('45292', 'mmmmm-yy'),
    @('45292', '"x"mmm-yy')) { $log.Add((Get-Fill $dated[0] $dated[1] 7 'down')); $log.Add((Get-Fill $dated[0] $dated[1] 5 'up')) }
  $book.Close($false)
  [IO.File]::WriteAllText((Join-Path $Out 'fill.tsv'), ($log -join "`n") + "`n")
} finally {
  foreach ($open in @($app.Workbooks)) { $open.Close($false) }
  $app.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($app); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
