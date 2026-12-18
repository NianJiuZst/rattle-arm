use std::path::PathBuf;
use std::process::{Command, ExitCode};

use rattle_arm::target::Target;
use rattle_arm::{CompileOptions, build_executable, check_source, compile_source};

fn usage() -> &'static str {
    "rattlec — Rattle-ARM Verified Systems Language Compiler (ARM64 & x86-64)\n\
\n\
USAGE:\n\
  rattlec check <file.rt> [--unproved]\n\
  rattlec build <file.rt> [-o <out>] [--target <triple>] [--obj] [--unproved]\n\
  rattlec run   <file.rt> [--unproved] [--verbose]\n\
  rattlec emit-mir <file.rt> [--unproved]\n\
  rattlec emit-asm <file.rt> [--target <triple>] [--unproved]\n\
  rattlec targets\n\
\n\
TARGETS:\n\
  aarch64-apple-darwin         macOS ARM64 (Apple Silicon)\n\
  aarch64-unknown-linux-gnu    Linux ARM64 (ELF)\n\
  x86_64-apple-darwin          macOS x86-64\n\
  x86_64-unknown-linux-gnu     Linux x86-64 (ELF)\n"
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
        print!("{}", usage());
        return Ok(ExitCode::SUCCESS);
    }

    let cmd = args[0].as_str();
    if cmd == "targets" {
        let host = Target::host().map(|t| t.triple()).unwrap_or("unknown");
        println!("Host target: {host}");
        println!("Supported targets:");
        for t in Target::ALL {
            println!("  - {}", t.triple());
        }
        return Ok(ExitCode::SUCCESS);
    }

    let mut file: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut target_arg: Option<String> = None;
    let mut unproved = false;
    let mut emit_obj = false;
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
            "--unproved" => unproved = true,
            "--obj" => emit_obj = true,
            "-v" | "--verbose" => verbose = true,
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

    let file = file.ok_or_else(|| format!("missing input .rt source file\n\n{}", usage()))?;
    let source = std::fs::read_to_string(&file)
        .map_err(|e| format!("failed to read '{}': {e}", file.display()))?;
    let filename = file.to_string_lossy().to_string();

    let target = match target_arg {
        Some(t) => Target::parse(&t)?,
        None => Target::host()?,
    };
    let opts = CompileOptions { target, unproved };

    match cmd {
        "check" => {
            let (_, report) =
                check_source(&source, unproved).map_err(|d| d.render(&filename, &source))?;
            if let Some(rep) = report {
                print!("{}", rep.render());
            } else {
                println!("Type-check succeeded (proofs skipped via --unproved).");
            }
            Ok(ExitCode::SUCCESS)
        }
        "emit-mir" => {
            let artifact =
                compile_source(&source, &opts).map_err(|d| d.render(&filename, &source))?;
            print!("{}", artifact.cfg.dump());
            Ok(ExitCode::SUCCESS)
        }
        "emit-asm" => {
            let artifact =
                compile_source(&source, &opts).map_err(|d| d.render(&filename, &source))?;
            print!("{}", artifact.assembly);
            Ok(ExitCode::SUCCESS)
        }
        "build" => {
            let out_path = output.unwrap_or_else(|| {
                let stem = file.file_stem().and_then(|s| s.to_str()).unwrap_or("a.out");
                if emit_obj {
                    PathBuf::from(format!("{stem}.o"))
                } else {
                    PathBuf::from(stem)
                }
            });
            let artifact = build_executable(&source, &out_path, &opts, emit_obj)
                .map_err(|d| d.render(&filename, &source))?;
            if let Some(rep) = artifact.report {
                print!("{}", rep.render());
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
        other => Err(format!("unknown subcommand '{other}'\n\n{}", usage())),
    }
}
