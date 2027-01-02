# Ask Excel what moved, pasted, filled and inserted cells become, and write the answers back.
# Run through .tools/office.py. Each file of crates/eoc-table/tests/excel holds its own questions in the first columns.
param([string]$Data = (Join-Path $PSScriptRoot '../../crates/eoc-table/tests/excel'), [string[]]$Only = @('moves', 'transposed', 'merged', 'inserted', 'rules', 'splits', 'fills', 'lists', 'lines', 'columns', 'allowed', 'shifted'))
$ErrorActionPreference = 'Stop'
$none = [Type]::Missing
$app = New-Object -ComObject Excel.Application

function New-Book {
    $book = $app.Workbooks.Add()
    $s = $book.Worksheets.Item(1); $s.Name = 'S'
    $o = $book.Worksheets.Add($none, $s); $o.Name = 'O'
    $z = $book.Worksheets.Add($none, $o); $z.Name = 'Z'
    $book, $s, $o, $z
}
function Find-Range($s, $o, [string]$name) {
    # The comma keeps PowerShell from taking the range apart into cells.
    if ($name.StartsWith('O!')) { , $o.Range($name.Substring(2)) } else { , $s.Range($name) }
}
function Show-Cells($sheet, $name, [switch]$Merges) {
    $rows = foreach ($row in $sheet.Range($name).Rows) {
        $cells = foreach ($cell in $row.Cells) {
            $text = [string]$cell.Formula
            if ($Merges -and $cell.MergeCells) { $text += "{$($cell.MergeArea.Address($false, $false))}" }
            $text
        }
        $cells -join ','
    }
    $rows -join ' / '
}
# Writes each line of a file again: its questions and what the block says to them.
function Update-Answers($file, [int]$questions, [scriptblock]$ask) {
    if ($file -notin $Only) { return }
    $path = Join-Path $Data "$file.tsv"
    $lines = foreach ($line in [IO.File]::ReadAllLines($path)) {
        if ($line.StartsWith('#')) { $line; continue }
        $fields = $line.Split("`t")
        $asked = $fields[0..($questions - 1)]
        ($asked + @(& $ask @asked)) -join "`t"
        $app.CutCopyMode = 0
        foreach ($book in @($app.Workbooks)) { $book.Close($false) }
    }
    [IO.File]::WriteAllText($path, ($lines -join "`n") + "`n")
    "$file $(@($lines).Count)"
}

function Get-Moved($from, $to) {
    $book, $s, $o, $z = New-Book
    $z.Range('A1').Formula = '=SUM(S!J10:N15)'
    [void](Find-Range $s $o $from).Cut((Find-Range $s $o $to))
    $text = $z.Range('A1').Formula -replace '^=SUM\(|\)$', ''
    if ($text.StartsWith('S!')) { $text.Substring(2) } else { $text }
}
function Get-Transposed($cell, $formula, $to) {
    $book, $s, $o, $z = New-Book
    [void]$book.Names.Add('Nm', '=S!$A$1')
    $s.Range($cell).Formula2 = $formula
    [void]$s.Range($cell).Copy()
    [void]$s.Range($to).PasteSpecial(-4104, -4142, $false, $true)
    $s.Range($to).Formula2
}
function Get-Merged($from, $to) {
    $book, $s, $o, $z = New-Book
    foreach ($sheet in $s, $o) {
        $sheet.Range('B2').Value2 = 'old'; [void]$sheet.Range('B2:C3').Merge()
        $sheet.Range('E1').Formula = '=B2&"x"'; $sheet.Range('E2').Formula = '=COUNTA(B2:C3)'
    }
    for ($r = 1; $r -le 3; $r++) { for ($c = 1; $c -le 3; $c++) { $s.Cells.Item($r, 7 + $c).Value2 = "n$r$c" } }
    $s.Range('H5').Value2 = 'big'; [void]$s.Range('H5:I6').Merge()
    try { [void](Find-Range $s $o $from).Cut((Find-Range $s $o $to)) } catch { return 'refused', '', '' }
    (Show-Cells $s 'A1:E5' -Merges), (Show-Cells $s 'H1:J7' -Merges), $(if ($to.StartsWith('O!')) { Show-Cells $o 'A1:E5' -Merges } else { '' })
}
function Get-Inserted($from, $before, $way) {
    $book, $s, $o, $z = New-Book
    for ($r = 1; $r -le 12; $r++) { for ($c = 1; $c -le 12; $c++) {
        $s.Cells.Item($r, $c).Value2 = "$r.$c"
        if ($r -lt 6 -and $c -lt 6) { $o.Cells.Item($r, $c).Value2 = "o$r.$c" }
        if ($r -le $c) {
            $z.Cells.Item($r, $c).Formula = "=COUNTA(S!B${r}:B${c})"
            $z.Cells.Item($r + 20, $c).Formula = "=COUNTA(S!$([char](64 + $r))4:$([char](64 + $c))4)"
        }
    } }
    [void]$book.Names.Add('Whole', '=S!$B$4:$C$5')
    $s.Activate()
    [void](Find-Range $s $o $from).Cut()
    try { [void](Find-Range $s $o $before).Insert($(if ($way -in 'right', 'columns') { -4161 } else { -4121 })) }
    catch { return 'refused', '', '', '', '' }
    $read = foreach ($down in 0, 20) {
        $lines = foreach ($r in 1..12) {
            ($r..12 | ForEach-Object { $z.Cells.Item($r + $down, $_).Formula -replace '^=COUNTA\((S!)?|\)$', '' }) -join ','
        }
        $lines -join ' '
    }
    (Show-Cells $s 'A1:I14'), (Show-Cells $o 'A1:H8'), $read[0], $read[1], $book.Names.Item('Whole').RefersTo
}

function Add-Rule($sheet, $name, $kind, $formula) {
    $rule = if ($kind -eq 2) { $sheet.Range($name).FormatConditions.Add(2, $none, $formula) } else { $sheet.Range($name).FormatConditions.Add(1, 5, $formula) }
    $rule.Interior.Color = 255
}
function Show-Rules($sheet) {
    $rules = foreach ($rule in $sheet.Cells.FormatConditions) {
        $what = if ($rule.Type -le 2) { $rule.Formula1 } else { "type$($rule.Type)" }
        "$($rule.Priority) $($rule.AppliesTo.Address($false, $false)) $what"
    }
    $limits = '-'
    try {
        $runs = [ordered]@{}
        foreach ($cell in $sheet.Cells.SpecialCells(-4174).Cells) {
            $key = "$($cell.Column)/$($cell.Validation.Formula1)"
            if ($runs.Contains($key)) { $runs[$key] = $app.Union($runs[$key], $cell) } else { $runs[$key] = $cell }
        }
        $limits = @(foreach ($key in $runs.Keys) { "$($runs[$key].Address($false, $false)) $($key.Split('/')[1])" }) -join '; '
    } catch [Runtime.InteropServices.COMException] { }
    ($rules -join '; '), $limits
}
function Get-Rules($kind, $steps) {
    $book, $s, $o, $z = New-Book
    $s.Range('B2:B20').Formula = '=ROW()'; $s.Range('F2:F20').Formula = '=2*ROW()'; $s.Range('H2:J6').Formula = '=ROW()*COLUMN()'
    $o.Activate(); [void]$o.Range('D10').Select()
    Add-Rule $o 'D10:D12' 1 '=7'
    $s.Activate(); [void]$s.Range('B2').Select()
    Add-Rule $s 'F2:F13' 1 '=20'; Add-Rule $s 'B2:B6' 2 '=B2>$B$1'
    [void]$s.Range('C2:C6').Validation.Add(1, 1, 1, '1', '9')
    $types = @{
        top = { $rule = $args[0].AddTop10(); $rule.Rank = 2; $rule.Interior.Color = 255 }
        bar = { [void]$args[0].AddDatabar() }
        icon = { [void]$args[0].AddIconSetCondition() }
        scale = { [void]$args[0].AddColorScale(2) }
        unique = { $rule = $args[0].AddUniqueValues(); $rule.DupeUnique = 1; $rule.Interior.Color = 255 }
        average = { $rule = $args[0].AddAboveAverage(); $rule.Interior.Color = 255 }
        text = { $rule = $args[0].Add(9, $none, $none, $none, 'a', 2); $rule.Interior.Color = 255 }
        blank = { $rule = $args[0].Add(10); $rule.Interior.Color = 255 }
    }
    $places = switch ($kind) {
        'P' { 'H top', 'I bar', 'J icon' }
        'K' { 'M scale', 'N unique', 'O average', 'P text', 'Q blank', 'H top', 'I bar', 'J icon' }
    }
    foreach ($place in $places) {
        $column, $type = $place.Split(' ')
        & $types[$type] $s.Range("${column}2:${column}6").FormatConditions
    }
    if ($kind -in 'W', 'K') { Add-Rule $s 'K2:L6' 1 '=9' }
    if ($kind -eq 'W') { [void]$s.Range('E2:E6').Validation.Add(1, 1, 1, '11', '19') }
    if ($steps -ne 'start') {
        foreach ($step in $steps -split ' \+ ') {
            $how, $from, $to = $step.Split(' ')
            $source = Find-Range $s $o $from; $target = Find-Range $s $o $to
            if ($how -eq 'fill') { [void]$source.AutoFill($target, 0) }
            elseif ($how -eq 'move') { [void]$source.Cut($target) }
            else {
                [void]$source.Copy()
                $paste = @{ all = -4104; transposed = -4104; formats = -4122; skipping = -4122; values = -4163; formulas = -4123; number = 11 }[$how]
                [void]$target.PasteSpecial($paste, -4142, $how -eq 'skipping', $how -eq 'transposed')
            }
            $app.CutCopyMode = 0
        }
    }
    (Show-Rules $s) + (Show-Rules $o)
}

# A rule is read from its first cell, and a validation from each cell.
function Show-Read($sheet) {
    $sheet.Activate()
    $formats = foreach ($rule in $sheet.Cells.FormatConditions) {
        [void]$rule.AppliesTo.Cells.Item(1, 1).Select()
        "$($rule.Priority) $($rule.AppliesTo.Address($false, $false)) $($rule.Formula1)"
    }
    $limits = @()
    try { $cells = $sheet.Cells.SpecialCells(-4174).Cells } catch [Runtime.InteropServices.COMException] { $cells = @() }
    $limits = foreach ($cell in $cells) { [void]$cell.Select(); "$($cell.Address($false, $false)) $($cell.Validation.Formula1)" }
    ($formats -join '; '), ($limits -join '; ')
}
function Get-Splits($formula, $how, $from, $to) {
    $book, $s, $o, $z = New-Book
    [void]$book.Names.Add('Nm', '=S!$A$1')
    $s.Activate(); [void]$s.Range('B2').Select()
    Add-Rule $s 'E2:E6' 1 '=1'; Add-Rule $s 'B2:B6' 2 $formula; Add-Rule $s 'F2:F6' 1 '=3'
    Add-Rule $s 'G2:G6' 2 '=$A$4>7'; Add-Rule $s 'G2:G6' 1 '=4'
    [void]$s.Range('B2:B6').Validation.Add(7, 1, 1, $formula)
    [void]$s.Range('A1').Select()
    $source = $s.Range($from)
    switch ($how) {
        'move' { [void]$source.Cut((Find-Range $s $o $to)) }
        'copy' { [void]$source.Copy((Find-Range $s $o $to)) }
        'insert' { [void]$source.Insert() }
        'delete' { [void]$source.Delete() }
        'inscut' { [void]$source.Cut(); [void]$s.Range($to).Insert() }
    }
    $app.CutCopyMode = 0
    (Show-Read $s) + (Show-Read $o)
}
function Get-Fills($from, $to) {
    $book, $s, $o, $z = New-Book
    $number = 0; $s.Activate()
    foreach ($cell in $s.Range($from).Cells) {
        $number++; $cell.Value2 = "x$number"; [void]$cell.Select()
        Add-Rule $s $cell.Address($false, $false) 1 "=$number"
        [void]$cell.Validation.Add(1, 1, 1, "$number", '9')
    }
    $target = $s.Range($to)
    [void]$s.Range($from).AutoFill($target, 1)
    $shown = foreach ($cell in $target.Cells) { "$($cell.Value2) $($cell.Validation.Formula1)" }
    ($shown -join '; '), (Show-Read $s)[0]
}

function Get-Lines($formula, $how, $rows) {
    $book, $s, $o, $z = New-Book
    $s.Activate(); [void]$s.Range('B4').Select()
    Add-Rule $s 'E4:E12' 1 '=1'; Add-Rule $s 'B4:B12' 2 $formula
    [void]$s.Range('B4:B12').Validation.Add(7, 1, 1, $formula)
    if ($how -eq 'insert') { [void]$s.Range($rows).Insert() } else { [void]$s.Range($rows).Delete() }
    Show-Read $s
}
function Get-Lists($kind, $from, $before, $way) {
    $book, $s, $o, $z = New-Book
    for ($r = 1; $r -le 14; $r++) { foreach ($c in 2..7) { $s.Cells.Item($r, $c).Value2 = 100 * $c + $r } }
    $s.Range('B3').Value2 = 'One'; $s.Range('C3').Value2 = 'Two'; $s.Range('D3').Value2 = 'Sum'
    $list = $s.ListObjects.Add(1, $s.Range($(if ($kind -eq 'totals') { 'B3:D9' } else { 'B3:D10' })), $none, 1); $list.Name = 'List'
    $s.Range('D4').Formula = '=[@One]+[@Two]'; [void]$s.Range('D4').AutoFill($s.Range('D4:D9'), 1)
    if ($kind -eq 'totals') { $s.Range('B10:D10').ClearContents() | Out-Null; $list.ShowTotals = $true } else { [void]$s.Range('D9').AutoFill($s.Range('D9:D10'), 1) }
    if ($kind -eq 'tfilter') { [void]$list.Range.AutoFilter(1, '<>206') }
    $s.Activate()
    [void]$s.Range($from).Cut()
    try { [void]$s.Range($before).Insert(-4121) } catch { return 'refused', '', '' }
    $b = foreach ($r in 1..14) { "$($s.Cells.Item($r, 2).Formula)$(if ($s.Rows.Item($r).Hidden) { 'h' })" }
    $d = foreach ($r in 1..14) { $s.Cells.Item($r, 4).Formula }
    ($b -join ','), ($d -join ';'), $list.Range.Address($false, $false)
}

function Invoke-Step($s, $step) {
    $how, $place, $rest = $step.Split(' ', 3)
    switch ($how) {
        'put' { $app.AutoCorrect.AutoFillFormulasInLists = $false; $s.Range($place).Formula2 = $rest; $app.AutoCorrect.AutoFillFormulasInLists = $true }
        '=' { $s.Range($place).Formula2 = $rest }
        'each' {
            $texts = $rest.Split(','); $grid = [object[,]]::new($texts.Count, 1)
            foreach ($i in 0..($texts.Count - 1)) { $grid[$i, 0] = $texts[$i] }
            [void][__ComObject].InvokeMember('Formula2', 'SetProperty', $null, $s.Range($place), @(, $grid))
        }
        'clear' { [void]$s.Range($place).ClearContents() }
        'hide' { $s.Rows.Item([int]$place).Hidden = $true }
        'short' { [void]$s.Range('D5:D9').ClearContents(); $s.ListObjects.Item('List').Resize($s.Range('A3:D4')) }
        'total' { $s.ListObjects.Item('List').ShowTotals = $true }
        'list' { $s.Range('F3').Value2 = 'F'; $s.Range('G3').Value2 = 'G'; $s.Range('H3').Value2 = 'H' }
        'made' { $made = $s.ListObjects.Add(1, $s.Range('F3:H9'), $none, 1); $made.Name = 'Made' }
        'free' { $s.Range($place).Locked = $false; $s.Protect() }
        'fill' { $target = $s.Range($rest); [void]$s.Range($place).AutoFill($target, 1) }
        'move' { [void]$s.Range($place).Cut($s.Range($rest)) }
        'replace' { $old, $new = $rest.Split(' '); [void]$s.Range($place).Replace($old, $new, 2) }
        default {
            [void]$s.Range($place).Copy()
            [void]$s.Range($rest).PasteSpecial($(if ($how -eq 'formulas') { -4123 } else { -4104 }), -4142, $how -eq 'skip')
        }
    }
    $app.CutCopyMode = 0
}
function Get-Columns($before, $action) {
    $book, $s, $o, $z = New-Book
    foreach ($c in 1..4) { $s.Cells.Item(3, $c).Value2 = [string][char](64 + $c) }
    foreach ($r in 4..9) { foreach ($c in 1..3) { $s.Cells.Item($r, $c).Value2 = 10 * $r + $c } }
    $list = $s.ListObjects.Add(1, $s.Range('A3:D9'), $none, 1); $list.Name = 'List'
    if ($before -ne '-') { foreach ($step in $before -split ' \| ') { Invoke-Step $s $step } }
    try { Invoke-Step $s $action } catch { return 'refused', '' }
    $column = if ($before.StartsWith('list')) { 'H' } else { 'D' }
    $cells = foreach ($cell in $s.Range("${column}4:${column}11").Cells) { $cell.Formula2 }
    $file = Join-Path ([IO.Path]::GetTempPath()) "eoc-columns-$PID.xlsx"
    $book.SaveAs($file, 51); $book.Close($false)
    $zip = [IO.Compression.ZipFile]::OpenRead($file)
    $name = if ($column -eq 'H') { 'Made' } else { 'List' }
    $formula = foreach ($entry in $zip.Entries) {
        if ($entry.FullName -notlike 'xl/tables/*') { continue }
        $reader = [IO.StreamReader]::new($entry.Open()); $xml = [xml]$reader.ReadToEnd(); $reader.Close()
        if ($xml.table.name -eq $name) { $node = @($xml.table.tableColumns.tableColumn)[-1].calculatedColumnFormula; if ($node -is [Xml.XmlElement]) { $node.InnerText } else { $node } }
    }
    $zip.Dispose(); [IO.File]::Delete($file)
    ($cells -join ';'), [string]$formula
}

function Get-Shifted($from, $before, $way) {
    $book, $s, $o, $z = New-Book
    $names = @(foreach ($r in 3..8) { foreach ($b in $r..8) { foreach ($c in 1..8) { foreach ($d in $c..8) { "$([char](64 + $c))${r}:$([char](64 + $d))$b" } } } })
    $texts = [object[,]]::new($names.Count, 1)
    foreach ($i in 0..($names.Count - 1)) { $texts[$i, 0] = "=COUNTA(S!$($names[$i]))" }
    $read = $z.Range("A1:A$($names.Count)")
    [void][__ComObject].InvokeMember('Formula', 'SetProperty', $null, $read, @(, $texts))
    $s.Range('A1:L14').Value2 = 1
    $s.Activate(); [void]$s.Range($from).Cut()
    try { [void](Find-Range $s $o $before).Insert($(if ($way -eq 'right') { -4161 } else { -4121 })) } catch { return 'refused' }
    $after = $read.Formula
    $changed = foreach ($i in 0..($names.Count - 1)) {
        $now = $after[($i + 1), 1] -replace '^=COUNTA\((S!)?|\)$', ''
        if ($now -ne $names[$i]) { "$($names[$i])>$now" }
    }
    $changed -join ' '
}
function Get-Allowed($kind, $formula) {
    $book, $s, $o, $z = New-Book
    $s.Name = 'Sheet1'; $o.Name = 'Sheet2'; $s.Activate(); [void]$s.Range('D2').Select()
    $s.Range('A1').Value2 = 'Qty'; $s.Range('B1').Value2 = 'Amount'
    foreach ($r in 2..6) { $s.Cells.Item($r, 1).Value2 = $r; $s.Cells.Item($r, 2).Value2 = 10 * $r }
    $list = $s.ListObjects.Add(1, $s.Range('A1:B6'), $none, 1); $list.Name = 'Sales'
    [void]$book.Names.Add('Werte', '=Sheet1!$B$2:$B$6')
    $rules = $s.Range('D2:D6').FormatConditions
    try {
        switch ($kind) {
            'rule' { [void]$rules.Add(2, $none, $formula) }
            'cell' { [void]$rules.Add(1, 5, $formula) }
            'custom' { [void]$s.Range('D2:D6').Validation.Add(7, 1, 1, $formula) }
            'list' { [void]$s.Range('D2:D6').Validation.Add(3, 1, 1, $formula) }
            'bar' { $rules.AddDatabar().MaxPoint.Modify(4, $formula) }
            'scale' { $stop = $rules.AddColorScale(2).ColorScaleCriteria.Item(2); $stop.Type = 4; $stop.Value = $formula }
        }
        'yes'
    } catch { 'no' }
}

try {
    $app.Visible = $false; $app.DisplayAlerts = $false; $app.AutomationSecurity = 3
    "Excel $($app.Version).$($app.Build)"
    Update-Answers 'moves' 2 { Get-Moved @args }
    Update-Answers 'transposed' 3 { Get-Transposed @args }
    Update-Answers 'merged' 2 { Get-Merged @args }
    Update-Answers 'inserted' 3 { Get-Inserted @args }
    Update-Answers 'rules' 2 { Get-Rules @args }
    Update-Answers 'splits' 4 { Get-Splits @args }
    Update-Answers 'fills' 2 { Get-Fills @args }
    Update-Answers 'lists' 4 { Get-Lists @args }
    Update-Answers 'lines' 3 { Get-Lines @args }
    Update-Answers 'columns' 2 { Get-Columns @args }
    Update-Answers 'allowed' 2 { Get-Allowed @args }
    Update-Answers 'shifted' 3 { Get-Shifted @args }
} finally {
    foreach ($book in @($app.Workbooks)) { $book.Close($false) }
    $app.Quit()
    [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($app)
    [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
