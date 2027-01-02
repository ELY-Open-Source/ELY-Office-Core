# Ask Excel which sheet names it shows in quotes: every character of the basic plane, and the names of the test data.
# Run through .tools/office.py with -Chars <new file> in two parts (-From 128 -To 32768, then 32768 to 65536), or with -Names.
param([string]$Chars, [int]$From = 128, [int]$To = 65536, [string]$Names)
$ErrorActionPreference = 'Stop'
$app = New-Object -ComObject Excel.Application
try {
    $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3; $app.ScreenUpdating = $false
    $book = $app.Workbooks.Add(); $s = $book.Worksheets.Item(1); $z = $book.Worksheets.Add(); $z.Name = 'Zz top'
    $cell = $z.Range('A1'); $cell.Formula = "='$($s.Name)'!B2"
    function Ask([string]$name) {
        $s.Name = $name
        if ($cell.Formula.StartsWith("='")) { 'quoted' } else { 'plain' }
    }
    function Ask-Group([int[]]$codes) {
        $answer = Ask "x$(-join ($codes | ForEach-Object { [char]$_ }))x"
        if ($answer -eq 'plain' -or $codes.Count -eq 1) { foreach ($c in $codes) { "in`t$('{0:X4}' -f $c)`t$answer" }; return }
        $half = [Math]::Floor($codes.Count / 2)
        Ask-Group $codes[0..($half - 1)]
        Ask-Group $codes[$half..($codes.Count - 1)]
    }
    if ($Chars) {
        $lines = for ($at = $From; $at -lt $To; $at += 24) {
            $codes = @($at..([Math]::Min($at + 23, $To - 1)) | Where-Object { $_ -lt 0xD800 -or $_ -gt 0xDFFF })
            if ($codes) { Ask-Group $codes }
            foreach ($c in $codes) { "first`t$('{0:X4}' -f $c)`t$(Ask "$([char]$c)x")" }
        }
        [IO.File]::WriteAllLines($Chars, [string[]]$lines)
    }
    if ($Names) {
        $lines = foreach ($line in [IO.File]::ReadAllLines($Names)) {
            if ($line.StartsWith('#')) { $line; continue }
            $name = $line.Split("`t")[0]
            "$name`t$(Ask ([regex]::Replace($name, '\\u\{(\w+)\}', { [char]::ConvertFromUtf32([Convert]::ToInt32($args[0].Groups[1].Value, 16)) })))"
        }
        [IO.File]::WriteAllText($Names, ($lines -join "`n") + "`n")
    }
    "Excel $($app.Version).$($app.Build)"
} finally {
    foreach ($book in @($app.Workbooks)) { $book.Close($false) }
    $app.Quit()
    [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($app)
    [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
