using System;
using System.Collections.Generic;
using System.IO.Compression;
using System.Linq;
using System.Text;
using System.Xml;

namespace Eoc.Timing
{
    public sealed class PowerPoint : Application
    {
        const string Drawing = "http://schemas.openxmlformats.org/drawingml/2006/main";
        const double EmuPerPoint = 12700;

        public override string Image => "POWERPNT";
        protected override string Id => "PowerPoint.Application";
        protected override string Files => "Presentations";

        string before;
        List<string> packed;
        double left;

        protected override void Configure()
        {
            Com.Set(app, "DisplayAlerts", 1);
            // The program interface has no ScreenUpdating. Without a window nothing is drawn.
            if (screen) Com.Set(app, "Visible", -1);
        }

        public override void Warm()
        {
            document = Com.Call(Com.Get(app, "Presentations"), "Add", screen ? -1 : 0);
            Close();
        }

        protected override void Open(string path) =>
            document = Com.Call(Com.Get(app, "Presentations"), "Open", path, 0, 0, screen ? -1 : 0);

        protected override void Close()
        {
            // Marked as saved, or the application would ask.
            Com.Set(document, "Saved", -1);
            Com.Call(document, "Close");
            document = null;
        }

        object Slides => Com.Get(document, "Slides");
        object Slide(int index) => Com.Call(Slides, "Item", index + 1);
        static object Shape(object slide, int index) => Com.Call(Com.Get(slide, "Shapes"), "Item", index + 1);
        static object Text(object shape) => Com.Get(Com.Get(shape, "TextFrame"), "TextRange");

        object Target(Job job)
        {
            if (job.Number("slide") > 0) throw new Refused("target:slide");
            return Shape(Slide(0), job.Number("object"));
        }

        /// A reopened file already holds the text that was added before it was saved.
        void Type(Job job, int added = 0)
        {
            var range = Text(Target(job));
            before = (string)Com.Get(range, "Text");
            // Manifest offsets count UTF-8 bytes, and every scenario types at the end of the text.
            Need(Encoding.UTF8.GetByteCount(before[..^added]) == job.Number("byte"), "caret");
            Com.Call(range, "InsertAfter", job.Text("text"));
        }

        void Show(int index)
        {
            if (screen) Com.Call(Com.Get(Com.Call(Com.Get(document, "Windows"), "Item", 1), "View"), "GotoSlide", index + 1);
        }

        public override void Prepare(Job job)
        {
            if (job.Opens) return;
            if (job.Operation is "save" or "save_as") packed = Packed(job.Input);
            Open(job.Input);
            switch (job.Operation)
            {
                case "save" or "save_as" or "reopen":
                    Type(job);
                    if (job.Operation != "reopen") break;
                    Com.Call(document, "SaveAs", job.Named(".pptx"), 24);
                    Close();
                    break;
            }
        }

        public override void Run(Job job)
        {
            switch (job.Operation)
            {
                case "new":
                    document = Com.Call(Com.Get(app, "Presentations"), "Add", screen ? -1 : 0);
                    var slide = Com.Call(Slides, "Add", 1, 12);
                    var box = Com.Call(Com.Get(slide, "Shapes"), "AddTextbox", 1, 80, 80, 600, 150);
                    Com.Set(Text(box), "Text", job.Text("text"));
                    break;
                case "open": Open(job.Input); Type(job); break;
                case "reopen": Open(job.Named(".pptx")); Type(job, job.Text("text").Length); break;
                case "fully_available":
                    Open(job.Input);
                    int count = Com.Int(Slides, "Count");
                    Show(count - 1);
                    Facts["slides"] = count;
                    // The program interface cannot search a whole deck, so only the last slide is reached and read.
                    Facts["matches"] = Texts(Slide(count - 1)).Count(t => t.Contains(job.Text("search")));
                    break;
                case "type": Type(job); break;
                case "drag":
                    var shape = Target(job);
                    left = Convert.ToDouble(Com.Get(shape, "Left"));
                    Com.Set(shape, "Left", (float)(left + job.Number("move_emu") / EmuPerPoint));
                    break;
                case "save": Com.Call(document, "Save"); break;
                case "save_as": Com.Call(document, "SaveAs", job.Named(".pptx"), 24); break;
                case "export_pdf": Com.Call(document, "SaveAs", job.Named(".pdf"), 32); break;
                case "export_image":
                    Com.Call(Slide(job.Number("slide")), "Export", job.Named(".png"), "PNG", 1920, 1080);
                    break;
                case "close": Close(); break;
                default: throw new Refused("operation");
            }
        }

        static IEnumerable<string> Texts(object slide)
        {
            var shapes = Com.Get(slide, "Shapes");
            for (int i = 0, count = Com.Int(shapes, "Count"); i < count; i++)
            {
                var shape = Shape(slide, i);
                if (Com.Int(shape, "HasTextFrame") != 0) yield return (string)Com.Get(Text(shape), "Text");
            }
        }

        public override string Written(Job job) => job.Operation switch
        {
            "save" => job.Input, "save_as" => job.Named(".pptx"), "export_pdf" => job.Named(".pdf"), "export_image" => job.Named(".png"),
            _ => null,
        };

        /// The text of each slide, read from the package without the application.
        static List<string> Packed(string path)
        {
            using var package = ZipFile.OpenRead(path);
            var all = new List<string>();
            foreach (var part in package.Entries.Where(e => e.FullName.StartsWith("ppt/slides/slide")))
            {
                using var reader = XmlReader.Create(part.Open());
                var text = new StringBuilder();
                bool inside = false;
                while (reader.Read())
                {
                    if (reader.LocalName == "t" && reader.NamespaceURI == Drawing) inside = reader.NodeType == XmlNodeType.Element && !reader.IsEmptyElement;
                    else if (inside) text.Append(reader.Value);
                }
                all.Add(text.ToString());
            }
            all.Sort(string.CompareOrdinal);
            return all;
        }

        public override void Check(Job job)
        {
            switch (job.Operation)
            {
                case "new":
                    Need((string)Com.Get(Text(Shape(Slide(0), 0)), "Text") == job.Text("text"), "edited_text");
                    break;
                case "open" or "reopen" or "type":
                    Need((string)Com.Get(Text(Target(job)), "Text") == before + job.Text("text"), "edited_text");
                    break;
                case "drag":
                    var moved = Convert.ToDouble(Com.Get(Target(job), "Left")) - left;
                    Need(Math.Abs(moved * EmuPerPoint - job.Number("move_emu")) < EmuPerPoint / 10, "position");
                    break;
                case "save" or "save_as":
                    int length = job.Text("text").Length;
                    var now = Packed(job.Output);
                    Facts["reopened_matches"] = packed.Count == now.Count && now.Except(packed).Count() == 1
                        && now.Sum(t => t.Length) == packed.Sum(t => t.Length) + length;
                    break;
                case "export_pdf": int pages = PdfPages(job.Output); Facts["pages"] = pages; Facts["pdf_pages"] = pages; break;
                case "export_image":
                    var head = System.IO.File.ReadAllBytes(job.Output).AsSpan(16, 8);
                    Need(head[..4].SequenceEqual(new byte[] { 0, 0, 7, 128 }) && head[4..].SequenceEqual(new byte[] { 0, 0, 4, 56 }), "size");
                    Facts["pages"] = 1;
                    break;
                case "close": Facts["closed"] = Released(job.Input); break;
            }
        }

        public override IEnumerable<(string, Action)> Samples()
        {
            document = Com.Call(Com.Get(app, "Presentations"), "Add", -1);
            var slide = Com.Call(Slides, "Add", 1, 12);
            var text = Text(Com.Call(Com.Get(slide, "Shapes"), "AddTextbox", 1, 80, 80, 600, 150));
            yield return ("property", () => Com.Get(app, "Version"));
            yield return ("content", () => Com.Get(text, "Text"));
            yield return ("write", () => Com.Set(text, "Text", "a"));
        }
    }
}
