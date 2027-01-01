using System;
using System.Collections.Generic;
using System.IO;
using System.IO.Compression;
using System.Linq;
using System.Text;
using System.Xml;

namespace Eoc.Timing
{
    /// The body of a package as the generator counted it: a picture follows its paragraph as one more object.
    sealed class Body
    {
        const string Main = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
        /// Null for tables and pictures.
        public readonly List<string> Objects = new();
        /// All text in order, with deleted text apart from the rest.
        public readonly StringBuilder Text = new(), Deleted = new();

        public Body(string path)
        {
            using var package = ZipFile.OpenRead(path);
            using var reader = XmlReader.Create(package.GetEntry("word/document.xml").Open());
            StringBuilder paragraph = null, inside = null;
            int table = 0;
            bool picture = false;
            while (reader.Read())
            {
                if (reader.NodeType is (XmlNodeType.Text or XmlNodeType.Whitespace or XmlNodeType.SignificantWhitespace) && inside != null)
                {
                    inside.Append(reader.Value);
                    if (inside == Text) paragraph?.Append(reader.Value);
                }
                if (reader.NamespaceURI != Main || reader.NodeType is not (XmlNodeType.Element or XmlNodeType.EndElement)) continue;
                bool open = reader.NodeType == XmlNodeType.Element, closed = !open || reader.IsEmptyElement;
                switch (reader.LocalName)
                {
                    case "tbl":
                        if (open && table++ == 0) Objects.Add(null);
                        if (closed) table--;
                        break;
                    case "p" when table == 0:
                        if (open) { paragraph = new StringBuilder(); picture = false; }
                        if (!closed) break;
                        Objects.Add(paragraph.ToString());
                        if (picture) Objects.Add(null);
                        paragraph = null;
                        break;
                    case "drawing" when open: picture = true; break;
                    case "t": inside = closed ? null : Text; break;
                    case "delText": inside = closed ? null : Deleted; break;
                }
            }
        }
    }

    public sealed class Word : Application
    {
        public override string Image => "WINWORD";
        protected override string Id => "Word.Application";
        protected override string Files => "Documents";

        Body body;
        /// Character positions of the target paragraph and the caret.
        int start, caret;
        string before;

        protected override void Configure()
        {
            Com.Set(app, "DisplayAlerts", 0);
            Com.Set(app, "Visible", true);
            Com.Set(app, "ScreenUpdating", screen);
        }

        public override void Warm()
        {
            document = Com.Call(Com.Get(app, "Documents"), "Add");
            Close();
        }

        protected override void Open(string path) =>
            document = Com.Call(Com.Get(app, "Documents"), "Open", path, false, false, false, "", "", false, "", "", 0, Com.Skip, true, false,
                Com.Skip, true);

        protected override void Close()
        {
            Com.Call(document, "Close", 0);
            document = null;
        }

        object Range(int from, int to) => Com.Call(document, "Range", from, to);
        object Selection => Com.Get(app, "Selection");
        /// Physical page of the end of a range. Word lays the document out up to there to answer.
        static int Page(object range) => Com.Int(range, "Information", 3);
        int Pages() => Convert.ToInt32(Com.Call(document, "ComputeStatistics", 2));

        void Paint() { if (screen) Com.Call(app, "ScreenRefresh"); }

        object Find(string text)
        {
            var range = Com.Get(document, "Content");
            var find = Com.Get(range, "Find");
            Com.Call(find, "ClearFormatting");
            return Found(find, text) ? range : null;
        }

        static bool Found(object find, string text) => (bool)Com.Call(find, "Execute", text, true, false, false, false, false, true, 0);

        void Locate(Job job)
        {
            int index = job.Number("paragraph");
            string text = body == null ? "" : body.Objects[index] ?? throw new Refused("target:paragraph");
            int bytes = job.Number("byte");
            before = Encoding.UTF8.GetString(Encoding.UTF8.GetBytes(text), 0, bytes);
            start = 0;
            if (index > 0)
            {
                int length = Math.Min(40, text.Length);
                while (body.Objects.Count(o => o != null && o.Contains(text[..length])) > 1 && length < Math.Min(200, text.Length)) length++;
                start = Com.Int(Find(text[..length]) ?? throw new Refused("target:paragraph"), "Start");
            }
            caret = start + before.Length;
        }

        void Type(Job job)
        {
            var text = job.Text("text");
            var at = Selection;
            if (Com.Int(at, "Start") != caret) Com.Call(at, "SetRange", caret, caret);
            Com.Call(at, "TypeText", text);
            caret += text.Length;
            before += text;
        }

        void View()
        {
            Paint();
            Facts["page"] = Page(Range(caret, caret));
        }

        void All()
        {
            Com.Call(document, "Repaginate");
            Facts["pages"] = Pages();
            View();
        }

        void First(Job job)
        {
            Type(job);
            View();
        }

        /// Leaves every page stale and the content as it was.
        void Stale()
        {
            Com.Set(app, "ScreenUpdating", false);
            foreach (var section in Sections())
            {
                var page = Com.Get(section, "PageSetup");
                var left = Convert.ToSingle(Com.Get(page, "LeftMargin"));
                Com.Set(page, "LeftMargin", left + 20);
                Com.Set(page, "LeftMargin", left);
            }
            Com.Set(app, "ScreenUpdating", screen);
        }

        IEnumerable<object> Sections()
        {
            var all = Com.Get(document, "Sections");
            for (int i = 1, count = Com.Int(all, "Count"); i <= count; i++) yield return Com.Call(all, "Item", i);
        }

        public override void Prepare(Job job)
        {
            body = job.Input == null ? null : new Body(job.Input);
            if (job.Opens)
            {
                // Only the first paragraph has a position that is known without searching the open document.
                if (job.Operation == "open" && job.Number("paragraph") > 0) throw new Refused("target:paragraph");
                before = "";
                start = caret = 0;
                return;
            }
            Open(job.Input);
            Com.Call(document, "Repaginate");
            Pages();
            switch (job.Operation)
            {
                case "type" or "local_reflow" or "edit_reflow" or "paste" or "select":
                    Locate(job);
                    // The target is already in view when someone types, so the jump to it is not part of the input.
                    Com.Call(Selection, "SetRange", caret, caret);
                    Paint();
                    break;
                case "save" or "save_as" or "undo" or "redo" or "reopen":
                    Locate(job);
                    Type(job);
                    if (job.Operation == "redo") Com.Call(document, "Undo", 1);
                    if (job.Operation == "reopen")
                    {
                        Com.Call(document, "SaveAs2", job.Named(".docx"), 16, Com.Skip, Com.Skip, false);
                        Close();
                        start = caret = 0;
                        before = "";
                    }
                    else View();
                    break;
                case "command_reflow": Stale(); break;
            }
        }

        public override void Run(Job job)
        {
            switch (job.Operation)
            {
                case "new":
                    document = Com.Call(Com.Get(app, "Documents"), "Add");
                    First(job);
                    break;
                case "open":
                    Open(job.Input);
                    First(job);
                    break;
                case "reopen":
                    Open(job.Named(".docx"));
                    First(job);
                    break;
                case "fully_available":
                    Open(job.Input);
                    Com.Call(document, "Repaginate");
                    Facts["pages"] = Pages();
                    int end = Com.Int(Com.Get(document, "Content"), "End") - 1;
                    Com.Call(Selection, "SetRange", end, end);
                    Paint();
                    Facts["page"] = Page(Range(end, end));
                    Facts["matches"] = Matches(job.Text("search"));
                    break;
                case "type" or "local_reflow": First(job); break;
                case "edit_reflow":
                    Type(job);
                    All();
                    break;
                case "paste":
                    Com.Call(Range(caret, caret), "InsertAfter", job.Text("text"));
                    caret += job.Text("text").Length;
                    before += job.Text("text");
                    View();
                    break;
                case "select":
                    var picked = Encoding.UTF8.GetString(Encoding.UTF8.GetBytes(body.Objects[job.Number("paragraph")]), job.Number("byte"), job.Number("length"));
                    Com.Call(Selection, "SetRange", caret, caret + picked.Length);
                    Facts["selected"] = Encoding.UTF8.GetByteCount((string)Com.Get(Selection, "Text"));
                    View();
                    break;
                case "undo" or "redo":
                    Com.Call(document, job.Operation == "undo" ? "Undo" : "Redo", 1);
                    View();
                    break;
                case "command_reflow": All(); break;
                case "replace_all":
                    var content = Com.Get(document, "Content");
                    var finder = Com.Get(content, "Find");
                    Com.Call(finder, "ClearFormatting");
                    Com.Call(Com.Get(finder, "Replacement"), "ClearFormatting");
                    Need((bool)Com.Call(finder, "Execute", job.Text("search"), true, false, false, false, false, true, 0, false, job.Text("text"), 2), "no_match");
                    All();
                    break;
                case "page_numbers" or "rebuild_contents":
                    var contents = Com.Call(Com.Get(document, "TablesOfContents"), "Item", 1);
                    Com.Call(contents, job.Operation == "page_numbers" ? "UpdatePageNumbers" : "Update");
                    All();
                    break;
                case "save": Com.Call(document, "Save"); break;
                case "save_as": Com.Call(document, "SaveAs2", job.Named(".docx"), 16, Com.Skip, Com.Skip, false); break;
                case "export_pdf": Com.Call(document, "ExportAsFixedFormat", job.Named(".pdf"), 17); break;
                case "close": Close(); break;
                default: throw new Refused("operation");
            }
        }

        int Matches(string text)
        {
            var range = Com.Get(document, "Content");
            var find = Com.Get(range, "Find");
            Com.Call(find, "ClearFormatting");
            int count = 0;
            while (Found(find, text)) count++;
            return count;
        }

        public override void Describe()
        {
            base.Describe();
            if (document == null) return;
            var view = Com.Get(Com.Get(document, "ActiveWindow"), "View");
            Path["view"] = Com.Int(view, "Type");
            Path["compatibility"] = Com.Int(document, "CompatibilityMode");
        }

        public override void Check(Job job)
        {
            switch (job.Operation)
            {
                case "new" or "open" or "reopen" or "type" or "local_reflow" or "edit_reflow" or "paste":
                    var text = (string)Com.Get(Range(start, caret), "Text");
                    Need(text == before, "edited_text");
                    Facts["byte"] = Encoding.UTF8.GetByteCount(text);
                    break;
                case "undo" or "redo":
                    var original = body.Objects[job.Number("paragraph")];
                    int from = before.Length - job.Text("text").Length;
                    Need(Paragraph() == (job.Operation == "undo" ? original : before + original[from..]), "paragraph_text");
                    break;
                case "page_numbers" or "rebuild_contents":
                    var first = Com.Get(Com.Call(Com.Get(document, "TablesOfContents"), "Item", 1), "Range");
                    var entry = Com.Get(Com.Call(Com.Get(first, "Paragraphs"), "Item", 1), "Range");
                    Facts["field_text"] = ((string)Com.Get(entry, "Text")).TrimEnd('\r');
                    break;
                case "replace_all":
                    // Word does not state how many it replaced.
                    Need(Matches(job.Text("search")) == 0, "left_over");
                    Facts["count"] = Matches(job.Text("text"));
                    break;
                case "save" or "save_as": Saved(job); break;
                case "export_pdf":
                    Facts["pages"] = Pages();
                    Facts["pdf_pages"] = PdfPages(job.Output);
                    break;
                case "close": Facts["closed"] = Released(job.Input); break;
            }
        }

        /// Reads the written package without the application.
        void Saved(Job job)
        {
            var after = new Body(job.Output);
            int index = job.Number("paragraph"), length = job.Text("text").Length;
            Need(after.Objects[index] == before + body.Objects[index][(before.Length - length)..], "saved_paragraph");
            Need(after.Objects.Count == body.Objects.Count, "saved_objects");
            Facts["reopened_matches"] = after.Deleted.Equals(body.Deleted) && after.Text.Length == body.Text.Length + length;
        }

        public override string Written(Job job) => job.Operation switch
        {
            "save" => job.Input, "save_as" => job.Named(".docx"), "export_pdf" => job.Named(".pdf"), _ => null,
        };

        string Paragraph()
        {
            var item = Com.Call(Com.Get(Range(start, start), "Paragraphs"), "Item", 1);
            return ((string)Com.Get(Com.Get(item, "Range"), "Text")).TrimEnd('\r');
        }

        public override IEnumerable<(string, Action)> Samples()
        {
            document = Com.Call(Com.Get(app, "Documents"), "Add");
            var range = Com.Get(document, "Content");
            yield return ("property", () => Com.Get(app, "Version"));
            yield return ("content", () => Com.Get(range, "Text"));
            yield return ("write", () => Com.Call(range, "InsertAfter", "a"));
        }
    }
}
