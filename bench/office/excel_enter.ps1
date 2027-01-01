# Find the formulas Excel refuses to accept. $In holds one formula per line, $Out receives each cause and refused line.
param([Parameter(Mandatory)][string]$In, [Parameter(Mandatory)][string]$Out)
$ErrorActionPreference = 'Stop'
$lines = [IO.File]::ReadAllLines($In)
$refused = [Collections.Generic.List[string]]::new()
$excel = New-Object -ComObject Excel.Application
function Test-Block($Sheet, [int]$From, [int]$Count) {
  $block = [object[,]]::new($Count, 1)
  for ($i = 0; $i -lt $Count; $i++) { $block[$i, 0] = $lines[$From + $i] }
  try { $Sheet.Range("A1:A$Count").Formula2 = $block; return } catch { $why = $_.Exception.GetType().Name }
  if ($Count -eq 1) { $refused.Add("$why`t$($lines[$From])"); return }
  $half = [Math]::Floor($Count / 2)
  Test-Block $Sheet $From $half
  Test-Block $Sheet ($From + $half) ($Count - $half)
}
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.AskToUpdateLinks = $false
  $excel.ScreenUpdating = $false; $excel.EnableEvents = $false
  $book = $excel.Workbooks.Add(); $excel.Calculation = -4135
  $sheet = $book.Worksheets.Item(1); $data = $book.Worksheets.Add(); $data.Name = 'D'
  for ($from = 0; $from -lt $lines.Length; $from += 256) {
    Test-Block $sheet $from ([Math]::Min(256, $lines.Length - $from))
  }
  $book.Close($false)
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
[IO.File]::WriteAllLines($Out, $refused)
"$($lines.Length) formulas, $($refused.Count) refused"
