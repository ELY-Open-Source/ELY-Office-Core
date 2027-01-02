# What Windows itself answers for its code pages and for narrow and wide letters. Excel is not used.
# Writes windows.tsv: read|write, page, code, character, or narrow|wide, language, character, answer (UTF-16 units in hex).
param([string]$Out)
$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @'
using System; using System.Collections.Generic; using System.Runtime.InteropServices; using System.Text;
public static class Pages {
  [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)] static extern int MultiByteToWideChar(uint page, uint flags, byte[] from, int size, [Out] char[] to, int room);
  [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)] static extern int WideCharToMultiByte(uint page, uint flags, char[] from, int size, [Out] byte[] to, int room, IntPtr standard, out bool used);
  [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)] static extern int LCMapStringEx(string locale, uint flags, string from, int size, [Out] char[] to, int room, IntPtr a, IntPtr b, IntPtr c);
  static string Hex(char[] text, int size) { var s = new StringBuilder(); for (int i = 0; i < size; i++) { if (i > 0) s.Append(' '); s.Append(((int)text[i]).ToString("X4")); } return s.ToString(); }
  public static List<string> All() {
    var lines = new List<string>();
    foreach (uint page in new uint[] { 932, 936, 949, 950, 1252 }) {
      for (int code = 1; code < 65536; code++) {
        if (page == 1252 && code > 255) break;
        var bytes = code < 256 ? new[] { (byte)code } : new[] { (byte)(code >> 8), (byte)code };
        var text = new char[4]; int n = MultiByteToWideChar(page, 8, bytes, bytes.Length, text, 4);
        if (n == 1) lines.Add("read\t" + page + "\t" + code + "\t" + Hex(text, n));
      }
      for (int c = 1; c < 65536; c++) {
        if (c >= 0xD800 && c < 0xE000) continue;
        foreach (uint flags in new uint[] { 0, 0x400 }) {
          var bytes = new byte[4]; bool used; int n = WideCharToMultiByte(page, flags, new[] { (char)c }, 1, bytes, 4, IntPtr.Zero, out used);
          if (n > 0 && !used) lines.Add((flags == 0 ? "near" : "write") + "\t" + page + "\t" + (n == 1 ? bytes[0] : bytes[0] * 256 + bytes[1]) + "\t" + c.ToString("X4"));
        }
      }
    }
    foreach (var text in new[] { "\uFF76\uFF9E", "\uFF8A\uFF9F", "\uFF73\uFF9E", "\uFF9C\uFF9E", "\uFF66\uFF9E", "\uFF71\uFF9E", "\uFF76\uFF9F", "\u30AB\uFF9E", "\uFF76\uFF9E\uFF9E", "A\uFF9E", "\u304B\uFF9E", "\uFF76\u3099", "\u30AB\u3099", "\u30AB\u309B" })
      foreach (uint flags in new uint[] { 0x400000, 0x800000 }) {
        var to = new char[8]; int n = LCMapStringEx("ja-JP", flags, text, text.Length, to, 8, IntPtr.Zero, IntPtr.Zero, IntPtr.Zero);
        lines.Add((flags == 0x400000 ? "narrow" : "wide") + "\tja-JP\t" + Hex(text.ToCharArray(), text.Length) + "\t" + Hex(to, n));
      }
    foreach (var locale in new[] { "ja-JP", "zh-CN", "zh-TW", "ko-KR" })
      for (int c = 1; c < 65536; c++) {
        if (c >= 0xD800 && c < 0xE000) continue;
        var from = new string((char)c, 1);
        foreach (uint flags in new uint[] { 0x400000, 0x800000 }) {
          var to = new char[8]; int n = LCMapStringEx(locale, flags, from, 1, to, 8, IntPtr.Zero, IntPtr.Zero, IntPtr.Zero);
          if (n != 1 || to[0] != (char)c) lines.Add((flags == 0x400000 ? "narrow" : "wide") + "\t" + locale + "\t" + c.ToString("X4") + "\t" + Hex(to, n));
        }
      }
    return lines;
  }
}
'@
[IO.File]::WriteAllLines((Join-Path $Out 'windows.tsv'), [Pages]::All())
