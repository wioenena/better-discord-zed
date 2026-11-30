/// Values available to presence templates; `None` means unavailable.
pub struct Vars<'a> {
    pub file_name: Option<&'a str>,
    pub file_path: Option<&'a str>,
    pub language: Option<&'a str>,
    pub workspace: Option<&'a str>,
    pub line_number: Option<u32>,
    pub column: Option<u32>,
    pub git_branch: Option<&'a str>,
    pub line_count: Option<u32>,
}

/// Ok(rendered), or Err(()) if a known placeholder's value is unavailable.
/// Unknown `{x}` and unclosed braces are left verbatim.
#[allow(clippy::result_unit_err)]
pub fn render(template: &str, vars: &Vars) -> Result<String, ()> {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            out.push_str(&rest[open..]);
            return Ok(out);
        };
        let name = &after[..close];
        let value: Option<Option<String>> = match name {
            "file_name" => Some(vars.file_name.map(String::from)),
            "file_path" => Some(vars.file_path.map(String::from)),
            "language" => Some(vars.language.map(String::from)),
            "workspace" => Some(vars.workspace.map(String::from)),
            "line_number" => Some(vars.line_number.map(|n| n.to_string())),
            "column" => Some(vars.column.map(|n| n.to_string())),
            "git_branch" => Some(vars.git_branch.map(String::from)),
            "line_count" => Some(vars.line_count.map(|n| n.to_string())),
            _ => None,
        };
        match value {
            Some(Some(v)) => {
                out.push_str(&v);
                rest = &after[close + 1..];
            }
            Some(None) => return Err(()),
            None => {
                // Unknown: emit "{" and continue after it so nested braces still work.
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full() -> Vars<'static> {
        Vars {
            file_name: Some("main.rs"),
            file_path: Some("src/main.rs"),
            language: Some("Rust"),
            workspace: Some("proj"),
            line_number: Some(42),
            column: Some(7),
            git_branch: Some("main"),
            line_count: Some(120),
        }
    }

    #[test]
    fn renders_all_placeholders() {
        assert_eq!(
            render("Working on {file_name}:{line_number}@{column}", &full()).as_deref(),
            Ok("Working on main.rs:42@7")
        );
        assert_eq!(
            render("{file_path} {language} {workspace}", &full()).as_deref(),
            Ok("src/main.rs Rust proj")
        );
    }

    #[test]
    fn unknown_placeholder_verbatim() {
        assert_eq!(
            render("{foo} {file_name}", &full()).as_deref(),
            Ok("{foo} main.rs")
        );
    }

    #[test]
    fn missing_value_is_err() {
        let v = Vars {
            line_number: None,
            ..full()
        };
        assert_eq!(render("L{line_number}", &v), Err(()));
    }

    #[test]
    fn no_placeholders() {
        assert_eq!(render("plain", &full()).as_deref(), Ok("plain"));
    }

    #[test]
    fn unclosed_brace_verbatim() {
        assert_eq!(
            render("a {file_name", &full()).as_deref(),
            Ok("a {file_name")
        );
    }

    #[test]
    fn multibyte_text() {
        assert_eq!(
            render("ğ {workspace} ş", &full()).as_deref(),
            Ok("ğ proj ş")
        );
    }

    #[test]
    fn git_branch_and_line_count() {
        assert_eq!(
            render("{git_branch} {line_count}", &full()).as_deref(),
            Ok("main 120")
        );
        let v = Vars {
            git_branch: None,
            ..full()
        };
        assert_eq!(render("{git_branch}", &v), Err(()));
        let v = Vars {
            line_count: None,
            ..full()
        };
        assert_eq!(render("{line_count}", &v), Err(()));
    }
}
