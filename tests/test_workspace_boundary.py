import re
import sys
import tomllib
import unittest
from pathlib import Path, PurePosixPath

from baseline import source
from replay import baseline
from run_replay import check_product


ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
from release_imports import forbidden
sys.path.pop(0)


CLIENT = "crates/eoc-worker/src/client.rs"
LAUNCH = "crates/eoc-worker/src/launch.rs"
WORKER_RUN = "crates/eoc-worker/src/program.rs"
SPAWN = "crates/eoc-worker/src/spawn.rs"
PROBE = "crates/eoc-worker/src/probe.rs"
PROBE_GATE = '#[cfg(feature = "isolation-probe")]'
HOST = "crates/eoc-worker/examples/eoc-test-host/"
BENCH = "crates/eoc-worker/examples/eoc-bench/"
SLIDES = "crates/eoc-worker/examples/eoc-slides/"
WORD = "crates/eoc-worker/examples/eoc-word/"
SHEET = "crates/eoc-worker/examples/eoc-sheet/"
RESAVE = "crates/eoc-worker/examples/eoc-resave/"
EDITS = "crates/eoc-worker/examples/eoc-edits/"
DUMPS = (SLIDES, WORD, SHEET, RESAVE, EDITS)
SHOW_CODEC = "crates/eoc-io/src/keep.rs"
FFI = "crates/eoc-ffi/src/"
CLI = "crates/eoc-cli/src/"
DEV = {name for name, row in baseline("wire.csv", "tag").items() if row["dev_only"] == "1"}

LEGACY = re.compile(r"\.uno:|\b(?:" + "|".join(sorted(DEV)) + r")\b", re.I)
RUST = re.compile(
    r'//[^\n]*|/\*.*?\*/|(?:br|cr|r)(?P<hashes>#*)"(?P<raw>.*?)"(?P=hashes)'
    r'|[bc]?"(?P<quoted>(?:[^"\\]|\\.)*)"|b?\'(?:\\.|[^\\\'\n])\'', re.S,
)
ENTRY = re.compile(
    r"\b(?:dlopen|dlmopen|LoadLibrary(?:Ex)?[AW]?|LdrLoadDll|CFBundleLoadExecutable|"
    r"CreateProcess(?:AsUser|WithToken|WithLogon)?[AW]?|ShellExecute(?:Ex)?[AW]?|WinExec|"
    r"posix_spawnp?|popen|exec[lv]p?e?|libc::system|"
    r"WinHttpConnect|InternetConnect[AW]?|TcpStream::connect(?:_timeout)?|"
    r"(?:reqwest|ureq)::(?:blocking::)?(?:post|get|Client::(?:new|builder)))\s*(?:\(|as\b)"
    r"|\b(?:libloading|dlopen2)::|\b(?:std|tokio)::process::(?:\{[^}]*\b)?Command\s+as\s+\w+\b"
)
PROCESS = re.compile(r"\b(?:std|tokio)::process::(?:\{[^}]*\b)?Command\b")
LINK = re.compile(
    r"cargo::?rustc-(?:link-lib=(?:[^=]+=)?|(?:link-arg(?:-bins|-bin=[^=]+)?|flags)="
    r".*?(?:-l[\s:]*|/DEFAULTLIB:))([^\s,:]+)"
)
CONVERTER = re.compile(
    r"(?:^|://)(?:[\w-]+\.)*(?:cloudconvert\.com|convertapi\.com|zamzar\.com|online-convert\.com)"
    r"(?=[:/?#]|$)", re.I,
)
AUTOMATION = re.compile(
    r"(?:Word|PowerPoint|Excel)\.Application(?:\.\d+)?|com\.sun\.star\.(?:ServiceManager|bridge\..+)"
    r"|(?:uno:)?(?:socket|pipe),.+;urp;.+", re.I,
)


def product_sources(files):
    index = {p: dict(enumerate(source.git_lines(text), 1)) for p, text in files.items()}
    separate, inline = source.test_modules(index)
    excluded = {PurePosixPath(p) for p in separate}
    for path, lines in index.items():
        stem = PurePosixPath(path).with_suffix("")
        if stem in excluded or excluded.intersection(stem.parents):
            continue
        for start, end, _ in inline[path]:
            for n in range(start, end + 1):
                lines[n] = ""
        yield path, "\n".join(lines.values())


def surfaces(text):
    literals = []

    def token(match):
        value = match["raw"]
        if match["quoted"] is not None:
            value = re.sub(
                r"\\(?:x([0-9a-fA-F]{2})|u\{([0-9a-fA-F_]+)\})",
                lambda m: chr(int(m[1] or m[2], 16)), match["quoted"],
            )
        if value is None:
            return " "
        literals.append(value)
        return f'"{len(literals) - 1}"'

    code = RUST.sub(token, text)
    for args in re.findall(r'\bconcat!\s*\(((?:\s*"\d+"\s*,?)+)\)', code):
        literals.append("".join(literals[int(i)] for i in re.findall(r"\d+", args)))
    return code, literals


def denied_link(name):
    return forbidden(name) or forbidden(re.sub(r"(?i)\.lib$", "", name) + ".dll")


def ffi_issues(path, text):
    code, literals = surfaces(text)
    exports = re.findall(r"#\s*\[\s*unsafe\s*\(\s*no_mangle\s*\)\s*\]\s*(pub (?:unsafe )?extern \"\d+\" fn (\w+))?", code)
    if exports and not path.startswith(FFI):
        yield "export", path
    for signature, name in exports:
        if not name.startswith("eoc_"):
            yield "export_name", name or "unknown"
    # Only the worker's own process may keep document text out of panic messages. No host calls its entry.
    hook = r"" if path == WORKER_RUN else r"|\bpanic::set_hook\b"
    if re.search(r"\bexport_name\b|\blink_section\b|\bglobal_allocator\b" + hook, code):
        yield "host_state", path
    if path.startswith(FFI):
        for name in sorted(set(re.findall(r"(?<!\w)(eoc_(?:model|io|text|doc|table|show|render|export))::", code))):
            yield "internal_crate", name


def source_issues(path, text):
    yield from ffi_issues(path, text)
    code, literals = surfaces(text)
    if path == LAUNCH:
        compact = re.sub(r"\s+", "", code)
        for steps in (
            ("letmutcommand=Command::new(program);", "command.env_clear()", ".stdin(Stdio::from(OwnedFd::from(input)))",
             ".stdout(Stdio::from(OwnedFd::from(output)));"),
            ("letprogram=program.canonicalize()?;", "let(channel,output)=pair(random_id()?.to_le_bytes())?;"),
        ):
            rest = compact
            for step in steps:
                _, found, rest = rest.partition(step)
                if not found:
                    yield "worker_start", step
                    break
        code = re.sub(r"\bCommand::new\s*\(\s*program\s*\)", "", code, count=1)
    if path == SPAWN:
        compact = re.sub(r"\s+", "", code)
        for step in (
            "ActiveProcessLimit=1;", "lettoken=confined_token(&self.package)?;",
            "attributes.set(PROC_THREAD_ATTRIBUTE_ALL_APPLICATION_PACKAGES_POLICY,&ALL_APPLICATION_PACKAGES_OPT_OUT,)?;",
            "attributes.set(PROC_THREAD_ATTRIBUTE_CHILD_PROCESS_POLICY,&CHILD_PROCESS_RESTRICTED,)?;",
            "attributes.set(PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY,&MITIGATIONS)?;",
            "attributes.set(PROC_THREAD_ATTRIBUTE_JOB_LIST,&jobs)?;",
            "attributes.set(PROC_THREAD_ATTRIBUTE_HANDLE_LIST,handles.as_slice())?;",
            "letenvironment=[0u16;2];",
            "CreateProcessAsUserW(token.as_raw_handle(),self.program.as_ptr(),arguments.as_mut_ptr(),",
        ):
            _, found, compact = compact.partition(step)
            if not found:
                yield "worker_isolation", step
                break
        code = re.sub(r"\bCreateProcessAsUserW\s*\(", "", code, count=1)
    if path in (LAUNCH, SPAWN, CLIENT):
        for method in re.findall(r"\.\s*(arg|args|env|envs|exec|status|output)\s*\(", code):
            yield "worker_option", method
    if PROCESS.search(code):
        for match in re.finditer(r"\bCommand::new\s*\(", code):
            yield "process", match[0]
    if path != CLIENT and re.search(r"\blaunch::prepare\b", code):
        yield "worker_caller", path
    for index in re.findall(r'\bCommand::new\s*\(\s*"(\d+)"', code):
        if forbidden(literals[int(index)]):
            yield "process", literals[int(index)]
    for match in ENTRY.finditer(code):
        yield "entry", match[0]
    for token in sorted(set(LEGACY.findall(text)).union(*(LEGACY.findall(value) for value in literals))):
        yield "legacy", token
    restricted = {"eoc_test_host"}
    if path != SHOW_CODEC and not path.startswith(CLI):
        restricted.add("serde_json")
    for name in restricted:
        if re.search(rf"\b{name}::|\b(?:use|extern crate)\s+{name}\b", code):
            yield "test_dependency", name
    for index in re.findall(r'#\s*\[\s*link\s*\([^)]*\bname\s*=\s*"(\d+)"', code):
        name = literals[int(index)]
        if denied_link(name):
            yield "link", name
    for value in literals:
        if CONVERTER.search(value) or AUTOMATION.fullmatch(value):
            yield "service", value
        directive = LINK.match(value)
        if directive and denied_link(directive[1]):
            yield "link", directive[1]
        if re.search(r"\.(?:dll|exe|dylib|so(?:\.\d+)*)$", value, re.I) and forbidden(value):
            yield "image", value
        if re.search(r"(?:^|/)(?:examples/eoc-test-host|tests/(?:replay|baseline|fixtures))/", value.replace("\\", "/")):
            yield "test_input", value


class WorkspaceBoundary(unittest.TestCase):
    def test_runtime_and_build_inputs(self):
        crates = ROOT / "crates"
        paths = [*crates.glob("*/build.rs"), *crates.glob("*/src/**/*.rs"), *crates.glob("*/examples/**/*.rs")]
        files = {p.relative_to(ROOT).as_posix(): p.read_text(encoding="utf-8") for p in paths}
        for host in (HOST, BENCH, *DUMPS):
            self.assertIn(host + "main.rs", files)
        product = dict(product_sources({p: text for p, text in files.items() if not p.startswith((HOST, BENCH, *DUMPS))}))
        self.assertTrue({LAUNCH, SPAWN, CLIENT, "crates/eoc-worker/build.rs", CLI + "main.rs"} <= product.keys())
        # The probe deliberately tries forbidden actions, so it must never reach a default build.
        self.assertIn("eoc-isolation-probe", product.pop(PROBE))
        self.assertEqual(DEV, {"RUN_MACRO", "DELETE_READ", "TIMED_WAITS"})
        for path, text in product.items():
            with self.subTest(path=path):
                self.assertEqual(list(source_issues(path, text)), [])

    def test_isolation_probe_needs_a_feature_that_nothing_enables(self):
        manifest = tomllib.loads((ROOT / "crates/eoc-worker/Cargo.toml").read_text(encoding="utf-8"))
        self.assertEqual(manifest["features"], {"isolation-probe": []})
        for path in ROOT.glob("crates/*/Cargo.toml"):
            enabled = path.read_text(encoding="utf-8").count("isolation-probe")
            self.assertEqual(enabled, 2 if path.parent.name == "eoc-worker" else 0, path)
        for path in (ROOT / "crates/eoc-worker/src").rglob("*.rs"):
            lines = [line.strip() for line in path.read_text(encoding="utf-8").splitlines()]
            for at, line in enumerate(lines):
                if path != ROOT / PROBE and line != PROBE_GATE and re.search(r"\bprobe\b|\bProbe\b", line):
                    with self.subTest(path=path.name, line=line):
                        self.assertEqual(lines[at - 1], PROBE_GATE)

    def test_worker_is_the_only_controlled_subprocess(self):
        launch = (ROOT / LAUNCH).read_text(encoding="utf-8")
        client, _ = surfaces((ROOT / CLIENT).read_text(encoding="utf-8"))
        self.assertEqual(client.count("launch::prepare(program)?"), 1)
        self.assertEqual(client.count("command.spawn()?"), 1)
        self.assertEqual(client.count("launch::identify(&mut worker.child, key)?"), 1)
        self.assertEqual(list(source_issues(LAUNCH, launch)), [])
        for code in (
            launch.replace("Command::new(program)", "Command::new(other)"),
            launch.replace(".env_clear()", ""),
            launch.replace("Stdio::from(OwnedFd::from(output))", "Stdio::inherit()"),
            launch.replace("Stdio::from(OwnedFd::from(input))", "Stdio::null()"),
            launch + "\nCommand::new(program);",
            launch + "\ncommand.arg(path);",
        ):
            with self.subTest(change=code[-35:]):
                self.assertTrue(list(source_issues(LAUNCH, code)))
        spawn = (ROOT / SPAWN).read_text(encoding="utf-8")
        self.assertEqual(list(source_issues(SPAWN, spawn)), [])
        for code in (
            spawn.replace("ActiveProcessLimit = 1;", "ActiveProcessLimit = 2;"),
            spawn.replace("token.as_raw_handle(),\n                self", "own.as_raw_handle(),\n                self"),
            spawn.replace("&ALL_APPLICATION_PACKAGES_OPT_OUT", "&0u32"),
            spawn.replace("&CHILD_PROCESS_RESTRICTED", "&0u32"),
            spawn.replace("&MITIGATIONS)", "&0u64)"),
            spawn.replace("handles.as_slice()", "&jobs"),
            spawn + "\nCreateProcessAsUserW(token);",
            spawn + "\nCreateProcessW(path);",
        ):
            with self.subTest(change=code[-35:]):
                self.assertNotEqual(code, spawn)
                self.assertTrue(list(source_issues(SPAWN, code)))
        self.assertTrue(list(source_issues("crates/eoc/src/lib.rs", spawn)))
        hook = "std::panic::set_hook(hook);"
        self.assertEqual(list(source_issues(WORKER_RUN, hook)), [])
        self.assertTrue(list(source_issues("crates/eoc-worker/src/server.rs", hook)))
        self.assertTrue(list(source_issues("crates/eoc/src/lib.rs", launch)))
        self.assertTrue(list(source_issues("build.rs", "launch::prepare(program)?;")))

    def test_compiled_worker_excludes_legacy_and_test_strings(self):
        check_product(b"eoc-worker\x00libloki.so\x00kernel32.dll")
        with self.assertRaises(ValueError):
            check_product(b"")
        for token in (*DEV, ".uno:Copy", "eoc-test-host", "Excel.Application", "SoFFice"):
            for encoding in ("ascii", "utf-16-le"):
                with self.subTest(token=token, encoding=encoding), self.assertRaises(ValueError):
                    check_product(b"\0" + token.encode(encoding) + b"\0")

    def test_crypto_compilation_unit_is_distinct_from_an_office_program(self):
        unit = b"\0msoffice_crypto.aaaabbbbccccdddd-cgu.01\0"
        symbol = b"_RNvNtCs9d8pRq2AbCd_15msoffice_crypto7decrypt"
        check_product(unit + unit.replace(b".01", b".02"))
        check_product(b"\x05hTxsUJKeB4u_15msoffice_crypto\0\xfa\xa5\rTxsUJKeB4u_15msoffice_crypto\0")
        path = b"/registry/src/index/msoffice-crypto-0.1.1/src/cfb.rs"
        check_product(unit + symbol + path + path.replace(b"/", b"\\"))
        check_product(b"_rels/.relsofficeDocument\0text:sofficeDocument" + b"stylesoffice:document-styles")
        check_product(b"struct variant Operation::HideSlide with 2 elementsOfficeAgileOpenDocument")
        check_product(b"788696607DAptosOffice</p:spTree>MustUnderstand" + b"DAptosOffice\xc0\x0b</p:spTree>\0")
        for image in (
            b"soffice.exe\0" + unit, unit + b"SOFFICE", unit + "soffice".encode("utf-16-le"),
            b"\0msoffice_crypto.dll\0", b"msoffice_crypto", b"\0msoffice_crypto.fake-cgu.0\0",
            unit[:-1] + b".exe\0", unit + b"\0libsofficeapp.so", b"x" + unit[1:],
            symbol + b"\0soffice", b"_15msoffice_crypto", b"\0ab_15msoffice_crypto", b"soffice_15msoffice_crypto", symbol.replace(b"msoffice", b"xsoffice"),
            b"soffice --headless", b"/usr/bin/soffice\0", b"soffice:8100", b"sofficedocument", b"\0sOfficeAgile", b"elementsOffice ", b"AptosOffice\0soffice", b"aptossoffice\0",
            b"msoffice-crypto", path.replace(b"/src/cfb", b"/soffice"), path.replace(b"/msoffice", b"/soffice"),
        ):
            with self.subTest(image=image), self.assertRaises(ValueError):
                check_product(image)

    def test_c_exports_are_prefixed_and_confined_to_one_crate(self):
        export = '#[unsafe(no_mangle)]\npub unsafe extern "C" fn eoc_open(x: u32) -> i32 { 0 }'
        path = FFI + "lib.rs"
        self.assertEqual(list(source_issues(path, export)), [])
        self.assertEqual(list(source_issues(path, "use eoc::model::Model; ::eoc_worker::run();")), [])
        self.assertTrue(list(source_issues("crates/eoc/src/lib.rs", export)))
        for code in (
            export.replace("eoc_open", "open"), "#[unsafe(no_mangle)]\npub static VALUE: u32 = 1;",
            '#[unsafe(export_name = "open")]\npub extern "C" fn eoc_open() {}',
            "#[global_allocator]\nstatic A: System = System;", "std::panic::set_hook(hook);",
            "use eoc_model::Model;",
        ):
            with self.subTest(code=code):
                self.assertTrue(list(source_issues(path, code)))

    def test_legacy_names_are_confined_to_tests(self):
        files = {
            "src/lib.rs": "#[cfg(test)]\nmod cases;\n#[cfg(test)]\nmod local {\n"
                          '    let op = ".uno:Copy";\n}\nfn normal() {}',
            "src/cases.rs": 'const LABEL: &str = "RUN_MACRO";',
            "src/tests.rs": 'const OP: &str = ".uno:Copy";',
        }
        product = dict(product_sources(files))
        self.assertEqual(set(product), {"src/lib.rs", "src/tests.rs"})
        self.assertEqual(list(source_issues("src/lib.rs", product["src/lib.rs"])), [])
        self.assertTrue(list(source_issues("src/tests.rs", product["src/tests.rs"])))
        for expr in (
            'r##".uno:Save"##', 'concat!(".u", "no:", "Open")', r'b"\x2euno:Paste"',
            'b"DELETE_READ"', 'const TIMED_WAITS: u8 = 45;', 'tag::RUN_MACRO',
            '// tag::RUN_MACRO and ".uno:SelectAll"', 'fn run_macro() {}',
        ):
            with self.subTest(expr=expr):
                self.assertTrue(list(source_issues("src/lib.rs", expr)))

    def test_process_loader_service_and_build_inputs(self):
        for line in (
            'std::process::Command::new(target).spawn()',
            'use std::process::{Command as Tool, Stdio}; Tool::new(path);',
            'Command::new("soffice")', 'libc::posix_spawnp(pid, file, actions, attr, argv, envp);',
            'CreateProcessW(path, args);', 'ShellExecuteExW(target);',
            'LoadLibraryExW(path, file, flags);', 'libc::dlopen(path, flags);',
            'libloading::Library::new(plugin)?;', '#[link(name="uno_cppu")] unsafe extern "C" {}',
            'println!("cargo::rustc-link-lib=dylib=mergedlo");',
            'println!("cargo:rustc-link-lib=LibreOfficeKit");',
            'println!("cargo::rustc-link-arg=-Wl,-luno_cppu");',
            'println!("cargo::rustc-link-arg-bins=/DEFAULTLIB:mso.lib");',
            r'let dll = r"C:\bin\SoFFicEapp.DLL";', 'let bridge = "libuno_sal.so.3";',
            'let progid = "Excel.Application.16";', 'let bridge = "com.sun.star.ServiceManager";',
            'let endpoint = "https://api.cloudconvert.com/v2/jobs";',
            'let endpoint = "https://v2.convertapi.com/convert";',
            'reqwest::blocking::Client::new().post(endpoint);', 'TcpStream::connect(endpoint);',
            'include_bytes!("../../tests/replay/active.tsv");', 'use serde_json::Value;',
            '#[path = "../examples/eoc-test-host/process.rs"] mod probes;',
        ):
            with self.subTest(line=line):
                self.assertTrue(list(source_issues("build.rs", line)))

    def test_zip_comment_codec_is_not_a_test_host(self):
        source = "let record = serde_json::from_slice(comment)?;"
        self.assertEqual(list(source_issues(SHOW_CODEC, source)), [])
        self.assertTrue(list(source_issues("crates/eoc-worker/src/main.rs", source)))
        self.assertTrue(list(source_issues(SHOW_CODEC, "use eoc_test_host::Case;")))
        self.assertTrue(list(source_issues(SHOW_CODEC, 'include_bytes!("tests/replay/active.tsv");')))

    def test_command_line_may_use_json_but_not_start_programs_or_connect(self):
        self.assertEqual(list(source_issues(CLI + "strict.rs", "use serde_json::Value;")), [])
        self.assertTrue(list(source_issues("crates/eoc-cli/build.rs", "use serde_json::Value;")))
        for line in (
            "use eoc_test_host::Case;", "std::process::Command::new(path).spawn()",
            "TcpStream::connect(endpoint);", 'include_bytes!("../../tests/fixtures/entries/order.docx");',
        ):
            with self.subTest(line=line):
                self.assertTrue(list(source_issues(CLI + "main.rs", line)))

    def test_document_content_local_ipc_and_native_system_calls(self):
        for line in (
            '/* LoadLibraryW(file); */',
            'let name = "RUN_MACRO_POLICY";', 'let domain = "https://cloudconvert.com.example.org/";',
            'let namespace = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";',
            'let xml = r#"<entry value="Command::new()"/>"#;', 'let field = "Excel";',
            'let pair = UnixStream::pair()?;', 'use std::process::Stdio;',
            'thread::Builder::new().spawn(callback);', 'crate::Command::new(edit);',
            'use std::process::ExitCode; crate::Command::new(edit);',
            'GetNamedPipeClientProcessId(handle, pid);', '#[link(name="ole32")] unsafe extern "system" {}',
            'println!("cargo::rustc-link-lib=static=office_open_xml");',
            'let file = "libloki.so.1";', 'let file = "MSODBCSQL18.dll";',
        ):
            with self.subTest(line=line):
                self.assertEqual(list(source_issues("src/lib.rs", line)), [])
