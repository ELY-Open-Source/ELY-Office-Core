# Read workbooks as Excel sees them: first as stored, then after CalculateFullRebuild.
# Run through .tools/office.py. $Jobs is a JSON array of { path, out, formulas, probe }.
param([Parameter(Mandatory)][string]$Jobs)
$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @'
using System; using System.Collections.Generic; using System.Globalization; using System.IO; using System.Text;
public static class Dump {
  static readonly Dictionary<int,string> Errors = new Dictionary<int,string> {
    {2000,"#NULL!"},{2007,"#DIV/0!"},{2015,"#VALUE!"},{2023,"#REF!"},{2029,"#NAME?"},{2036,"#NUM!"},{2042,"#N/A"},
    {2043,"#GETTING_DATA"},{2045,"#SPILL!"},{2046,"#CONNECT!"},{2047,"#BLOCKED!"},{2048,"#UNKNOWN!"},{2049,"#FIELD!"},
    {2050,"#CALC!"},{2051,"#EXTERNAL!"},{2052,"#PYTHON!"}};
  static string Escape(string s) { return s.Replace("\\","\\\\").Replace("\t","\\t").Replace("\r","\\r").Replace("\n","\\n"); }
  public static string Show(object v) {
    if (v is double d) return "n:" + d.ToString("R", CultureInfo.InvariantCulture);
    if (v is bool b) return b ? "b:TRUE" : "b:FALSE";
    if (v is string s) return "t:" + Escape(s);
    if (v is int e) return "e:" + (Errors.TryGetValue(e + 2146828288, out var name) ? name : e.ToString());
    throw new InvalidDataException(v.GetType().FullName);
  }
  public static long Write(StreamWriter to, string sheet, object block, int top, int left, bool formulas) {
    long count = 0;
    var cells = block as object[,];
    if (cells == null) { cells = (object[,])Array.CreateInstance(typeof(object), new[]{1,1}, new[]{1,1}); cells[1,1] = block; }
    for (int r = 1; r <= cells.GetLength(0); r++) for (int c = 1; c <= cells.GetLength(1); c++) {
      var v = cells[r,c];
      if (v == null || (formulas && !(v is string t && t.StartsWith("=")))) continue;
      to.Write(sheet); to.Write('\t'); to.Write(top + r - 1); to.Write('\t'); to.Write(left + c - 1); to.Write('\t');
      to.WriteLine(formulas ? Escape((string)v) : Show(v)); count++;
    }
    return count;
  }
}
'@
function Export-Cells($Book, [string]$Path, [string]$Kind) {
  $to = [IO.StreamWriter]::new($Path, $false, [Text.UTF8Encoding]::new($false)); $to.NewLine = "`n"; $count = 0
  try {
    foreach ($sheet in $Book.Worksheets) {
      $used = $sheet.UsedRange
      $last = $used.Row + $used.Rows.Count - 1; $wide = $used.Column + $used.Columns.Count - 1
      for ($top = $used.Row; $top -le $last; $top += 4000) {
        $end = [Math]::Min($last, $top + 3999)
        $area = $sheet.Range($sheet.Cells.Item($top, $used.Column), $sheet.Cells.Item($end, $wide))
        if ($Kind -eq 'formulas') { $block = $area.Formula2 } else { $block = $area.Value2 }
        $count += [Dump]::Write($to, $sheet.Name, $block, $top, $used.Column, $Kind -eq 'formulas')
      }
    }
  } finally { $to.Dispose() }
  $count
}
$list = Get-Content -Raw -LiteralPath $Jobs | ConvertFrom-Json
$inventory = Join-Path $PSScriptRoot 'excel_inventory.ps1'
$excel = New-Object -ComObject Excel.Application
try {
  $excel.Visible = $false; $excel.DisplayAlerts = $false; $excel.AutomationSecurity = 3; $excel.AskToUpdateLinks = $false
  $excel.ScreenUpdating = $false; $excel.EnableEvents = $false
  $blank = $excel.Workbooks.Add()
  $excel.Calculation = -4135; $excel.CalculateBeforeSave = $false
  foreach ($job in $list) {
    $watch = [Diagnostics.Stopwatch]::StartNew(); $book = $null
    $fact = [ordered]@{ path = Split-Path -Leaf $job.path; version = $excel.Version; build = $excel.Build
      calculation_version = $excel.CalculationVersion; language = $excel.International(1); region = $excel.International(2)
      decimal = $excel.International(3); list = $excel.International(5) }
    try {
      # UpdateLinks, ReadOnly, Format, Password, WriteResPassword, IgnoreReadOnlyRecommended, Origin, Delimiter, Editable, Notify, Converter, AddToMru, Local, CorruptLoad
      $book = $excel.Workbooks.Open($job.path, 0, $true, 5, '', '', $true, 2, ',', $false, $false, 0, $false, $false, 0)
      $fact.date1904 = $book.Date1904; $fact.precision_as_displayed = $book.PrecisionAsDisplayed
      $fact.force_full = $book.ForceFullCalculation; $fact.file_calculation = $book.CalculationVersion
      $fact.iteration = $excel.Iteration; $fact.max_iterations = $excel.MaxIterations; $fact.max_change = $excel.MaxChange
      $fact.before = Export-Cells $book "$($job.out).before.tsv" 'values'
      if ($job.formulas) { $fact.formulas = Export-Cells $book "$($job.out).formulas.tsv" 'formulas' }
      if ($job.probe) { $fact.content = & $inventory -Book $book }
      $excel.CalculateFullRebuild()
      if ($excel.CalculationState -ne 0) { throw "calculation state $($excel.CalculationState)" }
      $fact.after = Export-Cells $book "$($job.out).after.tsv" 'values'
    } catch { $fact.error = "$($_.Exception.Message) @ $($_.InvocationInfo.ScriptLineNumber)" }
    finally { if ($book) { $book.Close($false) } }
    $fact.seconds = [Math]::Round($watch.Elapsed.TotalSeconds, 1)
    ConvertTo-Json -Depth 12 $fact | Set-Content -LiteralPath "$($job.out).json" -Encoding utf8NoBOM
    "$($fact.path) $($fact.seconds)s before=$($fact.before) after=$($fact.after) $($fact.error)"
  }
  $blank.Close($false)
} finally {
  $excel.Quit(); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($excel); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
