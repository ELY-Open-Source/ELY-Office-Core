//! Builds the libraries with Cargo and real clients with the C toolchain of the system.
#![allow(dead_code)]

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::OnceLock;

const CRATE: &str = env!("CARGO_MANIFEST_DIR");

#[derive(Clone, Copy, PartialEq)]
pub enum Language {
    C,
    Cpp,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Link {
    None,
    Static,
    Dynamic,
}

pub struct Builds {
    pub static_library: PathBuf,
    pub dynamic_library: PathBuf,
    /// The import library on Windows, the dynamic library elsewhere.
    pub import_library: PathBuf,
    pub worker: PathBuf,
}

/// The libraries and the worker of this build, located through the messages of Cargo.
pub fn builds() -> &'static Builds {
    static BUILDS: OnceLock<Builds> = OnceLock::new();
    BUILDS.get_or_init(|| {
        let mut command = Command::new(env!("CARGO"));
        command.current_dir(CRATE).args([
            "build",
            "--frozen",
            "-p",
            "eoc-ffi",
            "-p",
            "eoc-worker",
            "--lib",
            "--bins",
            "--message-format=json",
        ]);
        // An own folder, so that the worker other tests run keeps their features.
        command.args([
            "--profile",
            if cfg!(debug_assertions) {
                "clients"
            } else {
                "release"
            },
        ]);
        let result = command.stderr(Stdio::inherit()).output().unwrap();
        assert!(result.status.success());
        let mut files = Vec::new();
        let mut worker = None;
        for line in String::from_utf8(result.stdout).unwrap().lines() {
            let message: serde_json::Value = serde_json::from_str(line).unwrap();
            if message["reason"] != "compiler-artifact" {
                continue;
            }
            if message["target"]["name"] == "eoc_ffi" {
                let names = message["filenames"].as_array().unwrap();
                files.extend(
                    names
                        .iter()
                        .map(|name| PathBuf::from(name.as_str().unwrap())),
                );
            } else if message["target"]["name"] == "eoc-worker"
                && let Some(path) = message["executable"].as_str()
            {
                worker = Some(PathBuf::from(path));
            }
        }
        let find = |suffix: &str| {
            files
                .iter()
                .find(|path| path.to_str().unwrap().ends_with(suffix))
                .cloned()
                .unwrap_or_else(|| panic!("{suffix} is not among {files:?}"))
        };
        let (archive, library, import) = if cfg!(windows) {
            ("eoc_ffi.lib", "eoc_ffi.dll", "eoc_ffi.dll.lib")
        } else if cfg!(target_os = "macos") {
            ("libeoc_ffi.a", "libeoc_ffi.dylib", "libeoc_ffi.dylib")
        } else {
            ("libeoc_ffi.a", "libeoc_ffi.so", "libeoc_ffi.so")
        };
        Builds {
            static_library: find(archive),
            dynamic_library: find(library),
            import_library: find(import),
            worker: worker.unwrap(),
        }
    })
}

/// An empty directory of this test process, beside it so that clients start from the same disk.
pub fn scratch(name: &str) -> PathBuf {
    let folder = std::env::current_exe()
        .unwrap()
        .with_file_name(format!("eoc-ffi-{}-{name}", std::process::id()));
    if folder.exists() {
        fs::remove_dir_all(&folder).unwrap();
    }
    fs::create_dir_all(&folder).unwrap();
    folder
}

/// The environment of the x64 tools of the newest Visual Studio.
#[cfg(windows)]
fn tool(name: &str) -> Command {
    static VARIABLES: OnceLock<Vec<(String, String)>> = OnceLock::new();
    let variables = VARIABLES.get_or_init(|| {
        let programs = std::env::var("ProgramFiles(x86)").unwrap();
        let locator = Path::new(&programs).join("Microsoft Visual Studio/Installer/vswhere.exe");
        let found = Command::new(locator)
            .args([
                "-latest",
                "-products",
                "*",
                "-property",
                "installationPath",
                "-utf8",
            ])
            .args([
                "-requires",
                "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
            ])
            .output()
            .unwrap();
        let root = String::from_utf8(found.stdout).unwrap();
        let setup = Path::new(root.trim()).join("VC/Auxiliary/Build/vcvars64.bat");
        assert!(setup.is_file(), "{setup:?}");
        let folder = scratch("tools");
        let script = folder.join("tools.bat");
        fs::write(
            &script,
            format!("@call \"{}\" >nul\r\n@set\r\n", setup.display()),
        )
        .unwrap();
        let listed = Command::new("cmd").arg("/c").arg(script).output().unwrap();
        fs::remove_dir_all(folder).unwrap();
        String::from_utf8_lossy(&listed.stdout)
            .lines()
            .filter_map(|line| line.split_once('='))
            .map(|(key, value)| (key.to_owned(), value.to_owned()))
            .collect()
    });
    let path = variables
        .iter()
        .find_map(|(key, value)| key.eq_ignore_ascii_case("path").then_some(value))
        .unwrap();
    let program = std::env::split_paths(path)
        .map(|folder| folder.join(name).with_extension("exe"))
        .find(|file| file.is_file())
        .unwrap_or_else(|| panic!("{name} is not installed"));
    let mut command = Command::new(program);
    command.envs(variables.iter().map(|(key, value)| (key, value)));
    command
}

fn checked(command: &mut Command) -> Output {
    let result = command.output().unwrap();
    assert!(
        result.status.success(),
        "{command:?} {}\n{}\n{}",
        result.status,
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    result
}

/// The compiler run for one client. `include` is relative to the crate.
#[cfg(windows)]
fn compiler(
    folder: &Path,
    source: &Path,
    include: &str,
    language: Language,
    link: Link,
) -> (Command, PathBuf) {
    let program = folder
        .join(source.file_stem().unwrap())
        .with_extension("exe");
    let mut command = tool("cl");
    command
        .current_dir(folder)
        .args(["/nologo", "/W4", "/WX", "/MD", "/utf-8"]);
    match language {
        Language::C => command.arg("/std:c11"),
        Language::Cpp => command.args(["/std:c++17", "/EHsc"]),
    };
    command.arg("/I").arg(Path::new(CRATE).join(include));
    if link == Link::Dynamic {
        command.arg("/DEOC_DYNAMIC");
    }
    command
        .arg(source)
        .arg(format!("/Fe:{}", program.display()))
        .arg("/link");
    match link {
        Link::None => {}
        Link::Static => {
            command.arg(&builds().static_library).args([
                "advapi32.lib",
                "bcrypt.lib",
                "dbghelp.lib",
                "kernel32.lib",
                "ntdll.lib",
                "userenv.lib",
                "ws2_32.lib",
            ]);
        }
        Link::Dynamic => {
            command.arg(&builds().import_library);
        }
    }
    (command, program)
}

#[cfg(unix)]
fn compiler(
    folder: &Path,
    source: &Path,
    include: &str,
    language: Language,
    link: Link,
) -> (Command, PathBuf) {
    let program = folder.join(source.file_stem().unwrap());
    let (name, standard) = match language {
        Language::C => ("cc", "-std=c11"),
        Language::Cpp => ("c++", "-std=c++17"),
    };
    let mut command = Command::new(name);
    command
        .current_dir(folder)
        .args([
            standard,
            "-D_GNU_SOURCE",
            "-Wall",
            "-Wextra",
            "-Werror",
            "-pthread",
            "-I",
        ])
        .arg(Path::new(CRATE).join(include));
    if link == Link::Dynamic {
        command.arg("-DEOC_DYNAMIC");
    }
    command.arg(source).arg("-o").arg(&program);
    match link {
        Link::None => {}
        Link::Static => {
            command.arg(&builds().static_library).args(["-lm", "-ldl"]);
        }
        Link::Dynamic => {
            let library = &builds().import_library;
            let folder = library.parent().unwrap().display();
            command.arg(library).arg(format!("-Wl,-rpath,{folder}"));
        }
    }
    (command, program)
}

pub fn compile(
    folder: &Path,
    source: &Path,
    include: &str,
    language: Language,
    link: Link,
) -> PathBuf {
    let (mut command, program) = compiler(folder, source, include, language, link);
    checked(&mut command);
    if cfg!(windows) && link == Link::Dynamic {
        fs::copy(&builds().dynamic_library, folder.join("eoc_ffi.dll")).unwrap();
    }
    program
}

/// What the compiler prints when it rejects a client.
pub fn rejected(folder: &Path, source: &Path, include: &str, language: Language) -> String {
    let (mut command, _) = compiler(folder, source, include, language, Link::None);
    let result = command.output().unwrap();
    assert!(!result.status.success());
    String::from_utf8_lossy(&[result.stdout, result.stderr].concat()).into_owned()
}

pub fn run(program: &Path, arguments: &[&Path]) -> Output {
    Command::new(program).args(arguments).output().unwrap()
}

/// The standard output of a client that must succeed.
pub fn output(program: &Path, arguments: &[&Path]) -> String {
    let result = checked(Command::new(program).args(arguments));
    String::from_utf8(result.stdout).unwrap().replace('\r', "")
}

/// Exported names of a dynamic library, or public definitions in a static one.
#[cfg(windows)]
pub fn exports(library: &Path, archive: bool) -> BTreeSet<String> {
    let mut command = tool("dumpbin");
    command
        .arg("/nologo")
        .arg(if archive { "/symbols" } else { "/exports" })
        .arg(library);
    let listed = checked(&mut command);
    let text = String::from_utf8_lossy(&listed.stdout).into_owned();
    if archive {
        // 00A 00000000 SECT4  notype ()    External     | eoc_version
        return text
            .lines()
            .filter(|line| line.contains(" SECT") && line.contains(" External "))
            .filter_map(|line| line.split_once("| "))
            .filter_map(|(_, name)| name.split_whitespace().next())
            .map(str::to_owned)
            .collect();
    }
    // ordinal hint RVA name, until the blank line before the summary.
    text.lines()
        .skip_while(|line| !line.contains("ordinal hint"))
        .skip(2)
        .take_while(|line| !line.trim().is_empty())
        .map(|line| line.split_whitespace().nth(3).unwrap().to_owned())
        .collect()
}

#[cfg(unix)]
pub fn exports(library: &Path, archive: bool) -> BTreeSet<String> {
    let mut command = Command::new("nm");
    command.arg("-g");
    if cfg!(target_os = "macos") {
        // The standard library carries bitcode of a newer LLVM than Apple's reader accepts.
        command.arg("--no-llvm-bc");
    } else if !archive {
        command.arg("-D");
    }
    let listed = checked(command.arg(library));
    String::from_utf8_lossy(&listed.stdout)
        .lines()
        .filter_map(|line| {
            let parts: Vec<_> = line.split_whitespace().collect();
            (parts.len() == 3 && parts[1] == "T").then(|| {
                let name = parts[2];
                name.strip_prefix('_')
                    .filter(|_| cfg!(target_os = "macos"))
                    .unwrap_or(name)
                    .to_owned()
            })
        })
        .collect()
}
