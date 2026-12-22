use std::ops::Range;

use cpui::Color;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceLang {
    Json,
    Yaml,
    Toml,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Key,
    String,
    Number,
    Keyword,
    Comment,
    Punctuation,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HighlightSpan {
    pub range: Range<usize>,
    pub token: TokenKind,
}

pub fn lang_for_format(format_id: &str) -> SourceLang {
    match format_id {
        "dsh-cordis-patch-yaml" => SourceLang::Yaml,
        "codex-config-toml" => SourceLang::Toml,
        _ => SourceLang::Json,
    }
}

pub fn highlight_source(lang: SourceLang, text: &str) -> Vec<HighlightSpan> {
    match lang {
        SourceLang::Json => scan_json(text),
        SourceLang::Yaml => scan_yaml(text),
        SourceLang::Toml => scan_toml(text),
    }
}

pub fn token_color(token: TokenKind, dark: bool) -> Color {
    match (dark, token) {
        (false, TokenKind::Key) => Color::hex(0x141413),
        (false, TokenKind::String) => Color::hex(0x15803d),
        (false, TokenKind::Number) => Color::hex(0xb45309),
        (false, TokenKind::Keyword) => Color::hex(0x0f5f8a),
        (false, TokenKind::Comment) => Color::hex(0x8c8c86),
        (false, TokenKind::Punctuation) => Color::hex(0x575753),
        (true, TokenKind::Key) => Color::hex(0xf4f4f5),
        (true, TokenKind::String) => Color::hex(0x4ade80),
        (true, TokenKind::Number) => Color::hex(0xf59e0b),
        (true, TokenKind::Keyword) => Color::hex(0x60a5fa),
        (true, TokenKind::Comment) => Color::hex(0x686872),
        (true, TokenKind::Punctuation) => Color::hex(0xa1a1aa),
    }
}

pub fn validate_source(format_id: &str, text: &str) -> Result<(), String> {
    mcp_core::adapters::validate_raw_by_format(format_id, text).map_err(|err| err.to_string())
}

struct Scanner<'a> {
    text: &'a str,
    chars: std::iter::Peekable<std::str::CharIndices<'a>>,
}

impl<'a> Scanner<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            chars: text.char_indices().peekable(),
        }
    }

    fn peek(&mut self) -> Option<(usize, char)> {
        self.chars.peek().copied()
    }

    fn next_char(&mut self) -> Option<(usize, char)> {
        self.chars.next()
    }

    fn rest_from(&self, offset: usize) -> &'a str {
        &self.text[offset..]
    }

    fn consume_until_newline(&mut self) -> usize {
        while let Some((idx, ch)) = self.peek() {
            if ch == '\n' {
                return idx;
            }
            self.next_char();
        }
        self.text.len()
    }

    fn consume_quoted(&mut self, quote: char, allow_escapes: bool) -> usize {
        let mut escaped = false;
        while let Some((idx, ch)) = self.next_char() {
            let after = idx + ch.len_utf8();
            if escaped {
                escaped = false;
                continue;
            }
            if allow_escapes && ch == '\\' {
                escaped = true;
                continue;
            }
            if ch == quote {
                return after;
            }
        }
        self.text.len()
    }

    fn consume_triple_quoted(&mut self, quote: char, allow_escapes: bool) -> usize {
        let mut escaped = false;
        let mut run = 0usize;
        while let Some((idx, ch)) = self.next_char() {
            let after = idx + ch.len_utf8();
            if escaped {
                escaped = false;
                run = 0;
                continue;
            }
            if allow_escapes && ch == '\\' {
                escaped = true;
                run = 0;
                continue;
            }
            if ch == quote {
                run += 1;
                if run == 3 {
                    return after;
                }
            } else {
                run = 0;
            }
        }
        self.text.len()
    }

    fn consume_while(&mut self, mut pred: impl FnMut(char) -> bool) -> usize {
        while let Some((idx, ch)) = self.peek() {
            if !pred(ch) {
                return idx;
            }
            self.next_char();
        }
        self.text.len()
    }
}

fn push_span(out: &mut Vec<HighlightSpan>, start: usize, end: usize, token: TokenKind) {
    if start < end {
        out.push(HighlightSpan {
            range: start..end,
            token,
        });
    }
}

fn next_non_ws_is_colon(mut rest: &str, skip_jsonc_comments: bool) -> bool {
    loop {
        rest = rest.trim_start();
        if skip_jsonc_comments && let Some(after) = rest.strip_prefix("//") {
            rest = after.split_once('\n').map_or("", |(_, tail)| tail);
            continue;
        }
        if skip_jsonc_comments && let Some(after) = rest.strip_prefix("/*") {
            rest = after.split_once("*/").map_or("", |(_, tail)| tail);
            continue;
        }
        return rest.starts_with(':');
    }
}

fn is_ident_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_' || ch == '-'
}

fn is_number_prefix(ch: char, rest: &str) -> bool {
    if ch.is_ascii_digit() {
        return true;
    }
    if ch == '-' || ch == '+' {
        return rest
            .chars()
            .nth(1)
            .is_some_and(|next| next.is_ascii_digit());
    }
    false
}

fn scan_number(scanner: &mut Scanner<'_>, first: char) -> usize {
    if (first == '-' || first == '+')
        && let Some((idx, '0')) = scanner.peek()
        && scanner
            .rest_from(idx)
            .chars()
            .nth(1)
            .is_some_and(|b| matches!(b, 'x' | 'X' | 'o' | 'O' | 'b' | 'B'))
    {
        scanner.next_char();
        scanner.next_char();
        return scanner.consume_while(|c| c.is_ascii_hexdigit() || c == '_');
    }
    if first == '0'
        && let Some((_, next)) = scanner.peek()
        && matches!(next, 'x' | 'X' | 'o' | 'O' | 'b' | 'B')
    {
        scanner.next_char();
        return scanner.consume_while(|c| c.is_ascii_hexdigit() || c == '_');
    }
    scanner.consume_while(|c| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-' | '_'))
}

fn scan_json(text: &str) -> Vec<HighlightSpan> {
    let mut out = Vec::new();
    let mut scanner = Scanner::new(text);

    while let Some((start, ch)) = scanner.next_char() {
        match ch {
            c if c.is_whitespace() => {}
            '/' => match scanner.peek().map(|(_, next)| next) {
                Some('/') => {
                    let end = scanner.consume_until_newline();
                    push_span(&mut out, start, end, TokenKind::Comment);
                }
                Some('*') => {
                    scanner.next_char();
                    let mut end = text.len();
                    let mut prev_star = false;
                    while let Some((idx, c)) = scanner.next_char() {
                        if prev_star && c == '/' {
                            end = idx + c.len_utf8();
                            break;
                        }
                        prev_star = c == '*';
                    }
                    push_span(&mut out, start, end, TokenKind::Comment);
                }
                _ => push_span(
                    &mut out,
                    start,
                    start + ch.len_utf8(),
                    TokenKind::Punctuation,
                ),
            },
            '"' => {
                let end = scanner.consume_quoted('"', true);
                let token = if next_non_ws_is_colon(&text[end..], true) {
                    TokenKind::Key
                } else {
                    TokenKind::String
                };
                push_span(&mut out, start, end, token);
            }
            '{' | '}' | '[' | ']' | ':' | ',' => {
                push_span(
                    &mut out,
                    start,
                    start + ch.len_utf8(),
                    TokenKind::Punctuation,
                );
            }
            '-' | '0'..='9' if is_number_prefix(ch, &text[start..]) => {
                let end = scan_number(&mut scanner, ch);
                push_span(&mut out, start, end, TokenKind::Number);
            }
            c if c.is_ascii_alphabetic() => {
                let end = scanner.consume_while(is_ident_char);
                let word = &text[start..end];
                if matches!(word, "true" | "false" | "null") {
                    push_span(&mut out, start, end, TokenKind::Keyword);
                }
            }
            _ => {}
        }
    }

    out
}

fn scan_yaml(text: &str) -> Vec<HighlightSpan> {
    let mut out = Vec::new();
    let mut line_start = 0usize;

    for segment in text.split_inclusive('\n') {
        let line = segment.strip_suffix('\n').unwrap_or(segment);
        let line = line.strip_suffix('\r').unwrap_or(line);
        scan_yaml_line(line, line_start, &mut out);
        line_start += segment.len();
    }

    out
}

fn scan_yaml_line(line: &str, base: usize, out: &mut Vec<HighlightSpan>) {
    let mut scanner = Scanner::new(line);
    let mut after_colon = false;
    let mut expect_key = true;

    while let Some((rel, ch)) = scanner.next_char() {
        let abs = base + rel;
        match ch {
            ' ' | '\t' => {}
            '#' => {
                let preceded_by_ws = rel == 0
                    || line[..rel]
                        .chars()
                        .next_back()
                        .is_some_and(char::is_whitespace);
                if preceded_by_ws {
                    push_span(out, abs, base + line.len(), TokenKind::Comment);
                    break;
                }
            }
            '-' if expect_key && scanner.peek().is_none_or(|(_, next)| next.is_whitespace()) => {
                push_span(out, abs, abs + 1, TokenKind::Punctuation);
            }
            '"' | '\'' => {
                let end_rel = if ch == '"' {
                    scanner.consume_quoted('"', true)
                } else {
                    scan_yaml_single_quoted(&mut scanner, line)
                };
                let token = if expect_key && is_yaml_colon_ahead(&line[end_rel..]) {
                    TokenKind::Key
                } else {
                    TokenKind::String
                };
                push_span(out, abs, base + end_rel, token);
                expect_key = false;
            }
            ':' | ',' | '[' | ']' | '{' | '}' => {
                push_span(out, abs, abs + ch.len_utf8(), TokenKind::Punctuation);
                if ch == ':' {
                    after_colon = true;
                    expect_key = false;
                } else if matches!(ch, ',' | '{') {
                    expect_key = true;
                }
            }
            '!' if after_colon && line[rel..].starts_with("!!") => {
                let end_rel = scanner.consume_while(|c| !c.is_whitespace());
                push_span(out, abs, base + end_rel, TokenKind::Keyword);
            }
            _ if expect_key => {
                if let Some(colon_rel) = find_yaml_mapping_colon(&line[rel..]) {
                    let key_raw = &line[rel..rel + colon_rel];
                    let trimmed = key_raw.trim_end();
                    let end_abs = abs + trimmed.len();
                    push_span(out, abs, end_abs, TokenKind::Key);
                    while let Some((peek_rel, _)) = scanner.peek() {
                        if peek_rel >= rel + colon_rel {
                            break;
                        }
                        scanner.next_char();
                    }
                    expect_key = false;
                } else {
                    scan_yaml_scalar(&mut scanner, line, base, rel, ch, out);
                    expect_key = false;
                }
            }
            _ => {
                scan_yaml_scalar(&mut scanner, line, base, rel, ch, out);
            }
        }
    }
}

fn scan_yaml_single_quoted(scanner: &mut Scanner<'_>, line: &str) -> usize {
    while let Some((idx, ch)) = scanner.next_char() {
        let after = idx + ch.len_utf8();
        if ch == '\'' {
            if scanner.peek().is_some_and(|(_, next)| next == '\'') {
                scanner.next_char();
                continue;
            }
            return after;
        }
    }
    line.len()
}

fn is_yaml_colon_ahead(rest: &str) -> bool {
    let trimmed = rest.trim_start_matches([' ', '\t']);
    trimmed
        .strip_prefix(':')
        .is_some_and(|after| after.is_empty() || after.starts_with([' ', '\t']))
}

fn find_yaml_mapping_colon(rest: &str) -> Option<usize> {
    for (idx, ch) in rest.char_indices() {
        if ch == '#' {
            break;
        }
        if matches!(ch, '[' | ']' | '{' | '}' | ',') {
            return None;
        }
        if ch == ':' {
            let after = &rest[idx + ch.len_utf8()..];
            if after.is_empty() || after.starts_with([' ', '\t']) {
                return (idx > 0).then_some(idx);
            }
        }
    }
    None
}

fn scan_yaml_scalar(
    scanner: &mut Scanner<'_>,
    line: &str,
    base: usize,
    rel: usize,
    first: char,
    out: &mut Vec<HighlightSpan>,
) {
    let end_rel = scanner.consume_while(|c| !c.is_whitespace() && !matches!(c, ',' | ']' | '}'));
    let word = &line[rel..end_rel];
    let abs = base + rel;
    let end_abs = base + end_rel;
    if matches!(
        word,
        "true" | "false" | "null" | "~" | "True" | "False" | "Null" | "TRUE" | "FALSE" | "NULL"
    ) {
        push_span(out, abs, end_abs, TokenKind::Keyword);
    } else if is_number_prefix(first, word) && looks_like_number(word) {
        push_span(out, abs, end_abs, TokenKind::Number);
    }
}

fn looks_like_number(word: &str) -> bool {
    let unsigned = word
        .strip_prefix('-')
        .or_else(|| word.strip_prefix('+'))
        .unwrap_or(word);
    if unsigned.is_empty() {
        return false;
    }
    if let Some(hex) = unsigned
        .strip_prefix("0x")
        .or_else(|| unsigned.strip_prefix("0X"))
    {
        return !hex.is_empty() && hex.chars().all(|c| c.is_ascii_hexdigit() || c == '_');
    }
    unsigned.chars().next().is_some_and(|c| c.is_ascii_digit())
        && unsigned
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-' | '_'))
}

fn scan_toml(text: &str) -> Vec<HighlightSpan> {
    let mut out = Vec::new();
    let mut scanner = Scanner::new(text);
    let mut at_line_start = true;
    let mut in_table_header = false;

    while let Some((start, ch)) = scanner.next_char() {
        match ch {
            '\n' => {
                at_line_start = true;
                in_table_header = false;
            }
            c if c.is_whitespace() => {}
            '#' => {
                let end = scanner.consume_until_newline();
                push_span(&mut out, start, end, TokenKind::Comment);
                in_table_header = false;
            }
            '[' if at_line_start => {
                at_line_start = false;
                in_table_header = true;
                if scanner.peek().is_some_and(|(_, next)| next == '[') {
                    let (second, _) = scanner.next_char().unwrap_or((start, '['));
                    push_span(&mut out, start, second + 1, TokenKind::Punctuation);
                } else {
                    push_span(&mut out, start, start + 1, TokenKind::Punctuation);
                }
            }
            ']' if in_table_header => {
                if scanner.peek().is_some_and(|(_, next)| next == ']') {
                    let (second, _) = scanner.next_char().unwrap_or((start, ']'));
                    push_span(&mut out, start, second + 1, TokenKind::Punctuation);
                } else {
                    push_span(&mut out, start, start + 1, TokenKind::Punctuation);
                }
                in_table_header = false;
            }
            '"' | '\'' => {
                at_line_start = false;
                let rest = &text[start..];
                let allow_escapes = ch == '"';
                let end = if (ch == '"' && rest.starts_with("\"\"\""))
                    || (ch == '\'' && rest.starts_with("'''"))
                {
                    scanner.next_char();
                    scanner.next_char();
                    scanner.consume_triple_quoted(ch, allow_escapes)
                } else {
                    scanner.consume_quoted(ch, allow_escapes)
                };
                let token = if in_table_header || next_non_ws_is_eq(&text[end..]) {
                    TokenKind::Key
                } else {
                    TokenKind::String
                };
                push_span(&mut out, start, end, token);
            }
            '=' | ',' | '.' | '[' | ']' | '{' | '}' => {
                at_line_start = false;
                push_span(
                    &mut out,
                    start,
                    start + ch.len_utf8(),
                    TokenKind::Punctuation,
                );
            }
            _ if in_table_header => {
                let end = scanner.consume_while(|c| !matches!(c, ']' | '\n' | '\r' | '#'));
                let trimmed = text[start..end].trim_end();
                push_span(&mut out, start, start + trimmed.len(), TokenKind::Key);
            }
            '-' | '+' | '0'..='9' if is_number_prefix(ch, &text[start..]) => {
                at_line_start = false;
                let end = scan_number(&mut scanner, ch);
                push_span(&mut out, start, end, TokenKind::Number);
            }
            c if is_ident_char(c) => {
                at_line_start = false;
                let end = scanner.consume_while(is_ident_char);
                let word = &text[start..end];
                if next_non_ws_is_eq(&text[end..]) || next_non_ws_is_dot(&text[end..]) {
                    push_span(&mut out, start, end, TokenKind::Key);
                } else if matches!(word, "true" | "false") {
                    push_span(&mut out, start, end, TokenKind::Keyword);
                }
            }
            _ => {
                at_line_start = false;
            }
        }
    }

    out
}

fn next_non_ws_is_eq(rest: &str) -> bool {
    rest.trim_start_matches([' ', '\t']).starts_with('=')
}

fn next_non_ws_is_dot(rest: &str) -> bool {
    rest.trim_start_matches([' ', '\t']).starts_with('.')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lang_for_format_maps_yaml_toml_and_defaults_to_json() {
        assert_eq!(lang_for_format("dsh-cordis-patch-yaml"), SourceLang::Yaml);
        assert_eq!(lang_for_format("codex-config-toml"), SourceLang::Toml);
        assert_eq!(lang_for_format("cursor-mcp-json"), SourceLang::Json);
        assert_eq!(lang_for_format("template-mcp-json"), SourceLang::Json);
    }

    #[test]
    fn syntax_highlighter_handles_cjk_comments_and_paths_on_char_boundaries() {
        for (lang, sample) in [
            (
                SourceLang::Json,
                "{\n  // 中文注释\n  \"路径\": \"C:\\\\工具\\\\测试\",\n  \"ok\": true,\n  /* 块注释 */ \"n\": 42\n}",
            ),
            (
                SourceLang::Yaml,
                "# 中文备注\n- name: '@deepseek-ai/dsh-mcp-client'\n  路径: \"C:\\\\工具\"\n  value: 123\n  enabled: false\n",
            ),
            (
                SourceLang::Toml,
                "# 配置注释\n[mcp_servers.测试]\ncommand = \"npx\"\nargs = [\"-y\", '中文']\nport = 8080\nenabled = true\n",
            ),
        ] {
            let spans = highlight_source(lang, sample);
            assert!(!spans.is_empty(), "expected spans for {lang:?}");
            let mut prev_end = 0;
            for span in spans {
                assert!(sample.is_char_boundary(span.range.start));
                assert!(sample.is_char_boundary(span.range.end));
                assert!(span.range.start < span.range.end);
                assert!(span.range.start >= prev_end, "overlapping spans");
                prev_end = span.range.end;
            }
        }
    }

    #[test]
    fn syntax_highlighter_classifies_json_yaml_and_toml_tokens() {
        let json = r#"{"cmd": "npx", "n": -3.14, "ok": true} // hi"#;
        let json_tokens: Vec<_> = highlight_source(SourceLang::Json, json)
            .into_iter()
            .map(|s| (s.token, &json[s.range]))
            .collect();
        assert!(json_tokens.contains(&(TokenKind::Key, "\"cmd\"")));
        assert!(json_tokens.contains(&(TokenKind::String, "\"npx\"")));
        assert!(json_tokens.contains(&(TokenKind::Number, "-3.14")));
        assert!(json_tokens.contains(&(TokenKind::Keyword, "true")));
        assert!(json_tokens.contains(&(TokenKind::Comment, "// hi")));

        let yaml = "serverName: 'demo'\nport: 42\nenabled: true # note\n";
        let yaml_tokens: Vec<_> = highlight_source(SourceLang::Yaml, yaml)
            .into_iter()
            .map(|s| (s.token, &yaml[s.range]))
            .collect();
        assert!(yaml_tokens.contains(&(TokenKind::Key, "serverName")));
        assert!(yaml_tokens.contains(&(TokenKind::String, "'demo'")));
        assert!(yaml_tokens.contains(&(TokenKind::Number, "42")));
        assert!(yaml_tokens.contains(&(TokenKind::Keyword, "true")));
        assert!(yaml_tokens.contains(&(TokenKind::Comment, "# note")));

        let toml = "[mcp_servers.a]\ncommand = \"uvx\"\ncount = 7\nflag = false # cmt\n";
        let toml_tokens: Vec<_> = highlight_source(SourceLang::Toml, toml)
            .into_iter()
            .map(|s| (s.token, &toml[s.range]))
            .collect();
        assert!(toml_tokens.contains(&(TokenKind::Key, "command")));
        assert!(toml_tokens.contains(&(TokenKind::String, "\"uvx\"")));
        assert!(toml_tokens.contains(&(TokenKind::Number, "7")));
        assert!(toml_tokens.contains(&(TokenKind::Keyword, "false")));
        assert!(toml_tokens.contains(&(TokenKind::Comment, "# cmt")));
    }

    #[test]
    fn syntax_highlighter_handles_empty_and_unterminated_inputs() {
        for lang in [SourceLang::Json, SourceLang::Yaml, SourceLang::Toml] {
            assert!(highlight_source(lang, "").is_empty());
            let unterminated = "\"未闭合中文";
            let spans = highlight_source(lang, unterminated);
            for span in spans {
                assert!(unterminated.is_char_boundary(span.range.start));
                assert!(unterminated.is_char_boundary(span.range.end));
                assert!(span.range.start < span.range.end);
            }
        }
    }

    #[test]
    fn validate_source_delegates_to_core_format_validators() {
        assert!(validate_source("cursor-mcp-json", r#"{"mcpServers":{},}"#).is_ok());
        assert!(validate_source("cursor-mcp-json", "{bad").is_err());

        assert!(validate_source("dsh-cordis-patch-yaml", "- insert: []\n").is_ok());
        assert!(validate_source("dsh-cordis-patch-yaml", "[\n").is_err());

        assert!(
            validate_source("codex-config-toml", "[mcp_servers.a]\ncommand = \"npx\"\n").is_ok()
        );
        assert!(validate_source("codex-config-toml", "[mcp_servers.\n").is_err());
    }

    #[test]
    fn token_color_returns_non_violet_readable_colors() {
        for dark in [false, true] {
            for kind in [
                TokenKind::Key,
                TokenKind::String,
                TokenKind::Number,
                TokenKind::Keyword,
                TokenKind::Comment,
                TokenKind::Punctuation,
            ] {
                let c = token_color(kind, dark);
                let chroma = c.r.max(c.g).max(c.b) - c.r.min(c.g).min(c.b);
                let is_violet = chroma > 0.12 && c.b > c.g + 0.08 && c.r > c.g + 0.04;
                assert!(
                    !is_violet,
                    "unexpected violet syntax color for {kind:?} (dark={dark}): {c:?}"
                );
            }
            assert_ne!(
                token_color(TokenKind::Key, dark),
                token_color(TokenKind::String, dark)
            );
            assert_ne!(
                token_color(TokenKind::Comment, dark),
                token_color(TokenKind::Key, dark)
            );
        }
    }
}
