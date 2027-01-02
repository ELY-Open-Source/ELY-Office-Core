# What the command for upper and lower case makes of texts: .\word_case.ps1 -Out crates\eoc-doc\src\letters
# Run it through .tools\office.py word. Columns: language, text with the changed part between { and }, then the result as upper case, lower
# case, capitals for each word, a capital for each sentence, and with every letter turned over. \n is a new paragraph, \v a new line.
param([Parameter(Mandatory)][string]$Out)
$ErrorActionPreference = 'Stop'
$log = [System.Collections.Generic.List[string]]::new()
$word = New-Object -ComObject Word.Application
try {
  $word.Visible = $false; $word.DisplayAlerts = 0; $word.AutomationSecurity = 3
  $log.Add("# Word $($word.Version).$($word.Build), written by bench/office/word_case.ps1")
  $doc = $word.Documents.Add()
  $texts = '{xy ab}', '{XY AB}', '{xY aB}', '12 {+3}', "{don't stop}", "{DON'T STOP}", "{it$([char]0x2019)s o$([char]0x2019)neil}", '{mother-in-law}', '{well_known thing}', '{3rd 4TH x2y}', '{a.b.c www.example.com}', '{one/two (three) [four]}', '{"hello" he said}', "{$([char]0x201C)hello$([char]0x201D) he said}",
    '{hello. world! is it? yes}', '{hello.world}', '{hello... and so on}', '{e.g. this one}', '{mr. smith went}', '{hello: world; next}', '{hello.  two spaces}', '{hello.) then}', '{"hello." then}', '{1. first item}', '{(one) two. (three) four}', '{HELLO WORLD. NEXT ONE}', '{iPhone and McDonald}', '{NASA is here}',
    'x{yz ab}c', 'hello wo{rld ag}ain', '{h}ello', 'h{e}llo', 'one. {two three}', 'one {two. three}', 'one{. two}', '{first\nsecond one\nthird}', '{first\vsecond one}', "{tab`tand tab}", '{ leading space}', '{hello - world}', "{hello $([char]0x2014) world}", '{hello & world + more}', '{a b c}', '{}',
    "{stra$([char]0xDF)e}", "{STRASSE}", "{$([char]0xE9)t$([char]0xE9) no$([char]0xEB)l}", "{$([char]0xC9)T$([char]0xC9)}", "{$([char]0xFB01)ne o$([char]0xFB03)ce}", "{$([char]0x1C6)ep $([char]0x1C4)EP}", "{$([char]0x3BB)$([char]0x3CC)$([char]0x3B3)$([char]0x3BF)$([char]0x3C2)}", "{$([char]0x39B)$([char]0x39F)$([char]0x393)$([char]0x39F)$([char]0x3A3) $([char]0x3A3)$([char]0x391)}",
    "{$([char]0x43F)$([char]0x440)$([char]0x438)$([char]0x432)$([char]0x435)$([char]0x442). $([char]0x43C)$([char]0x438)$([char]0x440)}", "{$([char]0xFF41)$([char]0xFF42) $([char]0xFF23)$([char]0xFF24)}", "{$([char]0x4E2D)$([char]0x6587)abc$([char]0x3002)def ghi}", "{$([char]0x149)a}", "{$([char]0x130)i $([char]0x131)I}", '{i I}', "{$([char]0x24D0)$([char]0x2170)}", "{$([char]0x1F80)}", "{$([char]0xB5)m $([char]0xFF)}",
    '{ABC\ndef}', '{ABC\nDEF}', '{ABC. def}', "{'hello' there}", "{rock 'n' roll}", "{$([char]0x2018)hello$([char]0x2019) there}", 'hello N{AS}A', 'hello {NAS}A', 'NASA {IS here}', '{U.S.A. today}', "{O'NEIL is}", '{A-B c}', '{AB-cd ef}', '{AB_cd ef}', '{one.] two}', '{one.} two}', "{one.$([char]0x2019) two}", "{one.$([char]0x201D) two}", '{one. "two"}', "{one. 'two'}", '{one. -two}', '{one. 2 two}',
    '{one; two: three}', "{one$([char]0x2026) two}", "{one$([char]0xFF0E) two}", "{one$([char]0x3002) two}", '{one.\vtwo}', "{one.`ttwo}", '{one .two}', '{one . two}', '{one.  (two)}', '{one?! two}', '{"one" two}', '{- one}', '{2 one}', '{2one}', "{$([char]0x2022) one}", '{\none}', '{no. 5 is}', '{etc. and}', '{I AM here}', '{xX Xx XX x}', "{re$([char]0xB7)do}", "{a$([char]0xAD)b c}", "{a$([char]0xA0)b}", '{a@b.com}', '{#tag $x %y}', "{e$([char]0x301)t}", "{1st. 2nd}", '{hello World there}', '{Hello World There}', '{Hello World there}', '{hello World There}', '{I met Anna today. She left}', '{I Met Anna Today. She left}', '{we met Anna and McAdam}', '{We Met Anna And mcAdam}', '{Hello World. hello World}', '{Hello}', '{Hello World}', '{A Big House}', '{the iPhone By Apple}',
    '{NASA And ESA}', '{NASA and Anna}', '{Anna NASA}', 'we {met Anna}', 'We {Met Anna}', 'we met {Anna}', 'we met A{nna here}', "{The O'Neil here}", '{the 3Rd Xx}', '{Hello, World}', '{Mother-In-law}', '{Xx x}', '{Xx Xx x}', '{x Xx}', '{Xx XX}', '{xx XX}', '{xx Xx}', "{NASA And}", "{And NASA}", "{NASA And Esa}", "{And NASA ESA}", "{NASA ESA And}", "{And Esa NASA}", "{And NASA Esa}", "{NASA And Esa Ab ESA}", "{And NASA Ab ESA}", "{NASA Ab And ESA}", "{A NASA}", "{NASA A}", "{A Bc}", "{A BC}", "{Bc A}", "{A Bc DE}", "{I NASA Ab}", "{O'Neil}", "{O'Neil Here}", "{O'NEIL Here}", "{DON'T Go}", "{Don'T go}", "{3Rd}", "{3Rd Here}", "{X2Y Here}", "{X2y here}", "{4TH Of}", "{ABc Here}", "{ABc here}", "{AB-Cd}", "{Ab-CD}", "{Ab-CD ef}", "{NASA, And}", "{NASA 2 And}", "{NASA And ESA Is}", "{NASA Is Here. ESA}", "{NASA Is Here Now ESA DLR ABC}"
  function Show([string]$t) { $t.Replace("`r", '\n').Replace("$([char]11)", '\v').Replace("`t", '\t') }
  foreach ($language in 1033, 1031, 1055) {
    foreach ($text in $texts) {
      if ($language -ne 1033 -and $text -notmatch '[iI\u00DF\u0130\u0131]') { continue }
      $start = $text.IndexOf('{'); $plain = $text.Remove($text.LastIndexOf('}'), 1).Remove($start, 1).Replace('\n', "`r").Replace('\v', "$([char]11)")
      $length = $text.Substring(0, $text.LastIndexOf('}')).Replace('\n', "`r").Replace('\v', "$([char]11)").Length - 1 - $start
      $made = foreach ($kind in 1, 0, 2, 4, 5) {
        $doc.Content.Delete() | Out-Null; $doc.Content.Text = $plain; $doc.Content.LanguageID = $language; $doc.Content.NoProofing = 0
        $range = $doc.Range($start, $start + $length); $range.Case = $kind
        $all = $doc.Content.Text; Show $all.Substring(0, $all.Length - 1)
      }
      $log.Add((@($language, (Show $text)) + $made) -join "`t")
    }
  }
  $doc.Close(0)
  [IO.Directory]::CreateDirectory($Out) | Out-Null
  [IO.File]::WriteAllText((Join-Path $Out 'case.tsv'), ($log -join "`n") + "`n")
} finally {
  foreach ($open in @($word.Documents)) { $open.Close(0) }
  $word.Quit(0); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($word); [GC]::Collect(); [GC]::WaitForPendingFinalizers()
}
