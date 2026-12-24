use std::ffi::OsString;
use std::path::Path;

const PROXY: [&str; 4] = ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "NO_PROXY"];

fn is_allowed(name: &str) -> bool {
    let is_needed = if cfg!(windows) {
        name.eq_ignore_ascii_case("SYSTEMROOT")
    } else {
        name == "HOME" || name == "LANG" || name.starts_with("LC_")
    };
    is_needed || PROXY.iter().any(|proxy| name.eq_ignore_ascii_case(proxy))
}

pub fn for_tools(
    own: impl Iterator<Item = (OsString, OsString)>,
    temp: &Path,
) -> Vec<(OsString, OsString)> {
    let mut variables: Vec<_> = own
        .filter(|(name, _)| name.to_str().is_some_and(is_allowed))
        .collect();
    for name in ["TEMP", "TMP", "TMPDIR"] {
        variables.push((name.into(), temp.into()));
    }
    variables.push(("DENO_DIR".into(), temp.join("deno").into()));
    variables.push(("NO_COLOR".into(), "1".into()));
    if cfg!(windows) {
        variables.push(("PYTHONUTF8".into(), "1".into()));
        variables.push(("PYTHONIOENCODING".into(), "utf-8".into()));
    }
    variables
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passes_only_the_listed_variables() {
        let own = [
            ("SystemRoot", "system"),
            ("HOME", "home"),
            ("LANG", "ko_KR.UTF-8"),
            ("LC_ALL", "ko_KR.UTF-8"),
            ("https_proxy", "http://127.0.0.1:8080"),
            ("NO_PROXY", "localhost"),
            ("PATH", "x"),
            ("USERPROFILE", "x"),
            ("OPENAI_API_KEY", "x"),
            ("GITHUB_TOKEN", "x"),
            ("PYTHONPATH", "x"),
            ("NODE_OPTIONS", "x"),
            ("DYLD_INSERT_LIBRARIES", "x"),
            ("FFREPORT", "x"),
            ("TEMP", "x"),
            ("DENO_DIR", "x"),
        ];
        let own = own.map(|(name, value)| (name.into(), value.into()));
        let passed = for_tools(own.into_iter(), Path::new("job"));
        assert!(passed.iter().all(|(_, value)| value != "x"), "{passed:?}");

        let names: Vec<_> = passed.iter().map(|(name, _)| name.to_str()).collect();
        let system: &[_] = if cfg!(windows) {
            &["SystemRoot"]
        } else {
            &["HOME", "LANG", "LC_ALL"]
        };
        let python: &[_] = if cfg!(windows) {
            &["PYTHONUTF8", "PYTHONIOENCODING"]
        } else {
            &[]
        };
        let own_values = ["TEMP", "TMP", "TMPDIR", "DENO_DIR", "NO_COLOR"];
        let expected = [system, &["https_proxy", "NO_PROXY"], &own_values, python].concat();
        assert_eq!(names, expected.into_iter().map(Some).collect::<Vec<_>>());
    }
}
