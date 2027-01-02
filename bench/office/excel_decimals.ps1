# The number formats that the two buttons for decimal places make of others: .\excel_decimals.ps1 -Out crates\eoc-table\tests\excel
# Run it through .tools\office.py excel. Columns: format, content, column width, shown text, more places, fewer places.
param([Parameter(Mandatory)][string]$Out)
$ErrorActionPreference = 'Stop'
$log = [System.Collections.Generic.List[string]]::new()
$app = New-Object -ComObject Excel.Application
try {
  $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.AskToUpdateLinks = $false
  $log.Add("# Excel $($app.Version).$($app.Build), written by bench/office/excel_decimals.ps1")
  $book = $app.Workbooks.Add(); $sheet = $book.Worksheets.Item(1); $cell = $sheet.Range('B2')
  function Add-Case([string]$code, [string]$content, [double]$width) {
    $made = foreach ($button in 'DecimalsIncrease', 'DecimalsDecrease') {
      # Typed content may choose a format itself, so the format follows it.
      $cell.Formula = $content; $cell.NumberFormat = $code; $cell.ColumnWidth = $width; $shown = $cell.Text
      [void]$cell.Select(); $app.CommandBars.ExecuteMso($button); $cell.NumberFormat
    }
    $log.Add((@($code, $content, $width, $shown) + $made) -join "`t")
  }
  foreach ($width in 60, 8.43, 5) {
    foreach ($content in '42.123456789', '=1/3', '=-2/3', '100000.123456789', '0.00001', '0.000012345', '12345678901', '123456789012', '1.5E-10', '0.1', '=1E+15/7', '1E+5', '1E+20', '99999999999', '0', '12', '-1234.5', '=TRUE', '=NA()', 'abc', "'12.5", '') {
      Add-Case 'General' $content $width
    }
  }
  foreach ($code in '0', '0.0', '0.00', '0.000', '#,##0', '#,##0.00', '0%', '0.00%', '0.00E+00', '##0.0E+0', '0E+00', '#.##', '0.0#', '0.#', '#', '?0.0?', '"$"#,##0.00', '$#,##0_);($#,##0)', '#,##0.00_);[Red](#,##0.00)',
    '_(* #,##0.00_);_(* (#,##0.00);_(* "-"??_);_(@_)', '_(* #,##0_);_(* (#,##0);_(* "-"_);_(@_)', '# ?/?', '# ??/16', 'yyyy-mm-dd', 'h:mm', 'mm:ss.0', '[h]:mm:ss', '[mm]', '@', '"x"0.0"y"', '0.00;-0.0;0', '0,', '0.0,,"M"', '[>100]0.0;0.00', '[Red]0.0',
    '0.00 "a.b"', '00000', '000-00-0000', '"text"', "0.$('0' * 29)", "0.$('0' * 30)", 'General;-General;0', '0.00;;', '\-0.0', '0_.0.0', '[$-409]0.0', '0.0%;[Red]-0.0%', '#,##0.0##', '??', '?.?', '0.?', '0 0', '#,###.00', '0.0 0', '0.00 %',
    '0.00E+00;0.0', '_-0.0', '*-0.0', '0.0;@', '[=1]0.0;General', 'General" kg"', '0" kg."', '0.', '0.00_ ', '0.0\,', '-0', '00.00', '# ##0.00', '.00', '.0', '#.0#', '0.0.0', '0;0;??', '0;??') {
    Add-Case $code '42.125' 60
  }
  foreach ($pair in @('0.0', '0.000'), @('General', '0.00'), @('0.00', 'General'), @('yyyy-mm-dd', '0.0'), @('0.0', 'yyyy-mm-dd')) {
    $both = $sheet.Range('D2:D3'); $sheet.Range('D2').Value2 = [double]1.5; $sheet.Range('D3').Value2 = [double]2.25
    $sheet.Range('D2').NumberFormat = $pair[0]; $sheet.Range('D3').NumberFormat = $pair[1]
    [void]$both.Select(); $app.CommandBars.ExecuteMso('DecimalsIncrease')
    $log.Add("# selection: $($pair -join ' and ') become $($sheet.Range('D2').NumberFormat) and $($sheet.Range('D3').NumberFormat)")
  }
  $book.Close($false)
  [IO.File]::WriteAllText((Join-Path $Out 'decimals.tsv'), ($log -join "`n") + "`n")
} finally {
  foreach ($open in @($app.Workbooks)) { $open.Close($false) }
  $app.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($app); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
