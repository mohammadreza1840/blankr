//! A conservative guess at the language of a file whose name says nothing. Anything that
//! could plausibly be prose stays a note.

const SAMPLE: usize = 8_000;

pub fn detect(text: &str) -> Option<&'static str> {
    let mut end = text.len().min(SAMPLE);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let sample = text[..end].trim();
    if sample.is_empty() {
        return None;
    }
    let lower = sample.to_ascii_lowercase();
    if lower.starts_with("<?xml") || lower.starts_with("<!doctype html") || lower.starts_with("<html") {
        return Some("xml");
    }
    if sample.starts_with("<?php") {
        return Some("php");
    }
    if sample.starts_with("diff --git ") || (sample.starts_with("--- ") && sample.contains("\n+++ ")) {
        return Some("diff");
    }
    if (sample.starts_with('{') && sample.contains("\":"))
        || (sample.starts_with('[') && sample[1..].trim_start().starts_with('{') && sample.contains("\":"))
    {
        return Some("json");
    }

    let lines: Vec<&str> = sample.lines().map(str::trim_end).filter(|l| !l.is_empty()).collect();
    // Each matching line is one piece of evidence for a language.
    let count = |test: &dyn Fn(&str) -> bool| lines.iter().filter(|l| test(l.trim_start())).count();
    let ends = |l: &str, c: char| l.ends_with(c);
    let candidates: [(&'static str, usize); 8] = [
        (
            "python",
            count(&|l| {
                ((l.starts_with("def ") || l.starts_with("class ") || l.starts_with("if ") || l.starts_with("for "))
                    && ends(l, ':'))
                    || (l.starts_with("from ") && l.contains(" import "))
                    || (l.starts_with("import ") && !l.ends_with(';') && l.split(' ').count() == 2)
                    || l.starts_with("self.")
            }),
        ),
        (
            "javascript",
            count(&|l| {
                ((l.starts_with("const ") || l.starts_with("let ") || l.starts_with("var ")) && l.contains('='))
                    || (l.starts_with("function ") && l.contains('('))
                    || (l.starts_with("import ") && l.contains(" from ") && (l.contains('"') || l.contains('\'')))
                    || l.starts_with("export default")
                    || l.contains(") => {")
                    || l.starts_with("console.")
            }),
        ),
        (
            "cpp",
            count(&|l| {
                l.starts_with("#include ")
                    || l.starts_with("#define ")
                    || l.starts_with("using namespace ")
                    || l.starts_with("int main(")
            }) * 2,
        ),
        (
            "go",
            count(&|l| {
                (l.starts_with("func ") && ends(l, '{'))
                    || (l.starts_with("package ") && l.split(' ').count() == 2)
                    || l.contains(":= ")
            }),
        ),
        (
            "rust",
            count(&|l| {
                ((l.starts_with("fn ") || l.starts_with("pub fn ")) && l.contains('('))
                    || (l.starts_with("use ") && ends(l, ';') && l.contains("::"))
                    || l.starts_with("let mut ")
                    || l.starts_with("impl ") && ends(l, '{')
            }),
        ),
        (
            "sql",
            count(&|l| {
                let u = l.to_ascii_uppercase();
                u.starts_with("SELECT ")
                    && (u.contains(" FROM ") || !u.contains('.'))
                    && (u.contains(',') || u.contains('*') || u.contains(" FROM "))
                    || u.starts_with("CREATE TABLE ")
                    || u.starts_with("INSERT INTO ")
                    || (u.starts_with("FROM ") && l.starts_with("FROM "))
                    || (u.starts_with("WHERE ") && l.starts_with("WHERE "))
            }),
        ),
        (
            "css",
            if sample.contains('{') && sample.contains('}') {
                count(&|l| {
                    ends(l, ';')
                        && l.split_once(": ")
                            .is_some_and(|(k, _)| k.bytes().all(|c| c.is_ascii_lowercase() || c == b'-'))
                })
            } else {
                0
            },
        ),
        (
            "bash",
            count(&|l| {
                l.starts_with("export ") && l.contains('=')
                    || (l.starts_with("if [") && l.contains(']'))
                    || l == "fi"
                    || l == "done"
                    || l.starts_with("echo \"$")
                    || l.starts_with("sudo ")
            }),
        ),
    ];
    let &(language, hits) = candidates.iter().max_by_key(|(_, hits)| *hits)?;
    // Require several pieces of evidence, and enough of the file to look that way.
    (hits >= 3 && hits * 6 >= lines.len()).then_some(language)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_obvious_code() {
        assert_eq!(detect("{\n  \"a\": 1\n}\n"), Some("json"));
        assert_eq!(detect("<!DOCTYPE html>\n<p>x</p>"), Some("xml"));
        assert_eq!(detect("#include <stdio.h>\nint main(void) {\n  return 0;\n}\n"), Some("cpp"));
        assert_eq!(detect("import os\nfrom x import y\n\ndef run():\n    pass\n"), Some("python"));
        assert_eq!(detect("const a = 1;\nlet b = 2;\nconsole.log(a + b);\n"), Some("javascript"));
    }

    #[test]
    fn leaves_prose_and_lists_as_notes() {
        assert_eq!(detect(""), None);
        assert_eq!(detect("Meeting notes\n\n- call Sam\n- send invoice: Tuesday\n- if free: lunch\n"), None);
        assert_eq!(detect("Name: Ada\nRole: Engineer\nStatus: active\n"), None);
        assert_eq!(detect("[ ] one\n[ ] two\n"), None);
    }
}
