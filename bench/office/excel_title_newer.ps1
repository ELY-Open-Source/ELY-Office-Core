# A newer chart whose title is linked to a cell, and the same after the cell went. Excel cannot make this link itself,
# neither by hand nor by its object model, but it follows one in a file, so the link is put into the saved part.
# tests/fixtures/charts/title_newer.xlsx is title.none.xlsx without the name of the user and the folder it was saved in.
param([string]$Out)
Add-Type -AssemblyName System.IO.Compression.FileSystem
$xl = New-Object -ComObject Excel.Application
try {
  $xl.Visible = $false; $xl.DisplayAlerts = $false; $xl.AutomationSecurity = 3; "Excel $($xl.Version).$($xl.Build)"
  $wb = $xl.Workbooks.Add(); while ($wb.Worksheets.Count -gt 1) { [void]$wb.Worksheets.Item(2).Delete() }
  $d = $wb.Worksheets.Item(1); $d.Name = 'Data'; $new = $wb.Worksheets.Add([Type]::Missing, $d); $new.Name = 'New'
  for ($i = 1; $i -le 6; $i++) { $d.Cells.Item($i + 3, 1).Formula = "Item$i"; $d.Cells.Item($i + 3, 2).Formula = "$($i * 3 % 7 + 1)" }
  $d.Range('B3').Formula = 'Amount'; $d.Range('D1').Formula = 'Linked title'
  [void]$d.Activate(); [void]$d.Range('A3:B9').Select(); $d.Shapes.AddChart2(-1, 119, 300, 20, 400, 250).Chart.HasTitle = $true
  $plain = Join-Path $Out 'title.plain.xlsx'; $wb.SaveAs($plain, 51); $wb.Close($false); $wb = $null
  $zip = [IO.Compression.ZipFile]::Open($plain, 'Update'); $entry = $zip.GetEntry('xl/charts/chartEx1.xml')
  $reader = [IO.StreamReader]::new($entry.Open()); $xml = $reader.ReadToEnd(); $reader.Dispose(); $entry.Delete()
  $linked = [regex]::Replace($xml, '<cx:title( [^>]*?) ?/>', '<cx:title$1><cx:tx><cx:txData><cx:f>Data!$$D$$1</cx:f><cx:v>Linked title</cx:v></cx:txData></cx:tx></cx:title>')
  if ($linked -eq $xml) { throw 'no title to link' }
  $writer = [IO.StreamWriter]::new($zip.CreateEntry('xl/charts/chartEx1.xml').Open()); $writer.Write($linked); $writer.Dispose(); $zip.Dispose()
  foreach ($how in 'none', 'text', 'row', 'column', 'cut') {
    $wb = $xl.Workbooks.Open($plain, 0, $false); $d = $wb.Worksheets.Item('Data'); $c = $d.ChartObjects(1).Chart; $was = $c.ChartTitle.Text
    switch ($how) {
      'text' { $d.Range('D1').Formula = 'Changed' } 'row' { [void]$d.Rows.Item(1).Delete() }
      'column' { [void]$d.Columns.Item(4).Delete() } 'cut' { [void]$d.Range('D1').Cut($wb.Worksheets.Item('New').Range('B2')) }
    }
    $wb.SaveAs((Join-Path $Out "title.$how.xlsx"), 51); "$how | $was -> $($c.ChartTitle.Text)"; $wb.Close($false); $wb = $null
  }
} catch { "error $($_.Exception.Message) $($_.InvocationInfo.ScriptLineNumber)" } finally { if ($wb) { $wb.Close($false) }; $xl.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($xl); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
