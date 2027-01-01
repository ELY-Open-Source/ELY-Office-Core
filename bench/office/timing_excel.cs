using System;
using System.Collections.Generic;
using System.Linq;
using System.Text.Json.Nodes;

namespace Eoc.Timing
{
    public sealed class Excel : Application
    {
        const int Automatic = -4105, Manual = -4135;
        static readonly Dictionary<int, string> Errors = new()
        {
            [2000] = "#NULL!", [2007] = "#DIV/0!", [2015] = "#VALUE!", [2023] = "#REF!", [2029] = "#NAME?", [2036] = "#NUM!",
            [2042] = "#N/A", [2045] = "#SPILL!", [2050] = "#CALC!",
        };

        public override string Image => "EXCEL";
        protected override string Id => "Excel.Application";
        protected override string Files => "Workbooks";

        /// Every value of the workbook before a save.
        List<(string, object)> saved;

        protected override void Configure()
        {
            Com.Set(app, "DisplayAlerts", false);
            Com.Set(app, "Visible", true);
            Com.Set(app, "ScreenUpdating", screen);
        }

        public override void Warm()
        {
            document = Com.Call(Com.Get(app, "Workbooks"), "Add");
            Close();
        }

        protected override void Open(string path) =>
            document = Com.Call(Com.Get(app, "Workbooks"), "Open", path, 0, false, Com.Skip, "", "", true, Com.Skip, Com.Skip, Com.Skip, false,
                Com.Skip, false, Com.Skip, 0);

        protected override void Close()
        {
            Com.Call(document, "Close", false);
            document = null;
        }

        object Sheet(JsonNode name) => Com.Get(Com.Get(document, "Worksheets"), "Item", (string)name);

        static string Column(int index)
        {
            var name = "";
            for (int n = index + 1; n > 0; n = (n - 1) / 26) name = (char)('A' + (n - 1) % 26) + name;
            return name;
        }

        /// Items are [sheet, row, column, ...] and count from zero.
        object Cells(JsonNode item, int rows = 1, int columns = 1)
        {
            int row = (int)item[1], column = (int)item[2];
            var first = $"{Column(column)}{row + 1}";
            return Com.Get(Sheet(item[0]), "Range", rows * columns == 1 ? first : $"{first}:{Column(column + columns - 1)}{row + rows}");
        }

        object Area(JsonNode item) => Cells(item, (int)item[3], (int)item[4]);

        static object Plain(JsonNode value) => value switch
        {
            null => null,
            JsonValue v when v.TryGetValue(out double number) => number,
            JsonValue v when v.TryGetValue(out bool flag) => flag,
            _ => (string)value,
        };

        /// Neighbouring cells are written in one call, so that automatic mode calculates once as it does for one input.
        void Write(JsonNode items)
        {
            var list = items?.AsArray() ?? throw new Refused("target:edits");
            var head = list[0];
            bool row = list.Select((e, i) => (string)e[0] == (string)head[0] && (int)e[1] == (int)head[1] && (int)e[2] == (int)head[2] + i).All(b => b);
            if (!row)
            {
                foreach (var item in list) Com.Set(Cells(item), "Value2", Plain(item[3]));
                return;
            }
            var values = new object[1, list.Count];
            for (int i = 0; i < list.Count; i++) values[0, i] = Plain(list[i][3]);
            Com.Set(Cells(head, 1, list.Count), "Value2", list.Count == 1 ? values[0, 0] : values);
        }

        static JsonNode Known(object value) => value switch
        {
            null => null,
            // Error cells arrive as an HRESULT whose low half is the error number.
            int error => Errors.TryGetValue(error & 0xFFFF, out var name) ? name : $"error {error & 0xFFFF}",
            double number => number,
            bool flag => flag,
            _ => (string)value,
        };

        void Read(Job job)
        {
            var list = new JsonArray();
            foreach (var item in job.Target["read"]?.AsArray() ?? new JsonArray()) list.Add(Known(Com.Get(Cells(item), "Value2")));
            Facts["values"] = list;
        }

        void Show(Job job)
        {
            var at = job.Target["cell"];
            Com.Call(Sheet(at[0]), "Activate");
            Com.Call(app, "Goto", Cells(at), false);
        }

        void Done() { while (Com.Int(app, "CalculationState") != 0) System.Threading.Thread.Yield(); }

        void Mode(int mode) => Com.Set(app, "Calculation", mode);

        List<(string, object)> Contents()
        {
            var all = new List<(string, object)>();
            var sheets = Com.Get(document, "Worksheets");
            for (int i = 1, count = Com.Int(sheets, "Count"); i <= count; i++)
            {
                var used = Com.Get(Com.Get(sheets, "Item", i), "UsedRange");
                all.Add(((string)Com.Get(used, "Address"), Com.Get(used, "Value2")));
            }
            return all;
        }

        static bool Same(object a, object b)
        {
            if (a is not object[,] x || b is not object[,] y) return Equals(a, b);
            return x.GetLength(0) == y.GetLength(0) && x.GetLength(1) == y.GetLength(1)
                && x.Cast<object>().SequenceEqual(y.Cast<object>());
        }

        public override void Prepare(Job job)
        {
            if (job.Opens) return;
            Open(job.Input);
            bool command = job.Operation is "calculate_pending" or "calculate_full" or "calculate_rebuild" or "calculate_unchanged";
            if (job.Pass == "after_key_change") throw new Refused("pass");
            if (job.Pass == "repeated")
            {
                Mode(command ? Manual : Automatic);
                Again(job, command);
            }
            Mode(command ? Manual : Automatic);
            var edits = job.Target["edits"];
            switch (job.Operation)
            {
                case "calculate_full" or "calculate_rebuild" when edits == null: break;
                case "calculate_pending" or "calculate_full" or "calculate_rebuild": Write(edits); break;
                case "calculate_unchanged" or "sort" or "filter" or "export_pdf": Com.Call(app, "Calculate"); break;
                case "save" or "save_as" or "reopen":
                    Write(edits);
                    if (job.Operation != "reopen") { saved = Contents(); break; }
                    Com.Call(document, "SaveAs", job.Named(".xlsx"), 51);
                    Close();
                    return;
                case "pivot_refresh":
                    Write(edits);
                    Com.Call(app, "Calculate");
                    break;
            }
            if (job.Target["cell"] != null) Show(job);
        }

        /// Runs the action once, then puts the original values back and calculates them.
        void Again(Job job, bool command)
        {
            var edits = job.Target["edits"]?.AsArray();
            var before = new JsonArray();
            foreach (var e in edits ?? new JsonArray())
                before.Add(new JsonArray((string)e[0], (int)e[1], (int)e[2], Known(Com.Get(Cells(e), "Formula2"))));
            if (command && edits != null) Write(edits);
            Run(job);
            if (edits == null) return;
            Write(before);
            Com.Call(app, "Calculate");
        }

        void First(JsonNode edits, Job job)
        {
            Show(job);
            Write(edits);
            Read(job);
        }

        public override void Run(Job job)
        {
            var target = job.Target;
            var probe = target["probe"] ?? target["edits"];
            switch (job.Operation)
            {
                case "new":
                    document = Com.Call(Com.Get(app, "Workbooks"), "Add");
                    // The sheet of a new workbook has the name of the installation's language.
                    var sheet = Com.Get(Com.Get(document, "Worksheets"), "Item", 1);
                    Com.Set(Com.Get(sheet, "Range", "A1"), "Value2", Plain(probe[0][3]));
                    Facts["values"] = new JsonArray(Known(Com.Get(Com.Get(sheet, "Range", "A1"), "Value2")));
                    break;
                case "open": Open(job.Input); First(probe, job); break;
                case "reopen": Open(job.Named(".xlsx")); First(probe, job); break;
                case "fully_available":
                    Open(job.Input);
                    if (target["edits"] != null) Write(target["edits"]);
                    Done();
                    Read(job);
                    break;
                case "type": Write(target["edits"]); Read(job); break;
                case "select":
                    Com.Call(Cells(target["cell"], job.Number("length") + 1), "Select");
                    Facts["selected"] = Com.Int(Com.Get(app, "Selection"), "Count");
                    break;
                case "paste":
                    Com.Call(Area(target["range"]), "Copy", Cells(target["to"]));
                    Read(job);
                    break;
                case "calculate_edit": Write(target["edits"]); Done(); Read(job); break;
                case "calculate_pending" or "calculate_unchanged": Com.Call(app, "Calculate"); Done(); Read(job); break;
                case "calculate_full": Com.Call(app, "CalculateFull"); Done(); Read(job); break;
                case "calculate_rebuild": Com.Call(app, "CalculateFullRebuild"); Done(); Read(job); break;
                case "sort": Sort(job); Done(); Read(job); break;
                case "filter":
                    Com.Call(Area(target["range"]), "AutoFilter", job.Number("filter_column") + 1, "=" + job.Text("filter_value"));
                    break;
                case "pivot_refresh":
                    Need((bool)Com.Call(Com.Get(Cells(target["anchor"]), "PivotTable"), "RefreshTable"), "refresh");
                    Read(job);
                    break;
                case "save": Com.Call(document, "Save"); break;
                case "save_as": Com.Call(document, "SaveAs", job.Named(".xlsx"), 51); break;
                case "export_pdf":
                    Com.Call(Sheet(target["cell"][0]), "ExportAsFixedFormat", 0, job.Named(".pdf"), 0, true, false);
                    break;
                case "close": Close(); break;
                default: throw new Refused("operation");
            }
        }

        void Sort(Job job)
        {
            var range = job.Target["range"];
            var sort = Com.Get(Sheet(range[0]), "Sort");
            var fields = Com.Get(sort, "SortFields");
            Com.Call(fields, "Clear");
            foreach (var key in job.Target["keys"].AsArray())
            {
                var column = new JsonArray((string)range[0], (int)range[1], (int)key[0]);
                Com.Call(fields, "Add2", Cells(column, (int)range[3]), 0, (bool)key[1] ? 2 : 1);
            }
            Com.Call(sort, "SetRange", Area(range));
            Com.Set(sort, "Header", 2);
            Com.Call(sort, "Apply");
        }

        public override string Written(Job job) => job.Operation switch
        {
            "save" => job.Input, "save_as" => job.Named(".xlsx"), "export_pdf" => job.Named(".pdf"), _ => null,
        };

        public override void Describe()
        {
            base.Describe();
            var threads = Com.Get(app, "MultiThreadedCalculation");
            Path["threads"] = (bool)Com.Get(threads, "Enabled") ? Com.Int(threads, "ThreadCount") : 1;
            if (document == null) return;
            Path["calculation"] = Com.Int(app, "Calculation") == Manual ? "manual" : "automatic";
            Path["iteration"] = (bool)Com.Get(app, "Iteration");
            Path["precision_as_displayed"] = (bool)Com.Get(document, "PrecisionAsDisplayed");
        }

        public override void Check(Job job)
        {
            var range = job.Target["range"];
            switch (job.Operation)
            {
                case "filter":
                    var column = new JsonArray((string)range[0], (int)range[1], (int)range[2]);
                    var visible = Com.Call(Cells(column, (int)range[3]), "SpecialCells", 12);
                    Facts["visible_rows"] = Convert.ToInt64(Com.Get(visible, "CountLarge")) - 1;
                    break;
                case "save" or "save_as":
                    Close();
                    Open(Reopened(job));
                    var after = Contents();
                    Facts["reopened_matches"] = saved.Count == after.Count
                        && saved.Zip(after).All(p => p.First.Item1 == p.Second.Item1 && Same(p.First.Item2, p.Second.Item2));
                    break;
                case "export_pdf": int pages = PdfPages(job.Output); Facts["pages"] = pages; Facts["pdf_pages"] = pages; break;
                case "close": Facts["closed"] = Released(job.Input); break;
            }
        }

        static string Reopened(Job job)
        {
            var copy = job.Named(".check.xlsx");
            Copy(job.Output, copy);
            return copy;
        }

        public override IEnumerable<(string, Action)> Samples()
        {
            document = Com.Call(Com.Get(app, "Workbooks"), "Add");
            var cell = Com.Get(Com.Get(Com.Get(document, "Worksheets"), "Item", 1), "Range", "A1");
            yield return ("property", () => Com.Get(app, "Version"));
            yield return ("content", () => Com.Get(cell, "Value2"));
            yield return ("write", () => Com.Set(cell, "Value2", 1.0));
        }
    }
}
