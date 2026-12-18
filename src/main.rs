use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use rattle_arm::span::DiagStage;
use rattle_arm::target::Target;
use rattle_arm::{
    CompileOptions, build_executable, build_object_no_main, build_test_executable_filtered, cert,
    check_source_with_dir, compile_source, compile_source_no_main, fmt, lsp, project,
};

fn usage() -> &'static str {
    "rattlec — Rattle-ARM Verified Systems Language Compiler & Toolchain (ARM64 & x86-64)\n\
\n\
USAGE:\n\
  rattlec new   <name>                                         Scaffold a new Rattle-ARM project\n\
  rattlec check [<file.rt>] [--unproved] [--emit-cert <json>]  Verify contracts and types\n\
  rattlec build [<file.rt>] [-o <out>] [--target <triple>] [--obj] [--no-main] [-O|--opt|--release] [--unproved] [--emit-cert <json>]\n\
  rattlec run   [<file.rt>] [-O|--opt|--release] [--unproved] [--verbose]\n\
  rattlec test  [<file.rt>] [--filter <pattern>] [-O|--opt|--release] [--unproved] [--verbose]\n\
  rattlec fmt   [<files.rt>...] [--check]                      Format .rt source files\n\
  rattlec lsp                                                  Start Language Server (stdio JSON-RPC)\n\
  rattlec emit-mir [<file.rt>] [-O|--opt] [--unproved]         Print CFG MIR\n\
  rattlec emit-asm [<file.rt>] [--target <triple>] [--no-main] [-O|--opt] [--unproved]\n\
  rattlec targets                                              List supported target triples\n\
\n\
TARGETS:\n\
  aarch64-apple-darwin         macOS ARM64 (Apple Silicon)\n\
  aarch64-unknown-linux-gnu    Linux ARM64 (ELF)\n\
  x86_64-apple-darwin          macOS x86-64\n\
  x86_64-unknown-linux-gnu     Linux x86-64 (ELF)\n"
}

fn subcommand_usage(cmd: &str) -> Option<&'static str> {
    match cmd {
        "new" => Some("USAGE:\n  rattlec new <name>\n\nScaffold a new Rattle-ARM project.\n"),
        "check" => Some(
            "USAGE:\n  rattlec check [<file.rt>] [--unproved] [--emit-cert <json>]\n\nVerify contracts and types.\n",
        ),
        "build" => Some(
            "USAGE:\n  rattlec build [<file.rt>] [-o <out>] [--target <triple>] [--obj] [--no-main] [-O|--opt|--release] [--unproved] [--emit-cert <json>]\n\nBuild an executable or relocatable object file.\n",
        ),
        "run" => Some(
            "USAGE:\n  rattlec run [<file.rt>] [-O|--opt|--release] [--unproved] [--verbose]\n\nVerify, compile, and run a Rattle-ARM program.\n",
        ),
        "test" => Some(
            "USAGE:\n  rattlec test [<file.rt>] [--filter <pattern>] [-O|--opt|--release] [--unproved] [--verbose]\n\nVerify, compile, and run #[test] functions.\n",
        ),
        "fmt" => {
            Some("USAGE:\n  rattlec fmt [<files.rt>...] [--check]\n\nFormat .rt source files.\n")
        }
        "lsp" => Some("USAGE:\n  rattlec lsp\n\nStart Language Server (stdio JSON-RPC).\n"),
        "emit-mir" => Some(
            "USAGE:\n  rattlec emit-mir [<file.rt>] [-O|--opt] [--unproved]\n\nPrint CFG MIR.\n",
        ),
        "emit-asm" => Some(
            "USAGE:\n  rattlec emit-asm [<file.rt>] [--target <triple>] [--no-main] [-O|--opt] [--unproved]\n\nPrint generated assembly.\n",
        ),
        "targets" => Some("USAGE:\n  rattlec targets\n\nList supported target triples.\n"),
        _ => None,
    }
}

fn write_stdout(s: &str) -> Result<(), String> {
    let mut out = io::stdout().lock();
    match out.write_all(s.as_bytes()).and_then(|()| out.flush()) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        Err(e) => Err(format!("failed to write stdout: {e}")),
    }
}

fn main() -> ExitCode {
    match run_cli() {
        Ok(code) => code,
        Err(msg) => {
            eprintln!("{msg}");
            ExitCode::from(1)
        }
    }
}

fn run_cli() -> Result<ExitCode, String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || matches!(args[0].as_str(), "-h" | "--help" | "help") {
        write_stdout(usage())?;
        return Ok(ExitCode::SUCCESS);
    }
    if matches!(args[0].as_str(), "-V" | "--version" | "version") {
        println!("rattlec {}", env!("CARGO_PKG_VERSION"));
        return Ok(ExitCode::SUCCESS);
    }

    let cmd = args[0].as_str();
    match cmd {
        "targets" => {
            if args
                .get(1)
                .is_some_and(|a| matches!(a.as_str(), "-h" | "--help"))
            {
                write_stdout(subcommand_usage("targets").unwrap())?;
                return Ok(ExitCode::SUCCESS);
            }
            let host = Target::host().map(|t| t.triple()).unwrap_or("unknown");
            println!("Host target: {host}");
            println!("Supported targets:");
            for t in Target::ALL {
                println!("  - {}", t.triple());
            }
            return Ok(ExitCode::SUCCESS);
        }
        "lsp" => {
            if args
                .get(1)
                .is_some_and(|a| matches!(a.as_str(), "-h" | "--help"))
            {
                write_stdout(subcommand_usage("lsp").unwrap())?;
                return Ok(ExitCode::SUCCESS);
            }
            lsp::run_lsp()?;
            return Ok(ExitCode::SUCCESS);
        }
        "new" => {
            if args
                .get(1)
                .is_some_and(|a| matches!(a.as_str(), "-h" | "--help"))
            {
                write_stdout(subcommand_usage("new").unwrap())?;
                return Ok(ExitCode::SUCCESS);
            }
            let name = args
                .get(1)
                .ok_or_else(|| "missing project name: usage `rattlec new <name>`".to_string())?;
            let cwd = std::env::current_dir().map_err(|e| format!("failed to read cwd: {e}"))?;
            let created = project::scaffold_new_project(&cwd, name)?;
            println!(
                "Created Rattle-ARM project '{}' at {}",
                name,
                created.display()
            );
            println!("Next steps:");
            println!("  cd {name}");
            println!("  rattlec test");
            println!("  rattlec run");
            return Ok(ExitCode::SUCCESS);
        }
        "fmt" => {
            return run_fmt(&args[1..]);
        }
        _ => {}
    }

    let mut file: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut target_arg: Option<String> = None;
    let mut cert_path: Option<PathBuf> = None;
    let mut test_filter: Option<String> = None;
    let mut unproved = false;
    let mut optimize = false;
    let mut emit_obj = false;
    let mut no_main = false;
    let mut verbose = false;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "-o" | "--output" => {
                i += 1;
                if i >= args.len() {
                    return Err("missing value after -o/--output".to_string());
                }
                output = Some(PathBuf::from(&args[i]));
            }
            "--target" => {
                i += 1;
                if i >= args.len() {
                    return Err("missing value after --target".to_string());
                }
                target_arg = Some(args[i].clone());
            }
            "--emit-cert" => {
                i += 1;
                if i >= args.len() {
                    return Err("missing value after --emit-cert".to_string());
                }
                cert_path = Some(PathBuf::from(&args[i]));
            }
            "--filter" => {
                i += 1;
                if i >= args.len() {
                    return Err("missing value after --filter".to_string());
                }
                test_filter = Some(args[i].clone());
            }
            "--unproved" => unproved = true,
            "-O" | "--opt" | "--release" => optimize = true,
            "--obj" => emit_obj = true,
            "--no-main" => no_main = true,
            "-v" | "--verbose" => verbose = true,
            "-h" | "--help" => {
                write_stdout(subcommand_usage(cmd).unwrap_or_else(|| usage()))?;
                return Ok(ExitCode::SUCCESS);
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}'\n\n{}", usage()));
            }
            path => {
                if file.is_some() {
                    return Err(format!("unexpected extra positional argument '{path}'"));
                }
                file = Some(PathBuf::from(path));
            }
        }
        i += 1;
    }

    if test_filter.is_some() && cmd != "test" {
        return Err("'--filter' is only valid with 'rattlec test'".to_string());
    }

    // Resolve input file: explicit `.rt` path, or discover `rattle.toml` in current/parent directory
    let (file, project_cfg) = match file {
        Some(f) => {
            if f.is_dir() {
                let manifest = f.join("rattle.toml");
                let cfg = project::load_manifest(&manifest)?;
                let entry = cfg.root_dir.join(&cfg.entry);
                (entry, Some(cfg))
            } else {
                (f, None)
            }
        }
        None => {
            let cwd = std::env::current_dir().map_err(|e| format!("failed to read cwd: {e}"))?;
            let cfg = project::discover_project(&cwd).ok_or_else(|| {
                format!(
                    "missing input .rt source file and no rattle.toml found\n\n{}",
                    usage()
                )
            })?;
            let entry = cfg.root_dir.join(&cfg.entry);
            (entry, Some(cfg))
        }
    };

    if let Some(ref pcfg) = project_cfg
        && pcfg.opt
    {
        optimize = true;
    }

    let source = std::fs::read_to_string(&file)
        .map_err(|e| format!("failed to read '{}': {e}", file.display()))?;
    let filename = file.to_string_lossy().to_string();
    let base_dir = file.parent().map(Path::to_path_buf);

    let target = match target_arg {
        Some(t) => Target::parse(&t)?,
        None => Target::host()?,
    };
    let opts = CompileOptions {
        target,
        unproved,
        optimize,
        base_dir: base_dir.clone(),
    };

    match cmd {
        "check" => {
            let (_, report) = match check_source_with_dir(&source, base_dir.as_deref(), unproved) {
                Ok(res) => res,
                Err(d) => {
                    let rendered = d.render(&filename, &source);
                    if d.stage == DiagStage::Verifier
                        && let Some(cp) = cert_path
                    {
                        let json = cert::render_unprovable_certificate_json(
                            &filename, &source, target, &rendered,
                        );
                        let _ = std::fs::write(&cp, json);
                    }
                    return Err(rendered);
                }
            };
            if let Some(rep) = report {
                write_stdout(&rep.render())?;
                if let Some(cp) = cert_path {
                    let json = cert::render_certificate_json(&filename, &source, target, &rep);
                    std::fs::write(&cp, json).map_err(|e| {
                        format!("failed to write certificate '{}': {e}", cp.display())
                    })?;
                    println!("Wrote verification certificate -> {}", cp.display());
                }
            } else {
                println!("Type-check succeeded (proofs skipped via --unproved).");
                if let Some(cp) = cert_path {
                    let json = cert::render_unproved_certificate_json(&filename, &source, target);
                    std::fs::write(&cp, json).map_err(|e| {
                        format!("failed to write certificate '{}': {e}", cp.display())
                    })?;
                    println!("Wrote verification certificate -> {}", cp.display());
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        "emit-mir" => {
            let artifact =
                compile_source(&source, &opts).map_err(|d| d.render(&filename, &source))?;
            write_stdout(&artifact.cfg.dump())?;
            Ok(ExitCode::SUCCESS)
        }
        "emit-asm" => {
            let artifact = if no_main {
                compile_source_no_main(&source, &opts)
            } else {
                compile_source(&source, &opts)
            }
            .map_err(|d| d.render(&filename, &source))?;
            write_stdout(&artifact.assembly)?;
            Ok(ExitCode::SUCCESS)
        }
        "build" => {
            if no_main && !emit_obj {
                return Err("'--no-main' requires '--obj' when using 'rattlec build'".to_string());
            }
            let out_path = output.unwrap_or_else(|| {
                let stem = project_cfg
                    .as_ref()
                    .map(|p| p.name.as_str())
                    .or_else(|| file.file_stem().and_then(|s| s.to_str()))
                    .unwrap_or("a.out");
                if emit_obj {
                    PathBuf::from(format!("{stem}.o"))
                } else {
                    PathBuf::from(stem)
                }
            });
            let build_res = if no_main {
                build_object_no_main(&source, &out_path, &opts)
            } else {
                build_executable(&source, &out_path, &opts, emit_obj)
            };
            let artifact = match build_res {
                Ok(a) => a,
                Err(d) => {
                    let rendered = d.render(&filename, &source);
                    if d.stage == DiagStage::Verifier
                        && let Some(cp) = cert_path
                    {
                        let json = cert::render_unprovable_certificate_json(
                            &filename, &source, target, &rendered,
                        );
                        let _ = std::fs::write(&cp, json);
                    }
                    return Err(rendered);
                }
            };
            if let Some(rep) = &artifact.report {
                write_stdout(&rep.render())?;
                if let Some(cp) = cert_path {
                    let json = cert::render_certificate_json(&filename, &source, target, rep);
                    std::fs::write(&cp, json).map_err(|e| {
                        format!("failed to write certificate '{}': {e}", cp.display())
                    })?;
                    println!("Wrote verification certificate -> {}", cp.display());
                }
            } else if let Some(cp) = cert_path {
                let json = cert::render_unproved_certificate_json(&filename, &source, target);
                std::fs::write(&cp, json)
                    .map_err(|e| format!("failed to write certificate '{}': {e}", cp.display()))?;
                println!("Wrote verification certificate -> {}", cp.display());
            }
            println!(
                "Built {} for {} -> {}",
                if emit_obj { "object" } else { "executable" },
                target.triple(),
                out_path.display()
            );
            Ok(ExitCode::SUCCESS)
        }
        "run" => {
            let host = Target::host()?;
            let run_opts = CompileOptions {
                target: host,
                unproved,
                optimize,
                base_dir,
            };
            let exe_path = std::env::temp_dir().join(format!(
                "rattle_run_{}_{}",
                std::process::id(),
                file.file_stem().and_then(|s| s.to_str()).unwrap_or("prog")
            ));
            let artifact = build_executable(&source, &exe_path, &run_opts, false)
                .map_err(|d| d.render(&filename, &source))?;
            if verbose && let Some(rep) = artifact.report {
                eprint!("{}", rep.render());
            }
            let status = Command::new(&exe_path).status().map_err(|e| {
                let _ = std::fs::remove_file(&exe_path);
                format!("failed to execute '{}': {e}", exe_path.display())
            })?;
            let _ = std::fs::remove_file(&exe_path);
            let code = status.code().unwrap_or(1) as u8;
            Ok(ExitCode::from(code))
        }
        "test" => {
            let host = Target::host()?;
            let test_opts = CompileOptions {
                target: host,
                unproved,
                optimize,
                base_dir,
            };
            let exe_path = std::env::temp_dir().join(format!(
                "rattle_test_{}_{}",
                std::process::id(),
                file.file_stem().and_then(|s| s.to_str()).unwrap_or("suite")
            ));
            let artifact = build_test_executable_filtered(
                &source,
                &exe_path,
                &test_opts,
                test_filter.as_deref(),
            )
            .map_err(|d| d.render(&filename, &source))?;
            if verbose && let Some(rep) = artifact.report {
                eprint!("{}", rep.render());
            }
            let total_tests = artifact.mir.test_fns.len();
            let matched_tests = artifact
                .mir
                .test_fns
                .iter()
                .filter(|&&fid| {
                    test_filter
                        .as_deref()
                        .is_none_or(|pat| artifact.mir.functions[fid].name.contains(pat))
                })
                .count();
            if matched_tests == 0 {
                let _ = std::fs::remove_file(&exe_path);
                if let Some(pat) = &test_filter {
                    println!(
                        "running 0 tests (filter '{pat}' matched 0 of {total_tests} tests)\n\ntest result: ok. 0 passed; 0 failed"
                    );
                } else {
                    println!("running 0 tests\n\ntest result: ok. 0 passed; 0 failed");
                }
                return Ok(ExitCode::SUCCESS);
            }
            let status = Command::new(&exe_path).status().map_err(|e| {
                let _ = std::fs::remove_file(&exe_path);
                format!(
                    "failed to execute test runner '{}': {e}",
                    exe_path.display()
                )
            })?;
            let _ = std::fs::remove_file(&exe_path);
            let code = status.code().unwrap_or(1) as u8;
            Ok(ExitCode::from(code))
        }
        other => Err(format!("unknown subcommand '{other}'\n\n{}", usage())),
    }
}

fn run_fmt(args: &[String]) -> Result<ExitCode, String> {
    let mut check_only = false;
    let mut files = Vec::new();
    for a in args {
        match a.as_str() {
            "--check" => check_only = true,
            "-h" | "--help" => {
                write_stdout(subcommand_usage("fmt").unwrap())?;
                return Ok(ExitCode::SUCCESS);
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'rattlec fmt'"));
            }
            path => files.push(PathBuf::from(path)),
        }
    }

    if files.is_empty() {
        let cwd = std::env::current_dir().map_err(|e| format!("failed to read cwd: {e}"))?;
        if let Some(pcfg) = project::discover_project(&cwd) {
            collect_rt_files(&pcfg.root_dir.join("src"), &mut files);
        } else {
            return Err("no .rt files specified and no rattle.toml project found".to_string());
        }
    }

    let mut unformatted = Vec::new();
    for path in files {
        let src = std::fs::read_to_string(&path)
            .map_err(|e| format!("failed to read '{}': {e}", path.display()))?;
        let fname = path.to_string_lossy().to_string();
        let formatted = fmt::format_source(&src).map_err(|d| d.render(&fname, &src))?;
        if formatted != src {
            if check_only {
                unformatted.push(path);
            } else {
                std::fs::write(&path, formatted)
                    .map_err(|e| format!("failed to write '{}': {e}", path.display()))?;
                println!("formatted {}", path.display());
            }
        }
    }

    if check_only && !unformatted.is_empty() {
        for p in unformatted {
            eprintln!("unformatted: {}", p.display());
        }
        return Ok(ExitCode::from(1));
    }
    Ok(ExitCode::SUCCESS)
}

fn collect_rt_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for p in paths {
        if p.is_dir() {
            collect_rt_files(&p, out);
        } else if p.extension().is_some_and(|e| e == "rt") {
            out.push(p);
        }
    }
}
