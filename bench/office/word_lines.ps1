# Exports one generated document to PDF. Run it only through the Office lock, see word_lines.py.
param([Parameter(Mandatory)][string]$Source, [Parameter(Mandatory)][string]$Target)
$ErrorActionPreference = 'Stop'
$word = New-Object -ComObject Word.Application
$file = $null
try {
    $word.AutomationSecurity = 3
    $word.Visible = $false
    $word.DisplayAlerts = 0
    "Word $($word.Version) build $($word.Build)"
    $file = $word.Documents.Open($Source, $false, $true, $false)
    $file.ExportAsFixedFormat($Target, 17)
} finally {
    if ($file) { $file.Close(0) }
    $word.Quit(0)
    [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($word)
}
