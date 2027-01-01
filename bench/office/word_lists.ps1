# Opens every document of a folder in Word, stores the mark of each paragraph, and saves DOCX files as RTF and HTML too.
# Run it through the machine's Office lock.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
$word = New-Object -ComObject Word.Application
try {
    $word.Visible = $false; $word.DisplayAlerts = 0; $word.AutomationSecurity = 3
    "build $($word.Build)"
    foreach ($file in Get-ChildItem -LiteralPath $Folder -File | Where-Object Extension -in '.docx', '.html', '.rtf' | Sort-Object Name) {
        $doc = $word.Documents.Open($file.FullName, $false, $true, $false)
        $rows = foreach ($p in $doc.Paragraphs) { $r = $p.Range; [ordered]@{
            text = $r.Text.Trim(); mark = $r.ListFormat.ListString; level = $r.ListFormat.ListLevelNumber
            left = $p.LeftIndent; first = $p.FirstLineIndent } }
        ConvertTo-Json -InputObject @($rows) | Set-Content -LiteralPath "$($file.FullName).json" -Encoding utf8
        if ($file.Extension -eq '.docx') {
            $base = Join-Path $Folder $file.BaseName
            $doc.SaveAs2("$base.rtf", 6); $doc.WebOptions.Encoding = 65001; $doc.SaveAs2("$base.htm", 8)
        }
        $doc.Close(0)
        "done $($file.Name)"
    }
} finally { $word.Quit(0); [void][Runtime.InteropServices.Marshal]::ReleaseComObject($word) }
