# Applies every built-in table style once, so that PowerPoint writes its definition into the copy.
param([Parameter(Mandatory)][string]$Deck, [Parameter(Mandatory)][string]$Styles, [Parameter(Mandatory)][string]$Copy)
$ErrorActionPreference = 'Stop'
if (Get-Process POWERPNT -ErrorAction SilentlyContinue) { 'PowerPoint is already running: nothing done'; exit 3 }
$app = New-Object -ComObject PowerPoint.Application
$app.AutomationSecurity = 3
$app.DisplayAlerts = 1
try {
    $deck = $app.Presentations.Open([IO.Path]::GetFullPath($Deck), -1, 0, 0)
    try {
        $table = ($deck.Slides(1).Shapes | Where-Object HasTable | Select-Object -First 1).Table
        foreach ($id in Get-Content $Styles) {
            $table.ApplyStyle($id, $false)
            if ($table.Style.Id -ne $id) { throw "PowerPoint does not know $id" }
        }
        $deck.SaveCopyAs([IO.Path]::GetFullPath($Copy))
    } finally { $deck.Saved = -1; $deck.Close() }
} finally {
    $app.Quit()
    [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($app)
}
