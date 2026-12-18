use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

fn rattlec_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_rattlec"))
}

fn manifest_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

struct LspClient {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl LspClient {
    fn spawn() -> Self {
        let mut child = Command::new(rattlec_bin())
            .arg("lsp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn rattlec lsp");
        let stdin = child.stdin.take().expect("lsp stdin");
        let stdout = BufReader::new(child.stdout.take().expect("lsp stdout"));
        Self {
            child,
            stdin,
            stdout,
        }
    }

    fn send(&mut self, json: &str) {
        write!(self.stdin, "Content-Length: {}\r\n\r\n{}", json.len(), json)
            .expect("write LSP frame");
        self.stdin.flush().expect("flush LSP frame");
    }

    fn recv(&mut self) -> String {
        let mut content_length: Option<usize> = None;
        let mut line = String::new();
        loop {
            line.clear();
            let n = self.stdout.read_line(&mut line).expect("read LSP header");
            assert!(n > 0, "unexpected EOF reading LSP response");
            let trimmed = line.trim_end_matches(['\r', '\n']);
            if trimmed.is_empty() {
                break;
            }
            if let Some((k, v)) = trimmed.split_once(':')
                && k.trim().eq_ignore_ascii_case("Content-Length")
            {
                content_length = Some(v.trim().parse().expect("valid Content-Length"));
            }
        }
        let len = content_length.expect("Content-Length header present");
        let mut buf = vec![0u8; len];
        self.stdout.read_exact(&mut buf).expect("read LSP body");
        String::from_utf8(buf).expect("UTF-8 LSP response")
    }

    fn recv_response(&mut self, id: i64) -> String {
        let needle = format!("\"id\":{id},");
        loop {
            let msg = self.recv();
            if msg.contains(&needle) {
                return msg;
            }
        }
    }

    fn shutdown(mut self) {
        self.send(r#"{"jsonrpc":"2.0","id":999,"method":"shutdown","params":null}"#);
        let resp = self.recv_response(999);
        assert!(
            resp.contains("\"result\":null"),
            "unexpected shutdown response: {resp}"
        );
        self.send(r#"{"jsonrpc":"2.0","method":"exit"}"#);
        drop(self.stdin);
        let status = self.child.wait().expect("wait rattlec lsp");
        assert!(status.success(), "lsp exited with {status:?}");
    }
}

fn did_open(client: &mut LspClient, uri: &str, text: &str) -> String {
    let payload = format!(
        r#"{{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{{"textDocument":{{"uri":"{}","languageId":"rattle","version":1,"text":"{}"}}}}}}"#,
        json_escape(uri),
        json_escape(text)
    );
    client.send(&payload);
    client.recv()
}

fn did_change(client: &mut LspClient, uri: &str, version: i64, text: &str) -> String {
    let payload = format!(
        r#"{{"jsonrpc":"2.0","method":"textDocument/didChange","params":{{"textDocument":{{"uri":"{}","version":{version}}},"contentChanges":[{{"text":"{}"}}]}}}}"#,
        json_escape(uri),
        json_escape(text)
    );
    client.send(&payload);
    client.recv()
}

fn pos_request(
    client: &mut LspClient,
    id: i64,
    method: &str,
    uri: &str,
    line: u32,
    ch: u32,
) -> String {
    let payload = format!(
        r#"{{"jsonrpc":"2.0","id":{id},"method":"{method}","params":{{"textDocument":{{"uri":"{}"}},"position":{{"line":{line},"character":{ch}}}}}}}"#,
        json_escape(uri)
    );
    client.send(&payload);
    client.recv_response(id)
}

#[test]
fn lsp_definition_completion_and_multimodule_e2e() {
    let mut client = LspClient::spawn();

    // 1. initialize + initialized
    client.send(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"capabilities":{}}}"#);
    let init = client.recv_response(1);
    for cap in [
        "\"hoverProvider\":true",
        "\"documentSymbolProvider\":true",
        "\"definitionProvider\":true",
        "\"completionProvider\":{\"triggerCharacters\":[\".\",\":\"]}",
    ] {
        assert!(init.contains(cap), "missing capability {cap} in:\n{init}");
    }
    client.send(r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#);

    // 2. Valid single-file doc: hover, documentSymbol, same-file definition, completions
    let valid_uri = "file:///tmp/rattle_lsp_valid.rt";
    let valid_src = r#"const LIMIT: i64 = 10;

struct Point {
    x: i64,
    y: i64,
}

impl Point {
    #[total]
    fn sum(&self) -> i64
        requires { self.x >= 0 && self.x <= LIMIT && self.y >= 0 && self.y <= LIMIT }
    {
        self.x + self.y
    }
}

#[total]
fn add_one(p: &Point) -> i64
    requires { p.x >= 0 && p.x <= 5 && p.y >= 0 && p.y <= 5 }
{
    p.sum() + 1
}

fn main() {
    let pt = Point { x: 1, y: 2 };
    let _s = add_one(&pt);
}
"#;
    let diag_ok = did_open(&mut client, valid_uri, valid_src);
    assert!(
        diag_ok.contains("\"diagnostics\":[]"),
        "expected empty diagnostics for valid file:\n{diag_ok}"
    );

    // hover on `add_one`
    let hover = pos_request(&mut client, 2, "textDocument/hover", valid_uri, 17, 4);
    assert!(
        hover.contains("fn add_one"),
        "hover missing fn add_one:\n{hover}"
    );
    assert!(
        hover.contains("Verified, total"),
        "hover missing verification info:\n{hover}"
    );

    // documentSymbol
    client.send(&format!(
        r#"{{"jsonrpc":"2.0","id":3,"method":"textDocument/documentSymbol","params":{{"textDocument":{{"uri":"{valid_uri}"}}}}}}"#
    ));
    let syms = client.recv_response(3);
    for expected in [
        "\"LIMIT\"",
        "\"Point\"",
        "\"Point::sum\"",
        "\"add_one\"",
        "\"main\"",
    ] {
        assert!(
            syms.contains(expected),
            "missing symbol {expected} in:\n{syms}"
        );
    }

    // definition on call `add_one(&pt)` (line 25, col 14) -> line 17, col 3
    let def_fn = pos_request(&mut client, 4, "textDocument/definition", valid_uri, 25, 14);
    assert!(
        def_fn.contains(valid_uri) && def_fn.contains("\"line\":17,\"character\":3"),
        "unexpected definition for add_one:\n{def_fn}"
    );

    // definition on `Point` in `let pt = Point { ... }` (line 24, col 14) -> line 2, col 7
    let def_st = pos_request(&mut client, 5, "textDocument/definition", valid_uri, 24, 14);
    assert!(
        def_st.contains("\"line\":2,\"character\":7"),
        "unexpected definition for Point:\n{def_st}"
    );

    // definition on `p.sum()` (line 20, col 7) -> method `sum` on line 9
    let def_m = pos_request(&mut client, 6, "textDocument/definition", valid_uri, 20, 7);
    assert!(
        def_m.contains("\"line\":9,\"character\":7"),
        "unexpected definition for Point::sum:\n{def_m}"
    );

    // definition on `LIMIT` in requires clause (line 10) -> const on line 0
    let limit_col = valid_src.lines().nth(10).unwrap().find("LIMIT").unwrap() as u32;
    let def_c = pos_request(
        &mut client,
        7,
        "textDocument/definition",
        valid_uri,
        10,
        limit_col + 1,
    );
    assert!(
        def_c.contains("\"line\":0,\"character\":6"),
        "unexpected definition for LIMIT:\n{def_c}"
    );

    // didChange with syntax error produces diagnostics
    let broken_src = "fn main() { let x = ; }";
    let diag_err = did_change(&mut client, valid_uri, 2, broken_src);
    assert!(
        diag_err.contains("\"severity\":1"),
        "expected error diagnostic after didChange:\n{diag_err}"
    );

    // didChange with mid-edit incomplete `std::` / `std::string::` / `pt.` after valid doc
    let _ = did_change(&mut client, valid_uri, 3, valid_src);
    let mid_edit_std = format!("{valid_src}\nfn comp1() {{ use std::");
    let std_line = (mid_edit_std.lines().count() - 1) as u32;
    let std_col = mid_edit_std.lines().last().unwrap().len() as u32;
    let _ = did_change(&mut client, valid_uri, 4, &mid_edit_std);
    let comp_std = pos_request(
        &mut client,
        8,
        "textDocument/completion",
        valid_uri,
        std_line,
        std_col,
    );
    for m in [
        "\"math\"",
        "\"string\"",
        "\"env\"",
        "\"process\"",
        "\"time\"",
        "\"option\"",
    ] {
        assert!(
            comp_std.contains(m),
            "missing std module {m} in:\n{comp_std}"
        );
    }

    let mid_edit_str = format!("{valid_src}\nfn comp2() {{ use std::string::");
    let str_line = (mid_edit_str.lines().count() - 1) as u32;
    let str_col = mid_edit_str.lines().last().unwrap().len() as u32;
    let _ = did_change(&mut client, valid_uri, 5, &mid_edit_str);
    let comp_str = pos_request(
        &mut client,
        9,
        "textDocument/completion",
        valid_uri,
        str_line,
        str_col,
    );
    for sym in [
        "\"String\"",
        "\"str_eq\"",
        "\"parse_i64\"",
        "\"parse_usize\"",
        "\"str_byte_at\"",
    ] {
        assert!(
            comp_str.contains(sym),
            "missing std::string item {sym} in:\n{comp_str}"
        );
    }

    // Receiver-typed member completion inside `add_one` (`p.`) via last_good_ast fallback
    let mid_edit_dot = valid_src.replace("p.sum() + 1", "p.");
    let dot_line = mid_edit_dot.lines().position(|l| l.trim() == "p.").unwrap() as u32;
    let dot_col = mid_edit_dot.lines().nth(dot_line as usize).unwrap().len() as u32;
    let _ = did_change(&mut client, valid_uri, 6, &mid_edit_dot);
    let comp_dot = pos_request(
        &mut client,
        10,
        "textDocument/completion",
        valid_uri,
        dot_line,
        dot_col,
    );
    for member in ["\"x\"", "\"y\"", "\"sum\""] {
        assert!(
            comp_dot.contains(member),
            "missing Point member {member} in:\n{comp_dot}"
        );
    }

    // 3. Multi-module real app: `apps/csv_stats/src/main.rt`
    let csv_main = manifest_dir().join("apps/csv_stats/src/main.rt");
    let csv_parser = manifest_dir().join("apps/csv_stats/src/parser.rt");
    let csv_text = std::fs::read_to_string(&csv_main).expect("read csv_stats main.rt");
    let csv_uri = format!("file://{}", csv_main.display());
    let csv_diag = did_open(&mut client, &csv_uri, &csv_text);
    assert!(
        csv_diag.contains("\"diagnostics\":[]"),
        "expected clean diagnostics for apps/csv_stats/src/main.rt:\n{csv_diag}"
    );

    // Cross-module definition: `analyze_csv` on line 4 (`use parser::{AnomalyKind, CsvStats, analyze_csv};`)
    let line4 = csv_text.lines().nth(4).expect("line 4");
    let col_analyze = line4.find("analyze_csv").expect("analyze_csv col") as u32;
    let def_cross = pos_request(
        &mut client,
        11,
        "textDocument/definition",
        &csv_uri,
        4,
        col_analyze + 1,
    );
    let expected_parser_name = csv_parser.file_name().unwrap().to_string_lossy();
    assert!(
        def_cross.contains(expected_parser_name.as_ref()) && def_cross.contains("\"range\""),
        "expected cross-module jump to parser.rt for analyze_csv:\n{def_cross}"
    );

    // Cross-module member completion: `stats.` on line 34 (`println_usize(stats.total_rows);`)
    let line34 = csv_text.lines().nth(34).expect("line 34");
    let col_dot = (line34.find("stats.").expect("stats. col") + "stats.".len()) as u32;
    let comp_stats = pos_request(
        &mut client,
        12,
        "textDocument/completion",
        &csv_uri,
        34,
        col_dot,
    );
    for field in [
        "\"headers\"",
        "\"total_rows\"",
        "\"valid_rows\"",
        "\"anomalous_rows\"",
        "\"empty_counts\"",
        "\"anomalies\"",
    ] {
        assert!(
            comp_stats.contains(field),
            "missing CsvStats field {field} in:\n{comp_stats}"
        );
    }

    // 4. General keyword + in-scope completion (`pr` prefix -> `print_report`, `println_str`)
    let comp_kw = pos_request(&mut client, 13, "textDocument/completion", &csv_uri, 16, 6);
    assert!(
        comp_kw.contains("\"println_str\"") && comp_kw.contains("\"print_report\""),
        "missing expected prefix completions:\n{comp_kw}"
    );

    client.shutdown();
}
