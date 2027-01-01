# Writes the text and the list label of every paragraph as JSON. Run it through the machine's Office lock.
param([Parameter(Mandatory)][string]$File, [Parameter(Mandatory)][string]$Out)
$ErrorActionPreference = 'Stop'
if (-not $IsWindows -or -not [type]::GetTypeFromProgID('Word.Application')) { 'skipped: Microsoft Word is not installed'; exit 0 }
function Read-Labels {
    $word = New-Object -ComObject Word.Application
    try {
        $word.Visible = $false
        $word.DisplayAlerts = 0
        $word.AutomationSecurity = 3
        $doc = $word.Documents.Open((Resolve-Path -LiteralPath $File).Path, $false, $true, $false, '', '', $false, '', '', 0, 0, $true, $false, 0, $true)
        $rows = @(foreach ($p in $doc.Paragraphs) { $r = $p.Range; , @($r.Text.TrimEnd("`r"), $r.ListFormat.ListString) })
        [ordered]@{ build = "$($word.Version) $($word.Build)"; rows = $rows } | ConvertTo-Json -Depth 4 -Compress |
            Set-Content -LiteralPath $Out -Encoding utf8
        $doc.Close(0)
        "$($rows.Count) labels"
    } finally {
        $word.Quit(0)
        [void][Runtime.InteropServices.Marshal]::ReleaseComObject($word)
    }
}
Read-Labels
foreach ($pass in 1, 2) { [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
