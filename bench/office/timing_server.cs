using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.IO.Pipes;
using System.Linq;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Threading;

namespace Eoc.Timing
{
    /// A result that is wrong, as opposed to a request the application cannot serve.
    public sealed class Wrong : Exception { public Wrong(string code) : base(code) { } }

    public sealed class Refused : Exception { public Refused(string code) : base(code) { } }

    /// Late bound calls. Each one is a name lookup and an invocation in the other process.
    public static class Com
    {
        public static readonly object Skip = Type.Missing;

        static object Do(object on, string name, BindingFlags kind, object[] args)
        {
            try { return on.GetType().InvokeMember(name, kind, null, on, args, CultureInfo.InvariantCulture); }
            catch (TargetInvocationException e) when (e.InnerException != null)
            {
                throw new Refused($"{name}:0x{e.InnerException.HResult:X8}");
            }
            catch (COMException e) { throw new Refused($"{name}:0x{e.HResult:X8}"); }
        }

        public static object Get(object on, string name, params object[] args) => Do(on, name, BindingFlags.GetProperty, args);
        public static void Set(object on, string name, object value) => Do(on, name, BindingFlags.SetProperty, new[] { value });
        public static object Call(object on, string name, params object[] args) => Do(on, name, BindingFlags.InvokeMethod, args);
        public static int Int(object on, string name, params object[] args) =>
            Convert.ToInt32(Get(on, name, args), CultureInfo.InvariantCulture);
    }

    [ComImport, Guid("00000016-0000-0000-C000-000000000046"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IMessageFilter
    {
        [PreserveSig] int HandleInComingCall(int kind, IntPtr task, int ticks, IntPtr info);
        [PreserveSig] int RetryRejectedCall(IntPtr task, int ticks, int kind);
        [PreserveSig] int MessagePending(IntPtr task, int ticks, int kind);
    }

    /// Office rejects calls while it is busy. They are repeated at once, and the wait belongs to the measured time.
    sealed class Retry : IMessageFilter
    {
        public int HandleInComingCall(int kind, IntPtr task, int ticks, IntPtr info) => 0;
        public int RetryRejectedCall(IntPtr task, int ticks, int kind) => kind == 2 ? 0 : -1;
        public int MessagePending(IntPtr task, int ticks, int kind) => 2;
        [DllImport("ole32.dll")] public static extern int CoRegisterMessageFilter(IMessageFilter filter, out IMessageFilter old);
    }

    /// Tells the instance that automation started from one of the user. It never ends a process.
    static class Guard
    {
        [DllImport("ntdll.dll")] static extern int NtQueryInformationProcess(IntPtr process, int kind, IntPtr data, int size, out int needed);

        static DateTime asked;
        public static Process Child;

        /// Windows marks a server that a program interface started. A window of the user has no such mark.
        static bool Automated(Process process)
        {
            const int commandLine = 60;
            NtQueryInformationProcess(process.Handle, commandLine, IntPtr.Zero, 0, out int size);
            var data = Marshal.AllocHGlobal(size);
            try
            {
                if (NtQueryInformationProcess(process.Handle, commandLine, data, size, out _) != 0) return false;
                var text = Marshal.PtrToStringUni(Marshal.ReadIntPtr(data, IntPtr.Size), (ushort)Marshal.ReadInt16(data) / 2);
                return text.Contains("-Embedding", StringComparison.OrdinalIgnoreCase) || text.Contains("/automation", StringComparison.OrdinalIgnoreCase);
            }
            finally { Marshal.FreeHGlobal(data); }
        }

        /// Refuses to start beside any other instance.
        public static void Before(string image)
        {
            Child = null;
            if (Process.GetProcessesByName(image).Length > 0) throw new Refused("already_running");
            asked = DateTime.Now;
        }

        /// Refuses to go on unless the only instance is the one that was just started for this program.
        public static void After(string image)
        {
            var found = Process.GetProcessesByName(image);
            try
            {
                if (found.Length == 1 && found[0].StartTime >= asked && Automated(found[0])) Child = found[0];
            }
            catch (Exception e) when (e is InvalidOperationException or System.ComponentModel.Win32Exception) { }
            if (Child == null) throw new Refused("user_instance");
        }
    }

    public sealed class Job
    {
        public string Operation, State, Pass, Input, Output, Extension;
        public JsonNode Target;
        public bool Opens => Operation is "new" or "open" or "fully_available";
        public bool Cold => State == "process_cold";
        public string Text(string key) => (string)Target[key] ?? throw new Refused("target:" + key);
        public int Number(string key) => (int?)Target[key] ?? 0;
        /// The driver names its output without an extension, which Office would add by itself.
        public string Named(string extension) => Output + extension;
    }

    public abstract class Application
    {
        protected object app, document;
        protected bool screen;
        public JsonObject Facts = new(), Path = new();
        public abstract string Image { get; }
        protected abstract string Id { get; }
        /// The collection of everything that is open.
        protected abstract string Files { get; }
        protected virtual void Configure() { }
        /// Closes what was opened to warm the application up.
        public abstract void Warm();
        protected abstract void Open(string path);
        protected abstract void Close();
        /// What the scenario places before the clock starts.
        public abstract void Prepare(Job job);
        public abstract void Run(Job job);
        public abstract void Check(Job job);
        /// The file that the operation wrote, under the name the application gave it.
        public abstract string Written(Job job);
        /// Single calls whose cost shows what the program interface adds to every operation.
        public abstract IEnumerable<(string, Action)> Samples();

        public static Application Named(string name, bool screen)
        {
            Application made = name switch { "word" => new Word(), "excel" => new Excel(), _ => new PowerPoint() };
            made.screen = screen;
            return made;
        }

        /// Set once the session can no longer be trusted to hold only our documents. Every later round is refused.
        string closed;

        public void Start()
        {
            if (closed != null) throw new Refused(closed);
            if (app == null)
            {
                Guard.Before(Image);
                var made = Activator.CreateInstance(Type.GetTypeFromProgID(Id, true));
                // PowerPoint has a single instance, so this object can belong to a window of the user.
                try { Guard.After(Image); }
                catch (Refused e) { closed = e.Message; throw; }
                app = made;
                Com.Set(app, "AutomationSecurity", 3);
            }
            Configure();
        }

        public virtual void Describe()
        {
            // Word states the whole number, the others only its last part.
            var build = Convert.ToString(Com.Get(app, "Build"), CultureInfo.InvariantCulture);
            Path["build"] = build.Contains('.') ? build : $"{Com.Get(app, "Version")}.{build}";
            Path["screen"] = screen;
        }

        /// Closes the document of one round and keeps the application for the next.
        public void Finish()
        {
            if (app == null || closed != null) return;
            try
            {
                if (document != null) Close();
                // A file that the user opens during a run can land in this instance. It must survive with its changes.
                if (Com.Int(Com.Get(app, Files), "Count") > 0) closed = "user_document";
            }
            catch (Refused) { closed = Guard.Child.HasExited ? "application_ended" : "document_left"; }
            document = null;
            if (closed != null) throw new Refused(closed);
        }

        /// Asks the application to quit when nothing is open. Returns why it still runs, or null.
        public string End()
        {
            if (app == null) return closed;
            var child = Guard.Child;
            Leave();
            // An application stays as long as any reference to one of its objects is left here.
            for (var waited = Stopwatch.StartNew(); waited.Elapsed < TimeSpan.FromMinutes(2);)
            {
                GC.Collect();
                GC.WaitForPendingFinalizers();
                if (child.WaitForExit(250)) return null;
                if (closed != null) return closed;
            }
            return "still_running";
        }

        /// On its own, so that none of its temporary objects outlives it.
        [System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.NoInlining)]
        void Leave()
        {
            try
            {
                Finish();
                // Quitting would close or ask about documents that are not ours.
                if (closed == null) Com.Call(app, "Quit");
            }
            catch (Refused e) { closed ??= e.Message; }
            Marshal.FinalReleaseComObject(app);
            app = document = null;
        }

        protected static void Need(bool good, string code) { if (!good) throw new Wrong(code); }

        /// Copies a file that the application may still hold open.
        public static void Copy(string from, string to)
        {
            using var source = new FileStream(from, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete);
            using var target = new FileStream(to, FileMode.Create);
            source.CopyTo(target);
        }

        protected static int PdfPages(string path)
        {
            var text = Encoding.Latin1.GetString(System.IO.File.ReadAllBytes(path));
            if (!text.StartsWith("%PDF-")) return 0;
            return System.Text.RegularExpressions.Regex.Matches(text, @"/Type\s*/Page(?![A-Za-z])").Count;
        }

        protected static bool Released(string path)
        {
            for (int i = 0; i < 20; i++)
            {
                try { using (new FileStream(path, FileMode.Open, FileAccess.ReadWrite, FileShare.None)) return true; }
                catch (IOException) { Thread.Sleep(50); }
            }
            return false;
        }
    }

    public static class Server
    {
        const int Idle = 500;
        static readonly double Tick = 1e9 / Stopwatch.Frequency;

        static JsonObject Handle(Application on, bool cold, JsonNode message, ref Job job)
        {
            on.Facts = new(); on.Path = new();
            string written = null;
            switch ((string)message["do"])
            {
                case "ping": break;
                case "warm":
                    on.Start();
                    on.Warm();
                    break;
                case "prepare":
                    var inputs = message["inputs"].AsArray();
                    job = new Job
                    {
                        Operation = (string)message["operation"], State = (string)message["state"], Pass = (string)message["pass"],
                        Input = inputs.Count > 0 ? (string)inputs[0] : null, Output = (string)message["output"], Target = message["target"],
                    };
                    job.Extension = job.Input == null ? "" : System.IO.Path.GetExtension(job.Input);
                    if (inputs.Count > 1) throw new Refused("operation");
                    if (job.Cold)
                    {
                        if (!cold) throw new Refused("shared_session");
                        if (on.End() is string left) throw new Refused(left);
                    }
                    else on.Start();
                    on.Prepare(job);
                    // Office finishes work in the background after it opened a document.
                    if (!job.Cold) Thread.Sleep(Idle);
                    break;
                case "run":
                    long begun = Stopwatch.GetTimestamp();
                    if (job.Cold) on.Start();
                    on.Run(job);
                    long ended = Stopwatch.GetTimestamp();
                    on.Path["elapsed_ns"] = (long)((ended - begun) * Tick);
                    written = on.Written(job);
                    if (written != null) Application.Copy(written, job.Output);
                    on.Describe();
                    break;
                case "check":
                    on.Check(job);
                    on.Finish();
                    break;
                default: throw new Refused("request");
            }
            return new JsonObject
            {
                ["status"] = "ok", ["artifact"] = written != null ? "file" : null, ["facts"] = on.Facts, ["path"] = on.Path, ["bytes"] = 0,
            };
        }

        /// Compiles this library before any clock starts, so that its own first calls cost Office nothing.
        static void Compile()
        {
            const BindingFlags all = BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Static | BindingFlags.Instance | BindingFlags.DeclaredOnly;
            foreach (var method in typeof(Server).Assembly.GetTypes().SelectMany(t => t.GetMethods(all)))
                if (!method.IsAbstract && !method.ContainsGenericParameters && method.GetMethodBody() != null)
                    System.Runtime.CompilerServices.RuntimeHelpers.PrepareMethod(method.MethodHandle);
            var shell = Activator.CreateInstance(Type.GetTypeFromProgID("Scripting.Dictionary", true));
            Com.Call(shell, "Add", "a", 1);
            Com.Get(shell, "Item", "a");
            Com.Call(shell, "RemoveAll");
            Com.Set(shell, "CompareMode", 1);
        }

        /// Holds one session of the application for a whole run. Each connection to the pipe is one round.
        public static int Host(string name, bool screen, bool cold, string pipe)
        {
            Compile();
            Retry.CoRegisterMessageFilter(new Retry(), out _);
            var on = Application.Named(name, screen);
            string left = null;
            try
            {
                for (bool more = true; more;)
                {
                    using var link = new NamedPipeServerStream(pipe, PipeDirection.InOut, 1, PipeTransmissionMode.Byte, PipeOptions.CurrentUserOnly);
                    link.WaitForConnection();
                    try { more = Round(on, cold, link); }
                    // The driver gave up on this round. The application finished its call and serves the next one.
                    catch (IOException) { }
                    try { on.Finish(); }
                    catch (Refused) { }
                }
            }
            finally { left = on.End(); }
            Console.Out.WriteLine(left ?? "ended");
            return left == null ? 0 : 3;
        }

        /// False once the run is over.
        static bool Round(Application on, bool cold, Stream link)
        {
            var plain = new UTF8Encoding(false);
            var input = new StreamReader(link, plain, false, 1 << 16, true);
            Job job = null;
            for (string line; (line = input.ReadLine()) != null;)
            {
                var message = JsonNode.Parse(line);
                if ((string)message["do"] == "end") return false;
                JsonObject reply;
                try { reply = Handle(on, cold, message, ref job); }
                catch (Wrong e) { reply = new JsonObject { ["status"] = "wrong", ["code"] = e.Message }; }
                catch (Refused e) { reply = new JsonObject { ["status"] = "refused", ["code"] = e.Message }; }
                link.Write(plain.GetBytes(reply.ToJsonString() + "\n"));
                link.Flush();
            }
            return true;
        }

        /// The driver starts one of these for every round. It only carries lines to the session and back.
        public static int Relay(string pipe)
        {
            using var link = new NamedPipeClientStream(".", pipe, PipeDirection.InOut, PipeOptions.CurrentUserOnly);
            link.Connect(600_000);
            var plain = new UTF8Encoding(false);
            var input = new StreamReader(Console.OpenStandardInput(), plain);
            var output = new StreamWriter(Console.OpenStandardOutput(), plain) { AutoFlush = true, NewLine = "\n" };
            var from = new StreamReader(link, plain);
            for (string line; (line = input.ReadLine()) != null;)
            {
                link.Write(plain.GetBytes(line + "\n"));
                link.Flush();
                if (from.ReadLine() is not string reply) break;
                output.WriteLine(reply);
            }
            return 0;
        }

        /// The cost of single calls into an idle application with an empty document, in nanoseconds.
        public static int Overhead(string name, int calls)
        {
            Retry.CoRegisterMessageFilter(new Retry(), out _);
            var on = Application.Named(name, true);
            try
            {
                on.Start();
                var result = new JsonObject { ["app"] = name };
                foreach (var (kind, act) in on.Samples())
                {
                    var times = new List<double>();
                    for (int i = 0; i < calls; i++)
                    {
                        long begun = Stopwatch.GetTimestamp();
                        act();
                        times.Add((Stopwatch.GetTimestamp() - begun) * Tick);
                    }
                    double first = times[0];
                    times.Sort();
                    result[kind] = new JsonObject
                    {
                        ["first"] = first, ["p50"] = times[(calls + 1) / 2 - 1], ["p95"] = times[(int)Math.Ceiling(calls * 0.95) - 1],
                    };
                }
                on.Describe();
                result["path"] = on.Path;
                Console.Out.WriteLine(result.ToJsonString());
            }
            finally { on.End(); }
            return 0;
        }
    }
}
