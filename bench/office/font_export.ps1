# Exports the files of font_cases.py as PDF. -Folder takes several, parted by commas.
# Word keeps the description of a font for the whole session, so folders with the same names need runs of their own. Run it only through the Office lock.
param([Parameter(Mandatory)][ValidateSet('word', 'excel', 'powerpoint')][string]$App, [Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
$folders = @($Folder -split ',' | ForEach-Object { (Resolve-Path -LiteralPath $_).Path })
$kind = @{ word = 'Word', 'docx'; excel = 'Excel', 'xlsx'; powerpoint = 'PowerPoint', 'pptx' }[$App]
$office = New-Object -ComObject "$($kind[0]).Application"
$file = $null
function Close-File {
    if (-not $script:file) { return }
    switch ($App) { 'word' { $script:file.Close(0) } 'excel' { $script:file.Close($false) } 'powerpoint' { $script:file.Close() } }
    [void][Runtime.InteropServices.Marshal]::ReleaseComObject($script:file)
    $script:file = $null
}
try {
    $office.AutomationSecurity = 3
    foreach ($place in $folders) {
        $in, $out = (Join-Path $place "$App.$($kind[1])"), (Join-Path $place "$App.pdf")
        switch ($App) {
            'word' {
                $office.Visible = $false; $office.DisplayAlerts = 0
                $file = $office.Documents.Open($in, $false, $true, $false, '', '', $false, '', '', 0, 0, $true, $false, 0, $true)
                $file.ExportAsFixedFormat($out, 17)
            }
            'excel' {
                $office.Visible = $false; $office.DisplayAlerts = $false; $office.AskToUpdateLinks = $false
                $file = $office.Workbooks.Open($in, 0, $true)
                $file.ExportAsFixedFormat(0, $out)
            }
            'powerpoint' {
                $office.DisplayAlerts = 1
                $file = $office.Presentations.Open($in, -1, 0, 0)
                $file.SaveCopyAs($out, 32)
            }
        }
        "$App $($office.Version).$($office.Build) $((Get-Item -LiteralPath $out).Length) bytes"
        Close-File
    }
} finally {
    Close-File
    if ($App -eq 'word') { $office.Quit(0) } else { $office.Quit() }
    [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($office)
    [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
