use super::*;

/// The role covering the first occurrence of `needle` (its first character).
fn role_of(text: &str, language: &str, needle: &str) -> Option<Role> {
    let at = crate::text::utf16_len(&text[..text.find(needle).expect("needle in text")]);
    highlight(text, language)?.iter().find(|t| t.start <= at && at < t.start + t.len).map(|t| t.role)
}

#[track_caller]
fn check(language: &str, text: &str, expected: &[(&str, Option<Role>)]) {
    for (needle, role) in expected {
        assert_eq!(role_of(text, language, needle), *role, "{language}: {needle:?}");
    }
}

#[test]
fn javascript() {
    use Role::*;
    check(
        "javascript",
        "// c\nconst RE = /a[/]b/gi; class Foo { run() { return this.x / 2 + \"s\"; } }\nconst t = `a ${b} c`;",
        &[
            ("// c", Some(Comment)),
            ("const", Some(Keyword)),
            ("RE", Some(Variable)),
            ("/a[/]b/gi", Some(Regexp)),
            ("Foo", Some(Type)),
            ("run", Some(Function)),
            ("this", Some(Keyword)),
            ("/ 2", Some(Operator)),
            ("\"s\"", Some(String)),
            ("`a ", Some(String)),
            ("{ run", Some(Bracket)),
        ],
    );
}

#[test]
fn python_and_rust() {
    use Role::*;
    check(
        "python",
        "@dec\ndef greet(name):\n    \"\"\"Doc\n    more\"\"\"\n    return f\"hi {name}\" if None else len(name)  # c\n",
        &[
            ("@dec", Some(Meta)),
            ("greet", Some(Function)),
            ("more", Some(String)),
            ("f\"hi", Some(String)),
            ("None", Some(Number)),
            ("len", Some(Builtin)),
            ("# c", Some(Comment)),
        ],
    );
    check(
        "rust",
        "#[derive(Debug)]\nstruct A<'a> { x: &'a str }\nfn main() { let c = 'x'; println!(\"{c}\"); }\n/* a /* b */ c */ fn z() {}",
        &[
            ("#[derive", Some(Meta)),
            ("A<", Some(Type)),
            ("'a>", Some(Meta)),
            ("str }", Some(Type)),
            ("main", Some(Function)),
            ("'x'", Some(String)),
            ("println", Some(Builtin)),
            ("c */", Some(Comment)),
            ("z()", Some(Function)),
        ],
    );
}

#[test]
fn c_preprocessor_and_shell() {
    use Role::*;
    check(
        "cpp",
        "#include <vector>\n#define N 4 // n\nint x = N;",
        &[
            ("#include", Some(Meta)),
            ("<vector>", Some(String)),
            ("#define", Some(Meta)),
            ("// n", Some(Comment)),
            ("int", Some(Type)),
        ],
    );
    check(
        "bash",
        "echo \"$HOME\" ${X} # c\nif [ -f a#b ]; then ubuntu-latest; fi\n",
        &[
            ("echo", Some(Builtin)),
            ("\"$HOME", Some(String)),
            ("${X}", Some(Variable)),
            ("# c", Some(Comment)),
            ("a#b", None),
            ("fi", Some(Keyword)),
            ("-latest", None),
        ],
    );
}

#[test]
fn data_formats() {
    use Role::*;
    check(
        "json",
        "{\"k\": \"v\", \"n\": -1.5e3, \"b\": true}",
        &[
            ("\"k\"", Some(Attribute)),
            ("\"v\"", Some(String)),
            ("-1.5e3", Some(Number)),
            ("true", Some(Number)),
            ("{", Some(Bracket)),
        ],
    );
    check(
        "yaml",
        "# c\nname: Blankr\nlist:\n  - 42\n  - \"x\" # t\nrun: |\n  echo hi\nafter: yes\n",
        &[
            ("# c", Some(Comment)),
            ("name:", Some(Attribute)),
            ("Blankr", Some(String)),
            ("- 42", Some(Keyword)),
            ("42", Some(Number)),
            ("# t", Some(Comment)),
            ("echo hi", Some(String)),
            ("after", Some(Attribute)),
        ],
    );
    check(
        "ini",
        "[package]\nname = \"x\" # c\nn = 3\narr = [\n  \"a\",\n]\n",
        &[
            ("[package]", Some(Heading)),
            ("name", Some(Attribute)),
            ("\"x\"", Some(String)),
            ("# c", Some(Comment)),
            ("3", Some(Number)),
            ("\"a\"", Some(String)),
        ],
    );
    check(
        "diff",
        "@@ -1 +1 @@\n-old\n+new\n",
        &[("@@", Some(Meta)), ("-old", Some(Deletion)), ("+new", Some(Addition))],
    );
    check(
        "properties",
        "# c\na.b=value\n",
        &[("# c", Some(Comment)), ("a.b", Some(Attribute)), ("value", Some(String))],
    );
}

#[test]
fn markup_and_css() {
    use Role::*;
    check(
        "xml",
        "<!DOCTYPE html><!-- c --><a href=\"x\" disabled>&amp; hi</a><script>const a = 1;</script><style>p { color: #fff; }</style>",
        &[
            ("<!DOCTYPE", Some(Meta)),
            ("<!--", Some(Comment)),
            ("a href", Some(Tag)),
            ("href", Some(Attribute)),
            ("\"x\"", Some(String)),
            ("disabled", Some(Attribute)),
            ("&amp;", Some(Number)),
            ("hi", None),
            ("const", Some(Keyword)),
            ("color", Some(Attribute)),
            ("#fff", Some(Number)),
        ],
    );
    check(
        "scss",
        "$c: red;\n.card:hover, #id > a { margin: 0 4px !important; // c\n  &:focus { width: calc(100% - 2em) } }\n@media screen {}",
        &[
            ("$c", Some(Variable)),
            (".card", Some(Tag)),
            (":hover", Some(Attribute)),
            ("#id", Some(Tag)),
            ("margin", Some(Attribute)),
            ("4px", Some(Number)),
            ("!important", Some(Meta)),
            ("// c", Some(Comment)),
            ("calc", Some(Builtin)),
            ("@media", Some(Keyword)),
        ],
    );
}

#[test]
fn markdown_source() {
    use Role::*;
    check(
        "markdown",
        "# Title\n**bold** and *it* `code` [text](http://x)\n> q\n- item\n```\nfenced\n```\nsnake_case_word\n",
        &[
            ("# Title", Some(Heading)),
            ("**bold", Some(Strong)),
            ("*it*", Some(Emphasis)),
            ("`code`", Some(String)),
            ("text](", Some(String)),
            ("http", Some(Link)),
            ("> q", Some(Comment)),
            ("- item", Some(Keyword)),
            ("fenced", Some(String)),
            ("_case", None),
        ],
    );
}

#[test]
fn offsets_are_utf16_and_text_is_covered_in_order() {
    let tokens = highlight("// é😀\nlet x = \"ü\";", "javascript").unwrap();
    assert_eq!(tokens[0], Token { start: 0, len: 6, role: Role::Comment });
    assert_eq!(tokens[1], Token { start: 7, len: 3, role: Role::Keyword });
}

#[test]
fn unknown_plain_and_huge_inputs_are_left_alone() {
    assert_eq!(highlight("x", "plaintext"), None);
    assert_eq!(highlight("x", "nope"), None);
    assert_eq!(highlight(&"a".repeat(MAX_HIGHLIGHT_BYTES + 1), "c"), None);
    assert_eq!(highlight_html("<a> & b", "nope"), "&lt;a&gt; &amp; b");
}

/// Malformed input must never panic, split a character, or produce overlapping spans.
#[test]
fn survives_garbage_in_every_language() {
    let pieces = [
        "\"",
        "'",
        "`",
        "/",
        "*",
        "\\",
        "<",
        ">",
        "&",
        "#",
        "$",
        "{",
        "}",
        "[",
        "]",
        "(",
        ")",
        ":",
        ";",
        "=",
        "-",
        "+",
        "!",
        "@",
        "%",
        "|",
        "?",
        ".",
        ",",
        "\n",
        " ",
        "é",
        "😀",
        "\u{2610}",
        "a",
        "R",
        "0",
        "x",
        "e",
        "_",
        "\"\"\"",
        "/*",
        "*/",
        "<!--",
        "-->",
        "<script>",
        "<style>",
        "```",
        "#include ",
        "def ",
        "r#\"",
    ];
    let languages = [
        "javascript",
        "typescript",
        "python",
        "ruby",
        "java",
        "kotlin",
        "swift",
        "c",
        "cpp",
        "objectivec",
        "csharp",
        "go",
        "rust",
        "php",
        "bash",
        "dockerfile",
        "makefile",
        "cmake",
        "sql",
        "graphql",
        "protobuf",
        "lua",
        "perl",
        "powershell",
        "dos",
        "r",
        "dart",
        "scala",
        "groovy",
        "gradle",
        "haskell",
        "elm",
        "elixir",
        "erlang",
        "clojure",
        "lisp",
        "scheme",
        "julia",
        "ocaml",
        "reasonml",
        "fsharp",
        "nim",
        "crystal",
        "d",
        "coffeescript",
        "vbnet",
        "delphi",
        "fortran",
        "ada",
        "vhdl",
        "verilog",
        "glsl",
        "haxe",
        "actionscript",
        "x86asm",
        "armasm",
        "llvm",
        "wasm",
        "nginx",
        "apache",
        "http",
        "applescript",
        "tcl",
        "vim",
        "awk",
        "prolog",
        "smalltalk",
        "xml",
        "handlebars",
        "twig",
        "django",
        "css",
        "scss",
        "less",
        "json",
        "yaml",
        "ini",
        "properties",
        "markdown",
        "diff",
        "latex",
    ];
    // A small deterministic generator keeps failures reproducible.
    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    for round in 0..600 {
        let mut text = std::string::String::new();
        for _ in 0..(round % 40) + 1 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            text.push_str(pieces[(seed % pieces.len() as u64) as usize]);
        }
        let units = crate::text::utf16_len(&text);
        for language in languages {
            assert!(supports(language), "{language}");
            let mut end = 0;
            for t in highlight(&text, language).expect(language) {
                assert!(
                    t.start >= end && t.len > 0 && t.start + t.len <= units,
                    "{language}: bad span {t:?} in {text:?}"
                );
                end = t.start + t.len;
            }
        }
    }
}
