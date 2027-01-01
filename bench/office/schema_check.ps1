# Checks the main WordprocessingML and chart parts of every DOCX in a folder against the ECMA-376 Part 4 transitional schemas.
# schema_check.ps1 -Xsd <folder with wml.xsd ...> -Files <folder>. Findings that schema_inputs.tsv names come from test inputs.
# Strict namespaces are mapped to transitional ones, and extensions and Choice branches are left out.
param([Parameter(Mandatory)][string]$Xsd, [Parameter(Mandatory)][string]$Files)
$ErrorActionPreference = 'Stop'
Add-Type -IgnoreWarnings @'
using System; using System.Collections.Generic; using System.IO; using System.IO.Compression; using System.Linq;
using System.Text.RegularExpressions; using System.Xml; using System.Xml.Linq; using System.Xml.Schema;
public static class SchemaCheck {
    static readonly XNamespace Mc = "http://schemas.openxmlformats.org/markup-compatibility/2006";
    static readonly string[] Known = { "http://schemas.openxmlformats.org/", "urn:schemas-microsoft-com:", "http://www.w3.org/" };
    const string Xml = "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema' targetNamespace='http://www.w3.org/XML/1998/namespace'>"
        + "<xs:attribute name='space' type='xs:string'/><xs:attribute name='lang' type='xs:string'/></xs:schema>";

    static bool Listed(XNamespace name) {
        return name == XNamespace.None || name != Mc && Known.Any(k => name.NamespaceName.StartsWith(k));
    }

    static void Strip(XElement node) {
        foreach (var a in node.Attributes().Where(a => !a.IsNamespaceDeclaration && !Listed(a.Name.Namespace)).ToList()) a.Remove();
        foreach (var child in node.Elements().ToList()) {
            if (child.Name == Mc + "AlternateContent") {
                var fallback = child.Element(Mc + "Fallback");
                var kept = fallback == null ? new List<XElement>() : fallback.Elements().ToList();
                kept.ForEach(Strip);
                child.ReplaceWith(kept);
            } else if (Listed(child.Name.Namespace)) Strip(child);
            else child.Remove();
        }
    }

    public static List<string[]> Run(string xsd, string folder) {
        var set = new XmlSchemaSet { XmlResolver = new XmlUrlResolver() };
        set.ValidationEventHandler += (s, e) => { if (e.Severity == XmlSeverityType.Error) throw e.Exception; };
        set.Add("http://www.w3.org/XML/1998/namespace", XmlReader.Create(new StringReader(Xml)));
        foreach (var name in new[] { "wml", "dml-main", "dml-picture", "dml-chart", "dml-wordprocessingDrawing", "shared-math" })
            set.Add(null, Path.Combine(xsd, name + ".xsd"));
        set.Compile();
        var found = new List<string[]>();
        foreach (var path in Directory.GetFiles(folder, "*.docx").OrderBy(p => p)) {
            using var zip = ZipFile.OpenRead(path);
            foreach (var entry in zip.Entries.Where(e => e.FullName.EndsWith(".xml"))) {
                string text;
                using (var reader = new StreamReader(entry.Open())) text = reader.ReadToEnd();
                text = text.Replace("http://purl.oclc.org/ooxml/officeDocument/", "http://schemas.openxmlformats.org/officeDocument/2006/");
                text = Regex.Replace(text, "http://purl\\.oclc\\.org/ooxml/(wordprocessingml|drawingml)/", "http://schemas.openxmlformats.org/$1/2006/");
                XElement root;
                try { root = XElement.Parse(text, LoadOptions.PreserveWhitespace); }
                catch (XmlException e) { found.Add(new[] { Path.GetFileName(path), entry.FullName, "", e.Message }); continue; }
                var space = root.Name.NamespaceName;
                if (!space.EndsWith("wordprocessingml/2006/main") && !space.EndsWith("drawingml/2006/chart")) continue;
                Strip(root);
                new XDocument(root).Validate(set, (s, e) => {
                    var at = s as XElement ?? (s as XObject)?.Parent;
                    var place = at == null ? "" : (at.Parent?.Name.LocalName ?? "") + "/" + at.Name.LocalName;
                    found.Add(new[] { Path.GetFileName(path), entry.FullName, place, e.Message.Replace("\n", " ") });
                });
            }
        }
        return found;
    }
}
'@
$inputs = @{}
Import-Csv -LiteralPath (Join-Path $PSScriptRoot 'schema_inputs.tsv') -Delimiter "`t" | ForEach-Object { $inputs["$($_.test)|$($_.place)"] = $true }
$known = 0
$new = 0
foreach ($row in [SchemaCheck]::Run((Resolve-Path $Xsd), (Resolve-Path $Files))) {
    $test = $row[0] -replace '^\d+-|-\d+\.docx$'
    if ($inputs["$test|$($row[2])"]) { $known++ } else { $new++; $row -join "`t" }
}
"$new findings, $known more from named test inputs"
exit [int]($new -gt 0)
