use std::process;

use elisp_autofmt::defs::FmtDefs;
use elisp_autofmt::{FmtConfig, FmtStyle};

fn print_usage() {
    eprintln!("Usage: elisp-autofmt [OPTIONS] [FILES...]");
    eprintln!();
    eprintln!("Options:");
    eprintln!("  --fmt-defs-dir DIR        Directory for definition files");
    eprintln!("  --fmt-defs FILES          PATH_SEPARATOR-delimited definition filenames");
    eprintln!("  --fmt-style native|fixed  Formatting style (default: native)");
    eprintln!("  --quiet                   Suppress status messages");
    eprintln!("  --fmt-trailing-parens     Each closing paren on its own line");
    eprintln!("  --fmt-quoted N            Format quoted S-expressions (default: 1)");
    eprintln!("  --fmt-fill-column N       Maximum line width (default: 99, 0 disables)");
    eprintln!("  --fmt-empty-lines N       Maximum consecutive blank lines (default: 2)");
    eprintln!("  --fmt-line-range S:E      Line range to format (1-based, inclusive)");
    eprintln!("  --stdin                   Read from stdin");
    eprintln!("  --stdout                  Write to stdout");
    eprintln!("  --use-diff-range          Output diff range (requires --stdin --stdout)");
    eprintln!("  --exit-code N             Exit code on success (default: 0)");
}

struct Args {
    fmt_defs_dir: String,
    fmt_defs: String,
    fmt_style: String,
    use_quiet: bool,
    fmt_use_trailing_parens: bool,
    fmt_use_quoted: i32,
    fmt_fill_column: i32,
    fmt_empty_lines: u32,
    fmt_line_range: String,
    use_stdin: bool,
    use_stdout: bool,
    use_diff_range: bool,
    exit_code: i32,
    files: Vec<String>,
}

impl Args {
    fn parse() -> Result<Self, String> {
        /// Read the next argument as a value for `flag`, or return an error.
        fn next_str<'a>(argv: &'a [String], i: &mut usize, flag: &str) -> Result<&'a str, String> {
            *i += 1;
            argv.get(*i)
                .map(String::as_str)
                .ok_or_else(|| format!("{flag} requires a value"))
        }

        /// Read the next argument as a parsed integer for `flag`, or return an error.
        fn next_int<T: std::str::FromStr>(
            argv: &[String],
            i: &mut usize,
            flag: &str,
        ) -> Result<T, String> {
            let s = next_str(argv, i, flag)?;
            s.parse::<T>()
                .map_err(|_| format!("{flag}: invalid number {s:?}"))
        }

        let mut args = Self {
            fmt_defs_dir: String::new(),
            fmt_defs: String::new(),
            fmt_style: "native".to_string(),
            use_quiet: false,
            fmt_use_trailing_parens: false,
            fmt_use_quoted: 1,
            fmt_fill_column: 99,
            fmt_empty_lines: 2,
            fmt_line_range: "0:0".to_string(),
            use_stdin: false,
            use_stdout: false,
            use_diff_range: false,
            exit_code: 0,
            files: Vec::new(),
        };

        // Pre-process: split "--key=value" into "--key" "value",
        // only when the key portion is [a-zA-Z0-9_-]+.
        let argv: Vec<String> = std::env::args()
            .skip(1)
            .flat_map(|a| {
                if let Some(rest) = a.strip_prefix("--")
                    && let Some(eq) = rest.find('=')
                    && eq > 0
                    && rest[..eq]
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                {
                    return vec![a[..eq + 2].to_string(), rest[eq + 1..].to_string()];
                }
                vec![a]
            })
            .collect();
        let mut i = 0;

        // Check for --gen-defs first (special mode).
        if let Some(pos) = argv.iter().position(|a| a == "--gen-defs") {
            gen_defs(&argv[pos + 1..]);
            process::exit(0);
        }

        while i < argv.len() {
            let arg = &argv[i];
            match arg.as_str() {
                "--fmt-defs-dir" => {
                    args.fmt_defs_dir = next_str(&argv, &mut i, "--fmt-defs-dir")?.to_string();
                }
                "--fmt-defs" => {
                    args.fmt_defs = next_str(&argv, &mut i, "--fmt-defs")?.to_string();
                }
                "--fmt-style" => {
                    let val = next_str(&argv, &mut i, "--fmt-style")?;
                    match val {
                        "native" | "fixed" => args.fmt_style = val.to_string(),
                        _ => {
                            return Err(format!(
                                "--fmt-style: expected \"native\" or \"fixed\", got {val:?}"
                            ));
                        }
                    }
                }
                "--quiet" => {
                    args.use_quiet = true;
                }
                "--fmt-trailing-parens" => {
                    args.fmt_use_trailing_parens = true;
                }
                "--fmt-quoted" => {
                    args.fmt_use_quoted = next_int(&argv, &mut i, "--fmt-quoted")?;
                }
                "--fmt-fill-column" => {
                    args.fmt_fill_column = next_int(&argv, &mut i, "--fmt-fill-column")?;
                }
                "--fmt-empty-lines" => {
                    args.fmt_empty_lines = next_int(&argv, &mut i, "--fmt-empty-lines")?;
                }
                "--fmt-line-range" => {
                    args.fmt_line_range = next_str(&argv, &mut i, "--fmt-line-range")?.to_string();
                }
                "--parallel-jobs" => {
                    // Accepted for compatibility (single-threaded port), value is ignored.
                    next_str(&argv, &mut i, "--parallel-jobs")?;
                }
                "--stdin" => {
                    args.use_stdin = true;
                }
                "--stdout" => {
                    args.use_stdout = true;
                }
                "--use-diff-range" => {
                    args.use_diff_range = true;
                }
                "--exit-code" => {
                    args.exit_code = next_int(&argv, &mut i, "--exit-code")?;
                }
                "--help" | "-h" => {
                    print_usage();
                    process::exit(0);
                }
                _ if arg.starts_with('-') => {
                    return Err(format!("unknown option {arg:?}"));
                }
                _ => {
                    args.files.push(arg.clone());
                }
            }
            i += 1;
        }

        Ok(args)
    }
}

fn gen_defs(rest: &[String]) {
    use serde_json::{Map, Value, json};

    let mut i = 0;
    while i + 1 < rest.len() {
        let file_input = &rest[i];
        let file_output = &rest[i + 1];
        i += 2;

        let mut defs = FmtDefs::new();

        let input_buf = match std::fs::read_to_string(file_input) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("Error reading {file_input:?}: {e}");
                continue;
            }
        };

        let (_first_line, tree, root_sexp_index) = match elisp_autofmt::parse::parse_file(input_buf)
        {
            Ok(v) => v,
            Err(e) => {
                eprintln!("Error parsing {file_input:?}: {e}");
                continue;
            }
        };

        elisp_autofmt::rules::parse_local_defs(&tree, &mut defs, root_sexp_index);

        // Build JSON via serde_json for proper escaping.
        let mut functions = Map::new();

        // Sort keys for deterministic output.
        let mut keys: Vec<&String> = defs.fn_arity.keys().collect();
        keys.sort();

        for key in keys {
            let val = &defs.fn_arity[key];
            let symbol_type = match val.symbol_type {
                elisp_autofmt::defs::SymbolType::Func => "func",
                elisp_autofmt::defs::SymbolType::Macro => "macro",
                elisp_autofmt::defs::SymbolType::Special => "special",
            };
            let nargs_max: Value = match &val.nargs_max {
                elisp_autofmt::defs::NargsMax::Count(n) => json!(n),
                elisp_autofmt::defs::NargsMax::Many => json!("many"),
                elisp_autofmt::defs::NargsMax::Unevalled => json!("unevalled"),
            };
            let hints = val
                .hints
                .as_ref()
                .map_or(Value::Null, fn_arity_hints_to_json);
            functions.insert(
                key.clone(),
                json!([symbol_type, val.nargs_min, nargs_max, hints]),
            );
        }

        let root = json!({ "functions": functions });
        let out = serde_json::to_string_pretty(&root).unwrap_or_else(|e| {
            eprintln!("Error serializing JSON for {file_output:?}: {e}");
            String::new()
        });

        if let Err(e) = std::fs::write(file_output, out + "\n") {
            eprintln!("Error writing {file_output:?}: {e}");
        }
    }
}

fn fn_arity_hints_to_json(hints: &elisp_autofmt::defs::FnArityHints) -> serde_json::Value {
    use serde_json::{Map, Value, json};
    let mut m = Map::new();

    if let Some(ref indent) = hints.indent {
        match indent {
            elisp_autofmt::hints::IndentValue::Int(n) => {
                m.insert("indent".to_string(), json!(n));
            }
            elisp_autofmt::hints::IndentValue::Defun => {
                m.insert("indent".to_string(), json!("defun"));
            }
            elisp_autofmt::hints::IndentValue::FnRef(s) => {
                m.insert("indent".to_string(), json!(s));
            }
        }
    }
    if let Some(ref ds) = hints.doc_string {
        match ds {
            elisp_autofmt::hints::DocStringValue::Int(n) => {
                m.insert("doc-string".to_string(), json!(n));
            }
            elisp_autofmt::hints::DocStringValue::FnRef(s) => {
                m.insert("doc-string".to_string(), json!(s));
            }
        }
    }

    Value::Object(m)
}

fn main() {
    let args = match Args::parse() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("elisp-autofmt: {e}");
            process::exit(1);
        }
    };

    // Validate arguments.
    if args.use_stdin && args.use_stdout {
        if !args.files.is_empty() {
            eprintln!(
                "The '--files' argument cannot be used when both stdin and stdout are used {:?}",
                args.files
            );
            process::exit(1);
        }
    } else if args.use_stdin || args.use_stdout {
        if args.files.len() != 1 {
            eprintln!(
                "The '--stdin' & '--stdout' arguments are limited to a single file {:?}",
                args.files
            );
            process::exit(1);
        }
    } else if args.files.is_empty() {
        eprintln!("No files passed in, pass in files or use both '--stdin' & '--stdout'");
        process::exit(1);
    }

    if args.use_diff_range && !(args.use_stdin && args.use_stdout) {
        eprintln!("'--use-diff-range' can only be used with both '--stdin' & '--stdout'");
        process::exit(1);
    }

    // Parse line range.
    let line_range: Option<(u32, u32)> = if args.fmt_line_range.contains(':') {
        let parts: Vec<&str> = args.fmt_line_range.splitn(2, ':').collect();
        if let (Ok(a), Ok(b)) = (parts[0].parse::<i32>(), parts[1].parse::<i32>()) {
            let a = a - 1;
            let b = b - 1;
            if a > b {
                eprintln!(
                    "The argument '--fmt-line-range' found the start line was larger than the end"
                );
                process::exit(1);
            }
            if a == -1 && b == -1 {
                None
            } else {
                Some((a.max(0) as u32, b.max(0) as u32))
            }
        } else {
            eprintln!("The argument '--fmt-line-range' could not interpret numbers");
            process::exit(1);
        }
    } else {
        None
    };

    // Load definitions.
    let mut defs_orig = FmtDefs::new();
    if !args.fmt_defs.is_empty() {
        // Python uses os.pathsep (':' on Unix, ';' on Windows) to split,
        // and os.sep ('/' on Unix) to test if a path is absolute.
        let pathsep = if cfg!(windows) { ';' } else { ':' };
        let paths = args.fmt_defs.split(pathsep).map(|filename| {
            if filename.contains(std::path::MAIN_SEPARATOR) {
                filename.to_string()
            } else {
                std::path::Path::new(&args.fmt_defs_dir)
                    .join(filename)
                    .to_string_lossy()
                    .to_string()
            }
        });
        defs_orig.from_json_files(paths);
    }

    let mut count_files_error = 0u32;
    let mut count_files_total = 0u32;

    let files: Vec<String> = if args.files.is_empty() {
        vec![String::new()]
    } else {
        args.files.clone()
    };

    for (i, filepath) in files.iter().enumerate() {
        let defs = if i + 1 == files.len() {
            // Last (or only) file: take the original to avoid a final clone.
            std::mem::take(&mut defs_orig)
        } else {
            defs_orig.clone()
        };

        if !args.use_quiet && !args.use_stdout && !filepath.is_empty() {
            println!("{filepath}");
        }

        let mut cfg = FmtConfig {
            style: FmtStyle {
                use_native: args.fmt_style == "native",
            },
            use_trailing_parens: args.fmt_use_trailing_parens,
            use_quoted: args.fmt_use_quoted != 0,
            use_wrap: args.fmt_fill_column > 0,
            fill_column: args.fmt_fill_column.max(0) as u32,
            empty_lines: args.fmt_empty_lines,
            defs,
        };

        match elisp_autofmt::format_file(
            filepath,
            &mut cfg,
            line_range,
            args.use_stdin,
            args.use_stdout,
            args.use_diff_range,
        ) {
            Ok(()) => {}
            Err(e) => {
                if filepath.is_empty() {
                    eprintln!("Error: {e}");
                } else {
                    eprintln!("Error: {e} in {filepath}");
                }
                count_files_error += 1;
            }
        }

        count_files_total += 1;
    }

    if count_files_error > 0 {
        if count_files_total > 1 {
            eprintln!("Error: {count_files_error} of {count_files_total} files failed to format!");
        }
        process::exit(1);
    }

    process::exit(args.exit_code);
}
