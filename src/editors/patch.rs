use super::{openai_v1_url, ConfigureOptions};
use serde_json::{Map, Value};

// ============================================================================
// Comment-Preserving JSONC Reader & Surgical Patcher
// ============================================================================

/// Strips `//` line comments, `/* ... */` block comments, and trailing commas
/// outside of string literals so JSONC files parse cleanly with `serde_json`.
pub fn strip_jsonc(input: &str) -> String {
    let s = input.strip_prefix('\u{FEFF}').unwrap_or(input);
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut no_comments = String::with_capacity(len);
    let mut i = 0;
    let mut in_string = false;
    let mut escaped = false;

    while i < len {
        let b = bytes[i];
        if in_string {
            let ch = s[i..].chars().next().unwrap();
            no_comments.push(ch);
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            i += ch.len_utf8();
            continue;
        }

        if b == b'"' {
            in_string = true;
            no_comments.push('"');
            i += 1;
            continue;
        }

        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }

        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                if bytes[i] == b'\n' {
                    no_comments.push('\n');
                }
                i += 1;
            }
            i = (i + 2).min(len);
            continue;
        }

        let ch = s[i..].chars().next().unwrap();
        no_comments.push(ch);
        i += ch.len_utf8();
    }

    // Pass 2: remove trailing commas before `}` or `]` outside strings
    let nb = no_comments.as_bytes();
    let nlen = nb.len();
    let mut out = String::with_capacity(nlen);
    let mut j = 0;
    in_string = false;
    escaped = false;
    while j < nlen {
        let b = nb[j];
        if in_string {
            let ch = no_comments[j..].chars().next().unwrap();
            out.push(ch);
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            j += ch.len_utf8();
            continue;
        }
        if b == b'"' {
            in_string = true;
            out.push('"');
            j += 1;
            continue;
        }
        if b == b',' {
            let mut k = j + 1;
            while k < nlen && nb[k].is_ascii_whitespace() {
                k += 1;
            }
            if k < nlen && (nb[k] == b'}' || nb[k] == b']') {
                j += 1;
                continue;
            }
        }
        let ch = no_comments[j..].chars().next().unwrap();
        out.push(ch);
        j += ch.len_utf8();
    }
    out
}

pub fn parse_jsonc(input: &str) -> Result<Value, String> {
    let clean = strip_jsonc(input);
    serde_json::from_str::<Value>(&clean).map_err(|e| format!("Invalid JSON/JSONC: {e}"))
}

#[derive(Debug, Clone)]
struct JsoncEntry {
    key: String,
    key_start: usize,
    val_start: usize,
    val_end: usize,
    comma_pos: Option<usize>,
}

#[derive(Debug, Clone)]
struct JsoncObjectSpan {
    open_brace: usize,
    close_brace: usize,
    entries: Vec<JsoncEntry>,
}

fn skip_ws_and_comments(s: &str, mut pos: usize) -> usize {
    let b = s.as_bytes();
    let len = b.len();
    loop {
        while pos < len && b[pos].is_ascii_whitespace() {
            pos += 1;
        }
        if pos + 1 < len && b[pos] == b'/' && b[pos + 1] == b'/' {
            pos += 2;
            while pos < len && b[pos] != b'\n' {
                pos += 1;
            }
            continue;
        }
        if pos + 1 < len && b[pos] == b'/' && b[pos + 1] == b'*' {
            pos += 2;
            while pos + 1 < len && !(b[pos] == b'*' && b[pos + 1] == b'/') {
                pos += 1;
            }
            pos = (pos + 2).min(len);
            continue;
        }
        break;
    }
    pos
}

fn scan_string_end(s: &str, start: usize) -> Result<usize, String> {
    let b = s.as_bytes();
    if start >= b.len() || b[start] != b'"' {
        return Err("Expected '\"' at string start".into());
    }
    let mut i = start + 1;
    let mut escaped = false;
    while i < b.len() {
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        match b[i] {
            b'\\' => escaped = true,
            b'"' => return Ok(i + 1),
            _ => {}
        }
        i += 1;
    }
    Err("Unterminated string literal in JSONC".into())
}

fn scan_value_span(s: &str, pos: usize) -> Result<(usize, usize), String> {
    let start = skip_ws_and_comments(s, pos);
    let b = s.as_bytes();
    if start >= b.len() {
        return Err("Unexpected EOF while scanning JSONC value".into());
    }
    match b[start] {
        b'"' => {
            let end = scan_string_end(s, start)?;
            Ok((start, end))
        }
        b'{' => {
            let obj = parse_object_span(s, start)?;
            Ok((obj.open_brace, obj.close_brace + 1))
        }
        b'[' => {
            let mut i = start + 1;
            loop {
                i = skip_ws_and_comments(s, i);
                if i >= b.len() {
                    return Err("Unterminated array in JSONC".into());
                }
                if b[i] == b']' {
                    return Ok((start, i + 1));
                }
                let (_, vend) = scan_value_span(s, i)?;
                i = skip_ws_and_comments(s, vend);
                if i < b.len() && b[i] == b',' {
                    i += 1;
                } else if i < b.len() && b[i] == b']' {
                    return Ok((start, i + 1));
                } else {
                    return Err("Malformed array in JSONC".into());
                }
            }
        }
        _ => {
            let mut i = start;
            while i < b.len()
                && !b[i].is_ascii_whitespace()
                && !matches!(b[i], b',' | b'}' | b']' | b'/')
            {
                i += 1;
            }
            if i == start {
                return Err(format!("Unexpected token at byte {start}"));
            }
            Ok((start, i))
        }
    }
}

fn parse_object_span(s: &str, open_brace: usize) -> Result<JsoncObjectSpan, String> {
    let b = s.as_bytes();
    if open_brace >= b.len() || b[open_brace] != b'{' {
        return Err("Expected '{'".into());
    }
    let mut i = open_brace + 1;
    let mut entries = Vec::new();
    loop {
        i = skip_ws_and_comments(s, i);
        if i >= b.len() {
            return Err("Unterminated object in JSONC".into());
        }
        if b[i] == b'}' {
            return Ok(JsoncObjectSpan {
                open_brace,
                close_brace: i,
                entries,
            });
        }
        if b[i] != b'"' {
            return Err(format!("Expected object key string at byte {i}"));
        }
        let key_start = i;
        let key_end = scan_string_end(s, key_start)?;
        let key: String = serde_json::from_str(&s[key_start..key_end])
            .map_err(|e| format!("Invalid key string: {e}"))?;
        i = skip_ws_and_comments(s, key_end);
        if i >= b.len() || b[i] != b':' {
            return Err(format!("Expected ':' after key '{key}'"));
        }
        let (val_start, val_end) = scan_value_span(s, i + 1)?;
        i = skip_ws_and_comments(s, val_end);
        let comma_pos = if i < b.len() && b[i] == b',' {
            let cp = i;
            i += 1;
            Some(cp)
        } else {
            None
        };
        entries.push(JsoncEntry {
            key,
            key_start,
            val_start,
            val_end,
            comma_pos,
        });
    }
}

fn line_indent_at(s: &str, byte_pos: usize) -> String {
    let line_start = s[..byte_pos].rfind('\n').map(|p| p + 1).unwrap_or(0);
    s[line_start..byte_pos]
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect()
}

fn format_value_indented(value: &Value, indent: &str, nl: &str) -> Result<String, String> {
    let pretty = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    let mut out = String::with_capacity(pretty.len() + 64);
    for (idx, line) in pretty.lines().enumerate() {
        if idx > 0 {
            out.push_str(nl);
            out.push_str(indent);
        }
        out.push_str(line);
    }
    Ok(out)
}

fn wrap_nested_value(remaining_keys: &[&str], leaf: &Value) -> Value {
    let mut cur = leaf.clone();
    for k in remaining_keys.iter().rev() {
        let mut m = Map::new();
        m.insert((*k).to_string(), cur);
        cur = Value::Object(m);
    }
    cur
}

/// Surgically upserts a JSON value at `path` inside a JSONC document while preserving
/// every unrelated key, comment (`//` and `/* */`), and formatting elsewhere in the file.
pub fn jsonc_upsert_path(src: &str, path: &[&str], value: &Value) -> Result<String, String> {
    if path.is_empty() {
        return Err("Empty JSONC path".into());
    }
    let has_bom = src.starts_with('\u{FEFF}');
    let body = src.strip_prefix('\u{FEFF}').unwrap_or(src);
    let nl = if body.contains("\r\n") { "\r\n" } else { "\n" };

    let trimmed = body.trim();
    if trimmed.is_empty() {
        let root_val = wrap_nested_value(path, value);
        let mut pretty = serde_json::to_string_pretty(&root_val).map_err(|e| e.to_string())?;
        if nl == "\r\n" {
            pretty = pretty.replace('\n', "\r\n");
        }
        let mut out = String::new();
        if has_bom {
            out.push('\u{FEFF}');
        }
        out.push_str(&pretty);
        out.push_str(nl);
        return Ok(out);
    }

    let root_start = skip_ws_and_comments(body, 0);
    let mut cur_obj = parse_object_span(body, root_start)?;
    let mut depth = 0usize;

    let result_body = loop {
        let key = path[depth];
        let is_leaf = depth + 1 == path.len();
        if let Some(entry) = cur_obj.entries.iter().find(|e| e.key == key) {
            if is_leaf {
                let key_indent = line_indent_at(body, entry.key_start);
                let formatted = format_value_indented(value, &key_indent, nl)?;
                let mut next = String::with_capacity(body.len() + formatted.len());
                next.push_str(&body[..entry.val_start]);
                next.push_str(&formatted);
                next.push_str(&body[entry.val_end..]);
                break next;
            } else {
                // Descend if existing value is an object; otherwise replace with nested object
                if body.as_bytes().get(entry.val_start) == Some(&b'{') {
                    cur_obj = parse_object_span(body, entry.val_start)?;
                    depth += 1;
                    continue;
                } else {
                    let wrapped = wrap_nested_value(&path[depth + 1..], value);
                    let key_indent = line_indent_at(body, entry.key_start);
                    let formatted = format_value_indented(&wrapped, &key_indent, nl)?;
                    let mut next = String::with_capacity(body.len() + formatted.len());
                    next.push_str(&body[..entry.val_start]);
                    next.push_str(&formatted);
                    next.push_str(&body[entry.val_end..]);
                    break next;
                }
            }
        } else {
            // Insert `key` (wrapping any remaining nested keys) into `cur_obj`
            let insert_val = if is_leaf {
                value.clone()
            } else {
                wrap_nested_value(&path[depth + 1..], value)
            };
            let parent_indent = line_indent_at(body, cur_obj.close_brace);
            let child_indent = cur_obj
                .entries
                .first()
                .map(|e| line_indent_at(body, e.key_start))
                .unwrap_or_else(|| format!("{parent_indent}  "));
            let key_json = serde_json::to_string(key).map_err(|e| e.to_string())?;
            let formatted_val = format_value_indented(&insert_val, &child_indent, nl)?;
            let entry_line = format!("{child_indent}{key_json}: {formatted_val}");

            let mut next = String::with_capacity(body.len() + entry_line.len() + 16);
            if cur_obj.entries.is_empty() {
                next.push_str(&body[..cur_obj.open_brace + 1]);
                next.push_str(nl);
                next.push_str(&entry_line);
                next.push_str(nl);
                next.push_str(&parent_indent);
                next.push_str(&body[cur_obj.close_brace..]);
            } else {
                let last = cur_obj.entries.last().unwrap();
                let before_close = &body[..cur_obj.close_brace];
                let line_start_of_close = before_close.rfind('\n').map(|p| p + 1).unwrap_or(cur_obj.close_brace);
                let only_ws_before_close = body[line_start_of_close..cur_obj.close_brace]
                    .chars()
                    .all(|c| c == ' ' || c == '\t');
                let insert_at = if only_ws_before_close && line_start_of_close > last.val_end {
                    line_start_of_close
                } else {
                    cur_obj.close_brace
                };

                if last.comma_pos.is_none() {
                    // Place comma immediately after last value (before any trailing // comment!)
                    next.push_str(&body[..last.val_end]);
                    next.push(',');
                    next.push_str(&body[last.val_end..insert_at]);
                } else {
                    next.push_str(&body[..insert_at]);
                }

                if !next.ends_with('\n') {
                    next.push_str(nl);
                }
                next.push_str(&entry_line);
                next.push_str(nl);
                if insert_at == cur_obj.close_brace {
                    next.push_str(&parent_indent);
                }
                next.push_str(&body[insert_at..]);
            }
            break next;
        }
    };

    // Mandatory round-trip validation before returning
    parse_jsonc(&result_body)
        .map_err(|e| format!("JSONC patch validation failed (file untouched): {e}"))?;

    let mut final_out = String::with_capacity(result_body.len() + 3);
    if has_bom {
        final_out.push('\u{FEFF}');
    }
    final_out.push_str(&result_body);
    Ok(final_out)
}

/// Surgically removes a key at `path` from a JSONC document while preserving comments
/// and unrelated keys. Returns `(new_content, was_removed)`.
pub fn jsonc_remove_path(src: &str, path: &[&str]) -> Result<(String, bool), String> {
    if path.is_empty() {
        return Ok((src.to_string(), false));
    }
    let has_bom = src.starts_with('\u{FEFF}');
    let body = src.strip_prefix('\u{FEFF}').unwrap_or(src);
    if body.trim().is_empty() {
        return Ok((src.to_string(), false));
    }

    let root_start = skip_ws_and_comments(body, 0);
    let mut cur_obj = parse_object_span(body, root_start)?;
    for &seg in &path[..path.len() - 1] {
        let Some(entry) = cur_obj.entries.iter().find(|e| e.key == seg) else {
            return Ok((src.to_string(), false));
        };
        if body.as_bytes().get(entry.val_start) != Some(&b'{') {
            return Ok((src.to_string(), false));
        }
        cur_obj = parse_object_span(body, entry.val_start)?;
    }

    let target_key = path[path.len() - 1];
    let Some(idx) = cur_obj.entries.iter().position(|e| e.key == target_key) else {
        return Ok((src.to_string(), false));
    };

    let entry = &cur_obj.entries[idx];
    let is_last = idx + 1 == cur_obj.entries.len();

    // Expand start backwards to line start if only whitespace precedes the key on its line
    let line_start = body[..entry.key_start].rfind('\n').map(|p| p + 1).unwrap_or(0);
    let remove_start = if body[line_start..entry.key_start]
        .chars()
        .all(|c| c == ' ' || c == '\t')
        && line_start > cur_obj.open_brace
    {
        line_start
    } else {
        entry.key_start
    };

    // Expand end past trailing comma and its newline if present
    let mut remove_end = entry.comma_pos.map(|p| p + 1).unwrap_or(entry.val_end);
    while remove_end < body.len() && matches!(body.as_bytes()[remove_end], b' ' | b'\t') {
        remove_end += 1;
    }
    if remove_end < body.len() && body.as_bytes()[remove_end] == b'\r' {
        remove_end += 1;
    }
    if remove_end < body.len() && body.as_bytes()[remove_end] == b'\n' {
        remove_end += 1;
    }

    let mut next = String::with_capacity(body.len());
    if is_last && idx > 0 {
        // Drop the preceding entry's comma so output remains strict valid JSON too
        if let Some(prev_comma) = cur_obj.entries[idx - 1].comma_pos {
            next.push_str(&body[..prev_comma]);
            next.push_str(&body[prev_comma + 1..remove_start]);
            next.push_str(&body[remove_end..]);
        } else {
            next.push_str(&body[..remove_start]);
            next.push_str(&body[remove_end..]);
        }
    } else {
        next.push_str(&body[..remove_start]);
        next.push_str(&body[remove_end..]);
    }

    parse_jsonc(&next)
        .map_err(|e| format!("JSONC removal validation failed (file untouched): {e}"))?;

    let mut final_out = String::with_capacity(next.len() + 3);
    if has_bom {
        final_out.push('\u{FEFF}');
    }
    final_out.push_str(&next);
    Ok((final_out, true))
}

// ============================================================================
// Hermes Agent Surgical YAML Reader & Patcher
// ============================================================================

#[derive(Debug, Clone, Default)]
pub(super) struct HermesBasaltInspect {
    pub(super) model_provider: Option<String>,
    pub(super) model_default: Option<String>,
    pub(super) model_base_url: Option<String>,
    pub(super) provider_base_url: Option<String>,
    pub(super) provider_models: Vec<String>,
    pub(super) has_basalt_provider: bool,
}

fn unquote_yaml(s: &str) -> String {
    let t = s.trim();
    // Strip trailing inline comment if outside quotes
    let stripped = if t.starts_with('"') {
        if let Some(end) = t[1..].find('"') {
            &t[1..1 + end]
        } else {
            t.trim_matches('"')
        }
    } else if t.starts_with('\'') {
        if let Some(end) = t[1..].find('\'') {
            &t[1..1 + end]
        } else {
            t.trim_matches('\'')
        }
    } else {
        t.split('#').next().unwrap_or(t).trim()
    };
    stripped.to_string()
}

fn line_indent(line: &str) -> usize {
    line.bytes().take_while(|&b| b == b' ').count()
}

fn is_yaml_top_key(line: &str) -> Option<&str> {
    if line.starts_with(' ') || line.starts_with('\t') || line.starts_with('#') || line.trim().is_empty() {
        return None;
    }
    line.split(':').next().map(|s| s.trim()).filter(|s| !s.is_empty())
}

pub(super) fn inspect_hermes_yaml(content: &str) -> HermesBasaltInspect {
    let mut info = HermesBasaltInspect::default();
    let mut section = String::new();
    let mut in_basalt = false;
    let mut in_basalt_models = false;

    for line in content.lines() {
        if let Some(top) = is_yaml_top_key(line) {
            section = top.to_string();
            in_basalt = false;
            in_basalt_models = false;
            continue;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let ind = line_indent(line);

        if section == "model" && ind == 2 {
            if let Some(rest) = trimmed.strip_prefix("provider:") {
                info.model_provider = Some(unquote_yaml(rest));
            } else if let Some(rest) = trimmed.strip_prefix("default:") {
                info.model_default = Some(unquote_yaml(rest));
            } else if let Some(rest) = trimmed.strip_prefix("base_url:") {
                info.model_base_url = Some(unquote_yaml(rest));
            }
        } else if section == "providers" {
            if ind == 2 {
                in_basalt = trimmed == "basalt:" || trimmed.starts_with("basalt:");
                in_basalt_models = false;
                if in_basalt {
                    info.has_basalt_provider = true;
                }
            } else if in_basalt {
                if ind == 4 {
                    if let Some(rest) = trimmed.strip_prefix("base_url:") {
                        info.provider_base_url = Some(unquote_yaml(rest));
                        in_basalt_models = false;
                    } else if trimmed == "models:" || trimmed.starts_with("models:") {
                        in_basalt_models = true;
                    } else {
                        in_basalt_models = false;
                    }
                } else if in_basalt_models && ind >= 6 {
                    if let Some(item) = trimmed.strip_prefix("- ") {
                        let m = unquote_yaml(item);
                        if !m.is_empty() {
                            info.provider_models.push(m);
                        }
                    }
                }
            }
        }
    }
    info
}

fn find_yaml_section_range(lines: &[String], top_key: &str) -> Option<(usize, usize)> {
    let start = lines.iter().position(|l| is_yaml_top_key(l) == Some(top_key))?;
    let mut end = lines.len();
    for (idx, l) in lines.iter().enumerate().skip(start + 1) {
        if is_yaml_top_key(l).is_some() {
            end = idx;
            break;
        }
    }
    Some((start, end))
}

fn upsert_yaml_kv_in_section(
    lines: &mut Vec<String>,
    sec_start: usize,
    sec_end: &mut usize,
    key: &str,
    rendered_value: &str,
) {
    let prefix = format!("  {key}:");
    for i in (sec_start + 1)..*sec_end {
        if lines[i].starts_with(&prefix) {
            lines[i] = format!("  {key}: {rendered_value}");
            return;
        }
    }
    // Insert cleanly right after section header (or first non-comment key)
    let insert_pos = (sec_start + 1..*sec_end)
        .find(|&i| lines[i].starts_with("  ") && !lines[i].trim_start().starts_with('#'))
        .unwrap_or(sec_start + 1);
    lines.insert(insert_pos, format!("  {key}: {rendered_value}"));
    *sec_end += 1;
}

pub fn patch_hermes_yaml(content: &str, opts: &ConfigureOptions) -> String {
    let nl = if content.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = content.lines().map(|l| l.to_string()).collect();
    let v1_url = openai_v1_url(&opts.base_url);
    let max_ctx = opts.models.iter().map(|m| m.max_context).max().unwrap_or(262_144);
    let default_model = opts
        .default_model
        .clone()
        .or_else(|| opts.models.first().map(|m| m.id.clone()))
        .unwrap_or_else(|| "Qwen4-35B-A3B".into());
    let api_key = if opts.api_key.trim().is_empty() {
        "basalt-local"
    } else {
        opts.api_key.trim()
    };

    // Build replacement `  basalt:` block
    let mut basalt_block = vec![
        "  basalt:".to_string(),
        format!("    base_url: \"{v1_url}\""),
        format!("    api_key: \"{api_key}\""),
        format!("    context_length: {max_ctx}"),
        "    session_affinity_header: \"x-session-id\"".to_string(),
        "    models:".to_string(),
    ];
    for m in &opts.models {
        basalt_block.push(format!("      - {}", m.id));
    }

    // 1. Update or insert `providers.basalt`
    if let Some((p_start, p_end)) = find_yaml_section_range(&lines, "providers") {
        let mut b_start = None;
        for i in (p_start + 1)..p_end {
            let t = lines[i].trim();
            if line_indent(&lines[i]) == 2 && (t == "basalt:" || t.starts_with("basalt:")) {
                b_start = Some(i);
                break;
            }
        }
        if let Some(bs) = b_start {
            let mut be = p_end;
            for i in (bs + 1)..p_end {
                let t = lines[i].trim();
                if t.is_empty() || t.starts_with('#') {
                    continue;
                }
                if line_indent(&lines[i]) <= 2 {
                    be = i;
                    break;
                }
            }
            // Trim trailing blank/comment lines belonging to next section
            while be > bs + 1 && (lines[be - 1].trim().is_empty() || lines[be - 1].trim_start().starts_with('#')) {
                be -= 1;
            }
            lines.splice(bs..be, basalt_block);
        } else {
            let insert_at = p_start + 1;
            lines.splice(insert_at..insert_at, basalt_block);
        }
    } else {
        if !lines.is_empty() && !lines.last().unwrap().trim().is_empty() {
            lines.push(String::new());
        }
        lines.push("providers:".to_string());
        lines.extend(basalt_block);
    }

    // 2. Update `model:` section if `set_as_default` OR already using provider `"basalt"`
    let cur = inspect_hermes_yaml(content);
    let already_basalt = cur.model_provider.as_deref() == Some("basalt");
    if opts.set_as_default || already_basalt {
        if let Some((m_start, mut m_end)) = find_yaml_section_range(&lines, "model") {
            if opts.set_as_default
                || cur
                    .model_default
                    .as_ref()
                    .map(|d| !opts.models.iter().any(|m| m.id == *d))
                    .unwrap_or(true)
            {
                upsert_yaml_kv_in_section(&mut lines, m_start, &mut m_end, "default", &format!("\"{default_model}\""));
            }
            upsert_yaml_kv_in_section(&mut lines, m_start, &mut m_end, "provider", "\"basalt\"");
            upsert_yaml_kv_in_section(&mut lines, m_start, &mut m_end, "base_url", &format!("\"{v1_url}\""));
            upsert_yaml_kv_in_section(&mut lines, m_start, &mut m_end, "context_length", &max_ctx.to_string());
        } else {
            let model_block = vec![
                "model:".to_string(),
                format!("  default: \"{default_model}\""),
                "  provider: \"basalt\"".to_string(),
                format!("  base_url: \"{v1_url}\""),
                format!("  context_length: {max_ctx}"),
                String::new(),
            ];
            lines.splice(0..0, model_block);
        }
    }

    lines.join(nl) + nl
}

pub fn remove_hermes_basalt_yaml(content: &str) -> (String, bool) {
    let nl = if content.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = content.lines().map(|l| l.to_string()).collect();
    let mut changed = false;

    if let Some((p_start, p_end)) = find_yaml_section_range(&lines, "providers") {
        let mut b_start = None;
        for i in (p_start + 1)..p_end {
            let t = lines[i].trim();
            if line_indent(&lines[i]) == 2 && (t == "basalt:" || t.starts_with("basalt:")) {
                b_start = Some(i);
                break;
            }
        }
        if let Some(bs) = b_start {
            let mut be = p_end;
            for i in (bs + 1)..p_end {
                let t = lines[i].trim();
                if t.is_empty() || t.starts_with('#') {
                    continue;
                }
                if line_indent(&lines[i]) <= 2 {
                    be = i;
                    break;
                }
            }
            while be > bs + 1 && (lines[be - 1].trim().is_empty() || lines[be - 1].trim_start().starts_with('#')) {
                be -= 1;
            }
            lines.drain(bs..be);
            changed = true;
        }
    }

    (lines.join(nl) + nl, changed)
}

// ============================================================================
// Codex CLI Surgical TOML Reader & Patcher
// ============================================================================

#[derive(Debug, Clone, Default)]
pub(super) struct CodexInspect {
    pub(super) has_basalt_provider: bool,
    pub(super) basalt_base_url: Option<String>,
    pub(super) model_provider: Option<String>,
    pub(super) default_model: Option<String>,
}

pub(super) fn inspect_codex_toml(content: &str) -> CodexInspect {
    let mut out = CodexInspect::default();
    let mut section = String::new();
    for line in content.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if t.starts_with('[') && t.ends_with(']') {
            section = t[1..t.len() - 1].trim().to_string();
            if section == "model_providers.basalt" {
                out.has_basalt_provider = true;
            }
            continue;
        }
        if let Some((k, v)) = t.split_once('=') {
            let k = k.trim();
            let v = unquote_yaml(v);
            if section.is_empty() {
                if k == "model_provider" {
                    out.model_provider = Some(v);
                } else if k == "model" {
                    out.default_model = Some(v);
                }
            } else if section == "model_providers.basalt" && k == "base_url" {
                out.basalt_base_url = Some(v);
            }
        }
    }
    out
}

pub fn patch_codex_toml(content: &str, opts: &ConfigureOptions) -> String {
    let nl = if content.contains("\r\n") { "\r\n" } else { "\n" };
    let v1_url = openai_v1_url(&opts.base_url);
    let default_model = opts
        .default_model
        .clone()
        .or_else(|| opts.models.first().map(|m| m.id.clone()))
        .unwrap_or_else(|| "Qwen4-35B-A3B".into());

    let mut lines: Vec<String> = content.lines().map(|l| l.to_string()).collect();

    // Remove existing [model_providers.basalt] section if any
    if let Some(sec_start) = lines.iter().position(|l| l.trim() == "[model_providers.basalt]") {
        let mut sec_end = lines.len();
        for (i, l) in lines.iter().enumerate().skip(sec_start + 1) {
            if l.trim().starts_with('[') {
                sec_end = i;
                break;
            }
        }
        lines.drain(sec_start..sec_end);
    }

    if opts.set_as_default {
        let first_table = lines
            .iter()
            .position(|l| l.trim().starts_with('['))
            .unwrap_or(lines.len());
        let mut set_mp = false;
        let mut set_m = false;
        for l in &mut lines[..first_table] {
            let t = l.trim();
            if t.starts_with("model_provider") && t.contains('=') {
                *l = "model_provider = \"basalt\"".to_string();
                set_mp = true;
            } else if t.starts_with("model") && !t.starts_with("model_") && t.contains('=') {
                *l = format!("model = \"{default_model}\"");
                set_m = true;
            }
        }
        let mut ins = 0;
        if !set_mp {
            lines.insert(ins, "model_provider = \"basalt\"".to_string());
            ins += 1;
        }
        if !set_m {
            lines.insert(ins, format!("model = \"{default_model}\""));
        }
    }

    while lines.last().map(|l| l.trim().is_empty()).unwrap_or(false) {
        lines.pop();
    }
    if !lines.is_empty() {
        lines.push(String::new());
    }
    lines.push("[model_providers.basalt]".to_string());
    lines.push("name = \"Basalt (Local)\"".to_string());
    lines.push(format!("base_url = \"{v1_url}\""));
    lines.push("wire_api = \"responses\"".to_string());

    lines.join(nl) + nl
}

pub fn remove_codex_basalt_toml(content: &str) -> (String, bool) {
    let nl = if content.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = content.lines().map(|l| l.to_string()).collect();
    let mut changed = false;
    if let Some(sec_start) = lines.iter().position(|l| l.trim() == "[model_providers.basalt]") {
        let mut sec_end = lines.len();
        for (i, l) in lines.iter().enumerate().skip(sec_start + 1) {
            if l.trim().starts_with('[') {
                sec_end = i;
                break;
            }
        }
        lines.drain(sec_start..sec_end);
        changed = true;
    }
    (lines.join(nl) + nl, changed)
}

