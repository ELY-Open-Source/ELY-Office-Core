# Make workbooks whose conditional formats use theme and indexed colors, and write down what Excel shows.
# Run through .tools/office.py. -Out is a new directory for the workbooks and their looks.
param([Parameter(Mandatory)][string]$Out)
$ErrorActionPreference = 'Stop'
$none = [Type]::Missing
$app = New-Object -ComObject Excel.Application
[void][IO.Directory]::CreateDirectory($Out)

function Set-Theme($book) {
    $colors = 0x202020, 0xF8F8F0, 0x1F3A5F, 0xE8EEF4, 0xC8102E, 0x2E8B57, 0xFF8C00, 0x6A5ACD, 0x008B8B, 0xB8860B, 0x0000CD, 0x800080
    foreach ($k in 1..12) {
        $rgb = $colors[$k - 1]
        $book.Theme.ThemeColorScheme.Colors($k).RGB = (($rgb -band 255) -shl 16) + ($rgb -band 0xFF00) + ($rgb -shr 16)
    }
}
function Fill-Values($s) {
    foreach ($r in 1..6) { foreach ($c in 1..26) { $s.Cells.Item($r, $c).Value2 = [double]($r * 2 - 6) } }
    foreach ($c in 4, 5) { foreach ($r in 1..6) { $s.Cells.Item($r, $c).Value2 = ('red', 'blue', 'dark red', 'green', 'red', '')[$r - 1] } }
    foreach ($r in 1..6) { $s.Cells.Item($r, 9).Value2 = [double][int]((Get-Date).Date.AddDays($r - 4).ToOADate()) }
}
function Add-Rules($s) {
    function Rule($column) { , $s.Range("${column}1:${column}6").FormatConditions }
    try {
        $r = (Rule 'A').Add(1, 5, '=0'); $r.Interior.ThemeColor = 6; $r.Interior.TintAndShade = 0.6; $r.Font.ThemeColor = 5; $r.Font.TintAndShade = -0.25
    } catch { Write-Warning "$($_.InvocationInfo.ScriptLineNumber): $($_.Exception.Message)" }
    try {
        $r = (Rule 'B').Add(2, $none, '=B1<0'); $r.Interior.ThemeColor = 2; $r.Interior.TintAndShade = 0.15; $r.Font.ThemeColor = 1
        foreach ($side in -4131, -4152, -4160, -4107) { $b = $r.Borders.Item($side); $b.LineStyle = 1; $b.ThemeColor = 9; $b.TintAndShade = 0.4 }
    } catch { Write-Warning "$($_.InvocationInfo.ScriptLineNumber): $($_.Exception.Message)" }
    try {
        $r = (Rule 'C').Add(1, 3, '=0'); $r.Interior.ColorIndex = 45; $r.Font.ColorIndex = 11; $b = $r.Borders.Item(-4107); $b.LineStyle = -4115; $b.ColorIndex = 3
    } catch { Write-Warning "$($_.InvocationInfo.ScriptLineNumber): $($_.Exception.Message)" }
    try {
        $r = (Rule 'D').Add(9, $none, $none, $none, 'red', 0); $r.Interior.ThemeColor = 10; $r.Interior.TintAndShade = 0.8; $r.Font.Bold = $true; $r.Font.ThemeColor = 10
    } catch { Write-Warning "$($_.InvocationInfo.ScriptLineNumber): $($_.Exception.Message)" }
    try {
        $r = (Rule 'E').Add(10); $r.Interior.ThemeColor = 4; $r.Interior.TintAndShade = -0.1
    } catch { Write-Warning "$($_.InvocationInfo.ScriptLineNumber): $($_.Exception.Message)" }
    try {
        $r = (Rule 'F').AddTop10(); $r.Rank = 2; $r.Interior.ThemeColor = 7; $r.Font.ThemeColor = 2
    } catch { Write-Warning "$($_.InvocationInfo.ScriptLineNumber): $($_.Exception.Message)" }
    try {
        $r = (Rule 'G').AddAboveAverage(); $r.Interior.ThemeColor = 8; $r.Interior.TintAndShade = 0.4
    } catch { Write-Warning "$($_.InvocationInfo.ScriptLineNumber): $($_.Exception.Message)" }
    try {
        $r = (Rule 'H').AddUniqueValues(); $r.DupeUnique = 1; $r.Interior.ThemeColor = 3; $r.Font.ThemeColor = 4
    } catch { Write-Warning "$($_.InvocationInfo.ScriptLineNumber): $($_.Exception.Message)" }
    try {
        $r = (Rule 'I').Add(11, $none, $none, $none, $none, $none, 0); $r.Interior.ThemeColor = 5; $r.Font.ThemeColor = 1; $r.Font.Strikethrough = $true
    } catch { Write-Warning "$($_.InvocationInfo.ScriptLineNumber): $($_.Exception.Message)" }
    try {
        $r = (Rule 'J').Add(2, $none, '=TRUE'); $r.Interior.Pattern = 14; $r.Interior.PatternThemeColor = 5; $r.Interior.ThemeColor = 6; $r.Interior.TintAndShade = 0.8
    } catch { Write-Warning "$($_.InvocationInfo.ScriptLineNumber): $($_.Exception.Message)" }
    try {
        $r = (Rule 'K').Add(2, $none, '=TRUE'); $r.Interior.Pattern = 4000; $g = $r.Interior.Gradient; $g.Degree = 90; $g.ColorStops.Clear()
        $p = $g.ColorStops.Add(0); $p.ThemeColor = 5; $p = $g.ColorStops.Add(1); $p.ThemeColor = 6; $p.TintAndShade = 0.5
    } catch { Write-Warning "$($_.InvocationInfo.ScriptLineNumber): $($_.Exception.Message)" }
    try {
        $r = (Rule 'L').Add(2, $none, '=TRUE'); $r.NumberFormat = '0.00" x"'; $r.Font.ThemeColor = 9
    } catch { Write-Warning "$($_.InvocationInfo.ScriptLineNumber): $($_.Exception.Message)" }
    try {
        $r = (Rule 'M').Add(2, $none, '=TRUE'); $r.Interior.Pattern = -4124
    } catch { Write-Warning "$($_.InvocationInfo.ScriptLineNumber): $($_.Exception.Message)" }
    try {
        $r = (Rule 'N').Add(2, $none, '=TRUE'); $r.Interior.Pattern = -4125; $r.Interior.PatternColor = 255
    } catch { Write-Warning "$($_.InvocationInfo.ScriptLineNumber): $($_.Exception.Message)" }
    # Two rules over one cell: who gives what.
    try {
        $r = (Rule 'O').Add(2, $none, '=TRUE'); $r.Font.ThemeColor = 5; $b = $r.Borders.Item(-4160); $b.LineStyle = 1; $b.ThemeColor = 5
    } catch { Write-Warning "$($_.InvocationInfo.ScriptLineNumber): $($_.Exception.Message)" }
    try {
        $r = (Rule 'O').Add(2, $none, '=TRUE'); $r.Interior.ThemeColor = 6; $r.Font.ThemeColor = 7; $r.NumberFormat = '0.0'; foreach ($side in -4160, -4107) { $b = $r.Borders.Item($side); $b.LineStyle = -4118; $b.ThemeColor = 8 }
    } catch { Write-Warning "$($_.InvocationInfo.ScriptLineNumber): $($_.Exception.Message)" }
    try {
        $r = (Rule 'P').Add(2, $none, '=TRUE'); $r.Interior.Pattern = -4125; $r.Interior.PatternThemeColor = 5
    } catch { Write-Warning "$($_.InvocationInfo.ScriptLineNumber): $($_.Exception.Message)" }
    try {
        $r = (Rule 'P').Add(2, $none, '=TRUE'); $r.Interior.ThemeColor = 6
    } catch { Write-Warning "$($_.InvocationInfo.ScriptLineNumber): $($_.Exception.Message)" }
    try {
        $r = (Rule 'Q').Add(2, $none, '=TRUE'); $r.Interior.ThemeColor = 6; $r.Interior.TintAndShade = 0.5
    } catch { Write-Warning "$($_.InvocationInfo.ScriptLineNumber): $($_.Exception.Message)" }
    try {
        $r = (Rule 'Q').Add(2, $none, '=TRUE'); $r.Interior.Pattern = -4125; $r.Interior.PatternThemeColor = 5
    } catch { Write-Warning "$($_.InvocationInfo.ScriptLineNumber): $($_.Exception.Message)" }
    try {
        $r = (Rule 'R').Add(2, $none, '=TRUE'); $r.Font.Bold = $true; $r.Interior.ThemeColor = 5
    } catch { Write-Warning "$($_.InvocationInfo.ScriptLineNumber): $($_.Exception.Message)" }
    try {
        $r = (Rule 'R').Add(2, $none, '=TRUE'); $r.Font.Italic = $true; $r.Font.Underline = 2; $r.Interior.ThemeColor = 6
    } catch { Write-Warning "$($_.InvocationInfo.ScriptLineNumber): $($_.Exception.Message)" }
    # Formats of the cells themselves below a rule.
    try {
        $cells = $s.Range('S1:S6'); $cells.Interior.ThemeColor = 9; $cells.Interior.Pattern = 9; $cells.Font.ThemeColor = 7; $cells.NumberFormat = '0.000'; $cells.Borders.LineStyle = 1; $cells.Borders.Weight = 4
    } catch { Write-Warning "$($_.InvocationInfo.ScriptLineNumber): $($_.Exception.Message)" }
    try {
        $r = (Rule 'S').Add(1, 5, '=0'); $r.Interior.ThemeColor = 6; $b = $r.Borders.Item(-4160); $b.LineStyle = 1; $b.ThemeColor = 5
        $b = $r.Borders.Item(-4131); $b.LineStyle = -4142
    } catch { Write-Warning "$($_.InvocationInfo.ScriptLineNumber): $($_.Exception.Message)" }
    try {
        $r = (Rule 'T').Add(2, $none, '=TRUE'); $r.Borders.Item(-4160).LineStyle = 1; $r.Borders.Item(-4160).Color = 255
    } catch { Write-Warning "$($_.InvocationInfo.ScriptLineNumber): $($_.Exception.Message)" }
    try {
        $s.Range('U1:U6').Interior.ThemeColor = 10; $r = (Rule 'U').Add(2, $none, '=TRUE'); $r.Interior.Pattern = -4125; $r.Interior.PatternThemeColor = 5
    } catch { Write-Warning "$($_.InvocationInfo.ScriptLineNumber): $($_.Exception.Message)" }
    try {
        $s.Range('V1:V6').Interior.ThemeColor = 10; $r = (Rule 'V').Add(2, $none, '=TRUE'); $r.Interior.Pattern = -4142; $r.Font.Bold = $false
    } catch { Write-Warning "$($_.InvocationInfo.ScriptLineNumber): $($_.Exception.Message)" }
    try {
        $i = $s.Range('W1:W6').Interior; $i.Pattern = 4000; $i.Gradient.Degree = 0; $r = (Rule 'W').Add(2, $none, '=TRUE'); $r.Interior.ThemeColor = 6
    } catch { Write-Warning "$($_.InvocationInfo.ScriptLineNumber): $($_.Exception.Message)" }
    try {
        $r = (Rule 'X').Add(2, $none, '=TRUE'); $r.Borders.Item(-4160).LineStyle = -4142; $r.Interior.ThemeColor = 6; $r = (Rule 'X').Add(2, $none, '=TRUE'); $r.Borders.Item(-4160).LineStyle = 1; $r.Borders.Item(-4107).LineStyle = 1
    } catch { Write-Warning "$($_.InvocationInfo.ScriptLineNumber): $($_.Exception.Message)" }
    try {
        $r = (Rule 'Y').Add(2, $none, '=TRUE'); $r.Interior.Pattern = 4000; $r.Interior.Gradient.Degree = 45; $r = (Rule 'Y').Add(2, $none, '=TRUE'); $r.Interior.ThemeColor = 6; $r.NumberFormat = '0.00'
    } catch { Write-Warning "$($_.InvocationInfo.ScriptLineNumber): $($_.Exception.Message)" }
    try {
        $s.Range('Z1:Z6').Borders.LineStyle = 1; $s.Range('Z1:Z6').Borders.Weight = 4; $s.Range('Z1:Z6').Interior.Pattern = 9; $s.Range('Z1:Z6').Interior.ThemeColor = 9; $r = (Rule 'Z').Add(2, $none, '=TRUE'); $r.Interior.Pattern = -4125; $r.Borders.LineStyle = -4115
    } catch { Write-Warning "$($_.InvocationInfo.ScriptLineNumber): $($_.Exception.Message)" }
    # Excel stops after a rule that a program makes. By hand it does not.
    foreach ($column in 'O', 'P', 'Q', 'R', 'X', 'Y') { foreach ($r in (Rule $column)) { $r.StopIfTrue = $false } }
}
function Hex($color) { if ($null -eq $color -or $color -is [DBNull]) { '-' } else { $n = [int]$color; '{0:X2}{1:X2}{2:X2}' -f ($n -band 255), (($n -shr 8) -band 255), ($n -shr 16) } }
function Show-Looks($s, $columns, $name) {
    foreach ($row in 1..6) { foreach ($column in $columns) {
        $cell = $s.Range("$column$row"); $d = $cell.DisplayFormat; $i = $d.Interior
        $fill = switch ($i.Pattern) {
            -4142 { '-' } 1 { Hex $i.Color }
            4000 { 'gradient ' + $i.Gradient.Degree + ' ' + (@(foreach ($p in $i.Gradient.ColorStops) { "$($p.Position)=$(Hex $p.Color)" }) -join ' ') }
            default { "pattern $($i.Pattern) $(Hex $i.PatternColor) $(Hex $i.Color)" }
        }
        $lines = foreach ($side in -4131, -4160, -4152, -4107) { $b = $d.Borders.Item($side); if ($b.LineStyle -eq -4142) { '-' } else { "$($b.LineStyle)/$($b.Weight)/$(Hex $b.Color)" } }
        $font = "$(Hex $d.Font.Color)$(if ($d.Font.Bold) { ' b' })$(if ($d.Font.Italic) { ' i' })$(if ($d.Font.Underline -ne -4142) { " u$($d.Font.Underline)" })$(if ($d.Font.Strikethrough) { ' s' })"
        "$name`t$column$row`t$fill`t$font`t$($lines -join ' ')`t$($d.NumberFormat)`t$($cell.Text)"
    } }
}
try {
    $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3
    $looks = @("# Excel $($app.Version).$($app.Build): workbook | cell | fill | font | left top right bottom | number format | text")
    $all = [char[]](65..90)
    foreach ($theme in 'office', 'second') {
        $book = $app.Workbooks.Add(); if ($theme -eq 'second') { Set-Theme $book }
        $s = $book.Worksheets.Item(1); $s.Activate(); [void]$s.Range('A1').Select(); Fill-Values $s; Add-Rules $s
        $looks += Show-Looks $s $all "rules-$theme"
        $book.SaveAs((Join-Path $Out "rules-$theme.xlsx"), 51)
        if ($theme -eq 'office') { $first = $book; continue }
        foreach ($kind in 'copied', 'kept') {
            $to = $app.Workbooks.Add(); Set-Theme $to; $z = $to.Worksheets.Item(1)
            [void]$first.Worksheets.Item(1).Range('A1:Z6').Copy()
            [void]$z.Range('A1').PasteSpecial($(if ($kind -eq 'kept') { 13 } else { -4104 })); $app.CutCopyMode = 0
            $looks += Show-Looks $z $all "rules-$kind"
            $to.SaveAs((Join-Path $Out "rules-$kind.xlsx"), 51); $to.Close($false)
        }
    }
    [IO.File]::WriteAllLines((Join-Path $Out 'looks.tsv'), [string[]]$looks)
    "$($looks.Count) looks"
} finally {
    foreach ($book in @($app.Workbooks)) { $book.Close($false) }
    $app.Quit()
    [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($app)
    [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
