# Opens the files of the example page_edges in Word without repairing them and writes what Word sees in each section.
# -Folder is the folder of the example. Word's own copy of each file goes to <Folder>/seen, one line for each to seen.jsonl.
# Run it through the machine's Office lock. It ends after about -Seconds with 10 while files are left and then goes on.
# page_edges.py compares both with what EOC wrote.
param([Parameter(Mandatory)][string]$Folder, [int]$Seconds = 900, [switch]$Pdf)
$ErrorActionPreference = 'Stop'; $clock = [Diagnostics.Stopwatch]::StartNew()
$root = (Resolve-Path -LiteralPath $Folder).Path; $out = "$root\seen.jsonl"; $now = "$root\seen.now"
New-Item -ItemType Directory -Force "$root\seen" | Out-Null
function Note($value) { Add-Content -LiteralPath $out -Encoding utf8 -Value (ConvertTo-Json -InputObject $value -Depth 6 -Compress) }
if (Test-Path -LiteralPath $now) { Note @{ file = (Get-Content -LiteralPath $now -Encoding utf8); state = 'STOPPED' }; Remove-Item -LiteralPath $now }
$done = @{}; if (Test-Path -LiteralPath $out) { foreach ($line in Get-Content -LiteralPath $out -Encoding utf8) { $done[(ConvertFrom-Json $line).file] = 1 } }
$files = @(Get-ChildItem -LiteralPath "$root\word" -Filter 'edges_*.docx' | Where-Object { -not $done[$_.Name] } | Sort-Object Name)
if (-not $files) { 'nothing left'; exit 0 }
$word = New-Object -ComObject Word.Application; $left = $false
try {
    $word.AutomationSecurity = 3; $word.Visible = $false; $word.DisplayAlerts = 0
    foreach ($file in $files) {
        if ($clock.Elapsed.TotalSeconds -gt $Seconds) { $left = $true; break }
        Set-Content -LiteralPath $now -Value $file.Name -Encoding utf8; $doc = $null
        try {
            $doc = $word.Documents.Open($file.FullName, $false, $true, $false, '', '', $false, '', '', 0, 0, $false, $false, 0, $true)
            $sections = foreach ($section in $doc.Sections) {
                $numbers = $section.PageSetup.LineNumbering
                $sides = foreach ($side in -1, -2, -3, -4) {
                    $line = $section.Borders.Item($side)
                    , @($line.LineStyle, $line.LineWidth, $line.Color)
                }
                $all = $section.Borders
                @{ sides = @($sides); space = @($all.DistanceFromTop, $all.DistanceFromLeft, $all.DistanceFromBottom, $all.DistanceFromRight)
                    from = $all.DistanceFrom; front = $all.AlwaysInFront; first = $all.EnableFirstPageInSection; other = $all.EnableOtherPagesInSection
                    active = $numbers.Active; every = $numbers.CountBy; start = $numbers.StartingNumber; distance = $numbers.DistanceFromText; restart = $numbers.RestartMode }
            }
            $silent = 0; foreach ($paragraph in $doc.Paragraphs) { $silent += [int]($paragraph.NoLineNumber -ne 0) }
            $pages = $doc.ComputeStatistics(2)
            if ($Pdf) { $doc.ExportAsFixedFormat("$root\seen\$($file.BaseName).word.pdf", 17) }
            $doc.SaveAs2("$root\seen\$($file.Name)", 16, $false, '', $false)
            Note @{ file = $file.Name; state = 'GOOD'; pages = $pages; silent = $silent; sections = @($sections) }
        } catch { Note @{ file = $file.Name; state = $(if ($doc) { 'UNREAD' } else { 'REFUSED' }); error = "$($_.Exception.Message)" } } finally {
            if ($doc) { $doc.Close(0); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($doc) }
            Remove-Item -LiteralPath $now -ErrorAction Ignore }
    }
} finally { try { $word.Quit(0) } catch { }; [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($word); [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
if ($left) { exit 10 }
