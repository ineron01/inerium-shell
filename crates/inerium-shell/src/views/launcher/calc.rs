#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

use std::collections::HashSet;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use super::desktop::tokenize_exec_line;
use super::parse_launcher_query;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalcEvaluation {
    pub expr: String,
    pub output: Result<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunQuery {
    pub cmd_line: String,
    pub novpn_prefix: bool,
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Number(f64),
    Ident(String),
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Caret,
    LParen,
    RParen,
}

fn tokenize(input: &str) -> Result<Vec<Token>, String> {
    let mut tokens = Vec::new();
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0usize;

    while let Some(&ch) = chars.get(i) {
        if ch.is_whitespace() {
            i += 1;
            continue;
        }

        if ch.is_ascii_digit() || ch == '.' {
            let start = i;
            let mut seen_dot = ch == '.';
            i += 1;
            while let Some(&c) = chars.get(i) {
                if c.is_ascii_digit() {
                    i += 1;
                } else if c == '.' && !seen_dot {
                    seen_dot = true;
                    i += 1;
                } else if (c == 'e' || c == 'E')
                    && chars
                        .get(i + 1)
                        .is_some_and(|n| n.is_ascii_digit() || *n == '+' || *n == '-')
                {
                    i += 1;
                    if chars.get(i).is_some_and(|n| *n == '+' || *n == '-') {
                        i += 1;
                    }
                    let exp_start = i;
                    while chars.get(i).is_some_and(char::is_ascii_digit) {
                        i += 1;
                    }
                    if i == exp_start {
                        return Err("Invalid scientific exponent".to_string());
                    }
                } else {
                    break;
                }
            }
            let num_str: String = chars.get(start..i).unwrap_or_default().iter().collect();
            let val = num_str
                .parse::<f64>()
                .map_err(|_| format!("Invalid number: {num_str}"))?;
            if !val.is_finite() {
                return Err("Number out of range".to_string());
            }
            tokens.push(Token::Number(val));
            continue;
        }

        if ch.is_ascii_alphabetic() || ch == '_' {
            let start = i;
            i += 1;
            while chars
                .get(i)
                .is_some_and(|c| c.is_ascii_alphanumeric() || *c == '_')
            {
                i += 1;
            }
            let ident: String = chars.get(start..i).unwrap_or_default().iter().collect();
            tokens.push(Token::Ident(ident.to_ascii_lowercase()));
            continue;
        }

        let tok = match ch {
            '+' => Token::Plus,
            '-' => Token::Minus,
            '*' => Token::Star,
            '/' => Token::Slash,
            '%' => Token::Percent,
            '^' => Token::Caret,
            '(' => Token::LParen,
            ')' => Token::RParen,
            other => return Err(format!("Unexpected character: '{other}'")),
        };
        tokens.push(tok);
        i += 1;
    }

    Ok(tokens)
}

struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<&Token> {
        let tok = self.tokens.get(self.pos);
        if tok.is_some() {
            self.pos += 1;
        }
        tok
    }

    fn parse_expr(&mut self) -> Result<f64, String> {
        let mut val = self.parse_term()?;
        while let Some(tok) = self.peek() {
            match tok {
                Token::Plus => {
                    self.next();
                    val += self.parse_term()?;
                }
                Token::Minus => {
                    self.next();
                    val -= self.parse_term()?;
                }
                _ => break,
            }
        }
        Ok(val)
    }

    fn parse_term(&mut self) -> Result<f64, String> {
        let mut val = self.parse_unary()?;
        while let Some(tok) = self.peek() {
            match tok {
                Token::Star => {
                    self.next();
                    val *= self.parse_unary()?;
                }
                Token::Slash => {
                    self.next();
                    let rhs = self.parse_unary()?;
                    if rhs == 0.0 {
                        return Err("Division by zero".to_string());
                    }
                    val /= rhs;
                }
                Token::Percent => {
                    self.next();
                    let rhs = self.parse_unary()?;
                    if rhs == 0.0 {
                        return Err("Modulo by zero".to_string());
                    }
                    val %= rhs;
                }
                _ => break,
            }
        }
        Ok(val)
    }

    fn parse_unary(&mut self) -> Result<f64, String> {
        match self.peek() {
            Some(Token::Plus) => {
                self.next();
                self.parse_unary()
            }
            Some(Token::Minus) => {
                self.next();
                Ok(-self.parse_unary()?)
            }
            _ => self.parse_power(),
        }
    }

    fn parse_power(&mut self) -> Result<f64, String> {
        let base = self.parse_primary()?;
        if matches!(self.peek(), Some(Token::Caret)) {
            self.next();
            let exp = self.parse_unary()?;
            let res = base.powf(exp);
            if !res.is_finite() {
                return Err("Exponent result is not finite".to_string());
            }
            return Ok(res);
        }
        Ok(base)
    }

    fn parse_primary(&mut self) -> Result<f64, String> {
        match self.next().cloned() {
            Some(Token::Number(n)) => Ok(n),
            Some(Token::LParen) => {
                let val = self.parse_expr()?;
                match self.next() {
                    Some(Token::RParen) => Ok(val),
                    _ => Err("Missing closing ')'".to_string()),
                }
            }
            Some(Token::Ident(name)) => {
                if matches!(self.peek(), Some(Token::LParen)) {
                    self.next();
                    let arg = self.parse_expr()?;
                    if !matches!(self.next(), Some(Token::RParen)) {
                        return Err(format!("Missing closing ')' after {name}(...)"));
                    }
                    eval_function(&name, arg)
                } else {
                    eval_constant(&name)
                }
            }
            Some(other) => Err(format!("Unexpected token: {other:?}")),
            None => Err("Incomplete expression".to_string()),
        }
    }
}

fn eval_constant(name: &str) -> Result<f64, String> {
    match name {
        "pi" => Ok(std::f64::consts::PI),
        "e" => Ok(std::f64::consts::E),
        _ => Err(format!("Unknown identifier: {name}")),
    }
}

fn eval_function(name: &str, arg: f64) -> Result<f64, String> {
    let val = match name {
        "sqrt" => {
            if arg < 0.0 {
                return Err("Square root of negative number".to_string());
            }
            arg.sqrt()
        }
        "abs" => arg.abs(),
        "sin" => arg.sin(),
        "cos" => arg.cos(),
        "tan" => arg.tan(),
        "log" => {
            if arg <= 0.0 {
                return Err("Logarithm domain error".to_string());
            }
            arg.log10()
        }
        "ln" => {
            if arg <= 0.0 {
                return Err("Natural logarithm domain error".to_string());
            }
            arg.ln()
        }
        _ => return Err(format!("Unknown function: {name}")),
    };
    if !val.is_finite() {
        return Err("Result is not finite".to_string());
    }
    Ok(val)
}

/// Evaluates a safe arithmetic expression supporting `+`, `-`, `*`, `/`, `%`, `^`,
/// parentheses, unary `+/-`, constants `pi`/`e`, and functions `sqrt`, `abs`, `sin`, `cos`, `tan`, `log`, `ln`.
pub fn evaluate_expression(expr: &str) -> Result<f64, String> {
    let trimmed = expr.trim();
    if trimmed.is_empty() {
        return Err("Enter an expression".to_string());
    }
    let tokens = tokenize(trimmed)?;
    if tokens.is_empty() {
        return Err("Enter an expression".to_string());
    }
    let mut parser = Parser {
        tokens: &tokens,
        pos: 0,
    };
    let val = parser.parse_expr()?;
    if parser.peek().is_some() {
        return Err("Unexpected trailing tokens".to_string());
    }
    if !val.is_finite() {
        return Err("Result is not finite".to_string());
    }
    Ok(val)
}

/// Formats a finite `f64` calculator result cleanly without noisy floating-point tails.
pub fn format_calc_result(val: f64) -> String {
    let cleaned = if val.abs() < 1e-12 { 0.0 } else { val };
    if (cleaned - cleaned.round()).abs() < 1e-11 && cleaned.abs() < 1e15 {
        return format!("{:.0}", cleaned.round());
    }
    let raw = format!("{cleaned:.10}");
    let trimmed = raw.trim_end_matches('0').trim_end_matches('.');
    if trimmed == "-0" || trimmed.is_empty() {
        "0".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Evaluates launcher input if it starts with `=`.
pub fn eval_calc_query(raw_input: &str) -> Option<CalcEvaluation> {
    let trimmed = raw_input.trim_start();
    let expr = trimmed.strip_prefix('=')?;
    let expr_clean = expr.trim().to_string();
    let output = evaluate_expression(expr).map(format_calc_result);
    Some(CalcEvaluation {
        expr: expr_clean,
        output,
    })
}

/// Parses launcher input if it starts with `>` (`run` mode).
pub fn parse_run_query(raw_input: &str, novpn_available: bool) -> Option<RunQuery> {
    let trimmed = raw_input.trim_start();
    let after_gt = trimmed.strip_prefix('>')?;
    let parsed = parse_launcher_query(after_gt.trim_start(), novpn_available);
    Some(RunQuery {
        cmd_line: parsed.term,
        novpn_prefix: parsed.novpn_prefix,
    })
}

/// Scans `$PATH` for executable command names, sorted and deduplicated.
pub fn scan_path_executables() -> Vec<String> {
    let Some(path_var) = std::env::var_os("PATH") else {
        return Vec::new();
    };

    let mut seen = HashSet::new();
    let mut cmds = Vec::new();

    for dir in std::env::split_paths(&path_var) {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !inerium_tools::desktop::is_executable_file(&path) {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !name.is_empty() && seen.insert(name.to_string()) {
                cmds.push(name.to_string());
            }
        }
    }

    cmds.sort_unstable();
    cmds
}

/// Filters `$PATH` command suggestions matching `cmd_line`.
pub fn filter_run_suggestions<'a>(cmds: &'a [String], cmd_line: &str, limit: usize) -> Vec<&'a str> {
    let first_tok = cmd_line.split_whitespace().next().unwrap_or("");
    if first_tok.is_empty() {
        return cmds.iter().take(limit).map(String::as_str).collect();
    }
    let lower = first_tok.to_ascii_lowercase();
    let mut starts: Vec<&str> = Vec::new();
    let mut contains: Vec<&str> = Vec::new();

    for cmd in cmds {
        let c_lower = cmd.to_ascii_lowercase();
        if c_lower.starts_with(&lower) {
            starts.push(cmd.as_str());
        } else if c_lower.contains(&lower) {
            contains.push(cmd.as_str());
        }
    }

    starts.extend(contains);
    starts.truncate(limit);
    starts
}

/// Copies plain text to the Wayland clipboard using `wl-copy`.
pub fn copy_text_to_clipboard(text: &str) -> Result<(), String> {
    let mut child = Command::new("wl-copy")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Failed to spawn wl-copy: {e}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(text.as_bytes())
            .map_err(|e| format!("Failed to write wl-copy stdin: {e}"))?;
    }

    let status = child
        .wait()
        .map_err(|e| format!("Failed waiting for wl-copy: {e}"))?;
    if !status.success() {
        return Err(format!("wl-copy exited with {status}"));
    }
    Ok(())
}

/// Builds the argv vector to launch an arbitrary `run` mode command.
pub fn build_run_command(cmd_line: &str, use_novpn: bool) -> Option<Vec<String>> {
    let argv = tokenize_exec_line(cmd_line);
    if argv.is_empty() {
        return None;
    }

    let is_novpn_first = argv
        .first()
        .and_then(|s| Path::new(s).file_name())
        .and_then(|s| s.to_str())
        == Some("novpn");

    if use_novpn {
        if is_novpn_first {
            return Some(argv);
        }
        let mut wrapped = Vec::with_capacity(2 + argv.len());
        wrapped.push("novpn".to_string());
        wrapped.push("-b".to_string());
        wrapped.extend(argv);
        Some(wrapped)
    } else {
        let mut wrapped = Vec::with_capacity(3 + argv.len());
        wrapped.push("uwsm".to_string());
        wrapped.push("app".to_string());
        wrapped.push("--".to_string());
        wrapped.extend(argv);
        Some(wrapped)
    }
}

/// Launches an arbitrary `run` mode command via `uwsm app --` (or `novpn -b`).
pub fn launch_run_command(cmd_line: &str, use_novpn: bool) -> Result<(), String> {
    let argv = build_run_command(cmd_line, use_novpn)
        .ok_or_else(|| "Empty command".to_string())?;

    let spawn_with = |args: &[String]| -> std::io::Result<()> {
        let Some((prog, rest)) = args.split_first() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Empty command",
            ));
        };
        let mut cmd = Command::new(prog);
        cmd.args(rest)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        crate::hw::spawn_reaped(cmd)
    };

    match spawn_with(&argv) {
        Ok(()) => Ok(()),
        Err(err) => {
            if !use_novpn
                && argv.first().is_some_and(|s| s == "uwsm")
                && let Some(direct) = argv.get(3..)
                && !direct.is_empty()
            {
                return spawn_with(direct)
                    .map_err(|e| format!("Failed to launch command: {e}"));
            }
            Err(format!("Failed to launch command: {err}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calc_precedence_parens_and_unary() {
        assert_eq!(
            eval_calc_query("=2 + 3 * 4").unwrap().output.unwrap(),
            "14"
        );
        assert_eq!(
            eval_calc_query("=(2 + 3) * 4").unwrap().output.unwrap(),
            "20"
        );
        assert_eq!(
            eval_calc_query("=-5 + 2").unwrap().output.unwrap(),
            "-3"
        );
        assert_eq!(
            eval_calc_query("=-(2 + 3) * -2").unwrap().output.unwrap(),
            "10"
        );
        assert_eq!(
            eval_calc_query("=2^3^2").unwrap().output.unwrap(),
            "512"
        );
        assert_eq!(
            eval_calc_query("=2^-2").unwrap().output.unwrap(),
            "0.25"
        );
        assert_eq!(
            eval_calc_query("=17 % 5").unwrap().output.unwrap(),
            "2"
        );
    }

    #[test]
    fn calc_constants_and_functions() {
        assert_eq!(
            eval_calc_query("=sqrt(16) + abs(-3)").unwrap().output.unwrap(),
            "7"
        );
        assert_eq!(
            eval_calc_query("=sin(pi / 2) + cos(0)").unwrap().output.unwrap(),
            "2"
        );
        assert_eq!(
            eval_calc_query("=tan(0)").unwrap().output.unwrap(),
            "0"
        );
        assert_eq!(
            eval_calc_query("=log(100) + ln(e)").unwrap().output.unwrap(),
            "3"
        );
    }

    #[test]
    fn calc_errors_and_division_by_zero() {
        assert!(eval_calc_query("=10 / 0").unwrap().output.is_err());
        assert!(eval_calc_query("=10 % (3 - 3)").unwrap().output.is_err());
        assert!(eval_calc_query("=sqrt(-4)").unwrap().output.is_err());
        assert!(eval_calc_query("=log(0)").unwrap().output.is_err());
        assert!(eval_calc_query("=ln(-1)").unwrap().output.is_err());
        assert!(eval_calc_query("=(2 + 3").unwrap().output.is_err());
        assert!(eval_calc_query("=2 + * 3").unwrap().output.is_err());
        assert!(eval_calc_query("=").unwrap().output.is_err());
        assert!(eval_calc_query("firefox").is_none());
    }

    #[test]
    fn parse_run_query_and_build_command() {
        assert!(parse_run_query("firefox", true).is_none());
        let rq = parse_run_query(">  kitty -e btop", true).unwrap();
        assert_eq!(rq.cmd_line, "kitty -e btop");
        assert!(!rq.novpn_prefix);

        let rq_novpn = parse_run_query("> novpn curl ifconfig.me", true).unwrap();
        assert_eq!(rq_novpn.cmd_line, "curl ifconfig.me");
        assert!(rq_novpn.novpn_prefix);

        assert_eq!(
            build_run_command("kitty -e btop", false),
            Some(vec![
                "uwsm".to_string(),
                "app".to_string(),
                "--".to_string(),
                "kitty".to_string(),
                "-e".to_string(),
                "btop".to_string(),
            ])
        );
        assert_eq!(
            build_run_command("curl ifconfig.me", true),
            Some(vec![
                "novpn".to_string(),
                "-b".to_string(),
                "curl".to_string(),
                "ifconfig.me".to_string(),
            ])
        );
    }
}
