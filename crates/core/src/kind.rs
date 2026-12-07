//! How a tab presents its file. Notes are the rich-text editor; Markdown and code are
//! viewer-first (rendered or syntax-highlighted), with editing opt-in.

use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocumentKind {
    Note,
    Markdown,
    /// A language id ("python", "typescript"…); "plaintext" means monospaced, uncolored.
    Code(&'static str),
}

impl DocumentKind {
    pub fn is_viewer(self) -> bool {
        self != DocumentKind::Note
    }

    /// The language used to color the editable source, if any.
    pub fn source_language(self) -> Option<&'static str> {
        match self {
            DocumentKind::Note => None,
            DocumentKind::Markdown => Some("markdown"),
            DocumentKind::Code(l) => Some(l),
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            DocumentKind::Note => "Note",
            DocumentKind::Markdown => "Markdown",
            DocumentKind::Code(l) => language_name(l),
        }
    }

    /// Detects the kind of a file from its name, then its first line, then its contents.
    pub fn detect(path: Option<&Path>, text: &str) -> DocumentKind {
        let Some(path) = path else { return DocumentKind::Note };
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        // ".bashrc" is a name, not an extension, to both Finder and `Path`.
        if matches!(ext.as_str(), "txt" | "text" | "rtf" | "rtfd") && name != "CMakeLists.txt" {
            return DocumentKind::Note;
        }
        if MARKDOWN_EXTENSIONS.contains(&ext.as_str()) {
            return DocumentKind::Markdown;
        }
        let lower = name.to_lowercase();
        if let Some(l) = lookup_file_name(&name).or_else(|| lookup_file_name(&lower)) {
            return DocumentKind::Code(l);
        }
        if name.starts_with("Dockerfile") || name.ends_with(".dockerfile") {
            return DocumentKind::Code("dockerfile");
        }
        if let Some(l) = language_for_extension(&ext).or_else(|| shebang_language(text)) {
            return DocumentKind::Code(l);
        }
        match crate::highlight::detect(text) {
            Some(l) => DocumentKind::Code(l),
            None => DocumentKind::Note,
        }
    }

    /// Whether a link to this local file should open as a tab rather than in another app.
    pub fn opens_in_tab(path: &Path) -> bool {
        DocumentKind::detect(Some(path), "") != DocumentKind::Note || path.extension().is_some_and(|e| e == "txt")
    }
}

pub const MARKDOWN_EXTENSIONS: &[&str] = &["md", "markdown", "mdown", "mkd", "mkdn", "mdwn", "mdx"];

fn lookup_file_name(name: &str) -> Option<&'static str> {
    Some(match name {
        "Makefile" | "makefile" | "GNUmakefile" => "makefile",
        "CMakeLists.txt" => "cmake",
        "Gemfile" | "Rakefile" | "Podfile" | "Fastfile" | "Brewfile" | "Vagrantfile" | "Appfile" | "Dangerfile" => {
            "ruby"
        }
        "Jenkinsfile" => "groovy",
        ".bashrc" | ".bash_profile" | ".zshrc" | ".zprofile" | ".profile" | ".zshenv" | ".env" | ".gitignore"
        | ".dockerignore" => "bash",
        ".gitattributes" | "Procfile" | "LICENSE" => "plaintext",
        ".editorconfig" | ".npmrc" | ".gitconfig" | "Pipfile" => "ini",
        ".htaccess" | "httpd.conf" => "apache",
        "nginx.conf" => "nginx",
        _ => return None,
    })
}

/// (language id, space-separated extensions)
const EXTENSIONS: &[(&str, &str)] = &[
    ("javascript", "js mjs cjs jsx"),
    ("typescript", "ts mts cts tsx"),
    ("python", "py pyw pyi pyx"),
    ("ruby", "rb rake gemspec ru podspec"),
    ("java", "java"),
    ("kotlin", "kt kts"),
    ("swift", "swift"),
    ("objectivec", "m mm"),
    ("c", "c"),
    ("cpp", "h hh hpp hxx h++ cc cpp cxx c++ ino ipp tpp"),
    ("csharp", "cs csx"),
    ("go", "go"),
    ("rust", "rs"),
    ("php", "php phtml php3 php4 php5 phps"),
    (
        "xml",
        "html htm xhtml xml plist svg xsd xsl xslt rss atom csproj vbproj fsproj storyboard xib vue svelte astro erb ejs jsp aspx cshtml razor wsdl",
    ),
    ("css", "css"),
    ("scss", "scss sass"),
    ("less", "less"),
    ("json", "json jsonc json5 geojson webmanifest har ipynb babelrc eslintrc prettierrc jsonl"),
    ("yaml", "yaml yml"),
    ("ini", "toml ini cfg conf cnf inf"),
    ("properties", "properties"),
    ("bash", "sh bash zsh fish ksh command"),
    ("powershell", "ps1 psm1 psd1"),
    ("dos", "bat cmd"),
    ("sql", "sql psql mysql pgsql"),
    ("graphql", "graphql gql"),
    ("r", "r rmd"),
    ("lua", "lua"),
    ("perl", "pl pm t pod"),
    ("dart", "dart"),
    ("scala", "scala sc sbt"),
    ("haskell", "hs lhs"),
    ("elixir", "ex exs"),
    ("erlang", "erl hrl"),
    ("clojure", "clj cljs cljc edn"),
    ("groovy", "groovy gvy"),
    ("gradle", "gradle"),
    ("julia", "jl"),
    ("ocaml", "ml mli"),
    ("fsharp", "fs fsi fsx"),
    ("latex", "tex sty cls bib"),
    ("protobuf", "proto"),
    ("cmake", "cmake"),
    ("vim", "vim vimrc"),
    ("x86asm", "asm nasm"),
    ("armasm", "s"),
    ("fortran", "f f90 f95 f03 for"),
    ("delphi", "pas dpr lpr"),
    ("lisp", "lisp lsp el cl"),
    ("scheme", "scm ss rkt"),
    ("tcl", "tcl"),
    ("verilog", "v sv svh vh"),
    ("vhdl", "vhd vhdl"),
    ("nim", "nim nims"),
    ("crystal", "cr"),
    ("d", "d"),
    ("coffeescript", "coffee"),
    ("handlebars", "hbs handlebars mustache"),
    ("twig", "twig"),
    ("django", "jinja jinja2 j2 djhtml"),
    ("http", "http"),
    ("diff", "diff patch"),
    ("makefile", "mk mak"),
    ("vbnet", "vb"),
    ("wasm", "wat wast"),
    ("elm", "elm"),
    ("reasonml", "re rei"),
    ("llvm", "ll"),
    ("glsl", "glsl vert frag geom comp"),
    ("haxe", "hx"),
    ("applescript", "applescript"),
    ("actionscript", "as"),
    ("ada", "adb ads"),
    ("smalltalk", "st"),
    ("awk", "awk"),
    ("prolog", "pro"),
    ("plaintext", "log csv tsv lock"),
];

pub fn language_for_extension(ext: &str) -> Option<&'static str> {
    if ext.is_empty() {
        return None;
    }
    EXTENSIONS.iter().find(|(_, list)| list.split(' ').any(|e| e == ext)).map(|(l, _)| *l)
}

/// Every extension the app can open as code or Markdown (used to register file types).
pub fn all_extensions() -> impl Iterator<Item = &'static str> {
    MARKDOWN_EXTENSIONS.iter().copied().chain(EXTENSIONS.iter().flat_map(|(_, list)| list.split(' ')))
}

fn shebang_language(text: &str) -> Option<&'static str> {
    if !text.starts_with("#!") {
        return None;
    }
    let first = text.split('\n').next().unwrap_or("").to_lowercase();
    const TABLE: &[(&str, &str)] = &[
        ("python", "python"),
        ("node", "javascript"),
        ("deno", "typescript"),
        ("ts-node", "typescript"),
        ("bash", "bash"),
        ("zsh", "bash"),
        ("/sh", "bash"),
        (" sh", "bash"),
        ("fish", "bash"),
        ("ruby", "ruby"),
        ("perl", "perl"),
        ("php", "php"),
        ("osascript", "applescript"),
        ("swift", "swift"),
        ("lua", "lua"),
        ("rscript", "r"),
        ("julia", "julia"),
        ("pwsh", "powershell"),
    ];
    TABLE.iter().find(|(needle, _)| first.contains(needle)).map(|(_, l)| *l)
}

pub fn language_name(id: &str) -> &'static str {
    match id {
        "actionscript" => "ActionScript",
        "ada" => "Ada",
        "apache" => "Apache config",
        "applescript" => "AppleScript",
        "armasm" => "ARM Assembly",
        "awk" => "Awk",
        "bash" => "Bash",
        "c" => "C",
        "clojure" => "Clojure",
        "cmake" => "CMake",
        "coffeescript" => "CoffeeScript",
        "cpp" => "C++",
        "crystal" => "Crystal",
        "csharp" => "C#",
        "css" => "CSS",
        "d" => "D",
        "dart" => "Dart",
        "delphi" => "Delphi",
        "diff" => "Diff",
        "django" => "Django",
        "dockerfile" => "Dockerfile",
        "dos" => "Batch file (DOS)",
        "elixir" => "Elixir",
        "elm" => "Elm",
        "erlang" => "Erlang",
        "fortran" => "Fortran",
        "fsharp" => "F#",
        "glsl" => "GLSL",
        "go" => "Go",
        "gradle" => "Gradle",
        "graphql" => "GraphQL",
        "groovy" => "Groovy",
        "handlebars" => "Handlebars",
        "haskell" => "Haskell",
        "haxe" => "Haxe",
        "http" => "HTTP",
        "ini" => "TOML, also INI",
        "java" => "Java",
        "javascript" => "JavaScript",
        "json" => "JSON",
        "julia" => "Julia",
        "kotlin" => "Kotlin",
        "latex" => "LaTeX",
        "less" => "Less",
        "lisp" => "Lisp",
        "llvm" => "LLVM IR",
        "lua" => "Lua",
        "makefile" => "Makefile",
        "markdown" => "Markdown",
        "nginx" => "Nginx config",
        "nim" => "Nim",
        "objectivec" => "Objective-C",
        "ocaml" => "OCaml",
        "perl" => "Perl",
        "php" => "php",
        "powershell" => "PowerShell",
        "prolog" => "Prolog",
        "properties" => ".properties",
        "protobuf" => "Protocol Buffers",
        "python" => "Python",
        "r" => "R",
        "reasonml" => "ReasonML",
        "ruby" => "Ruby",
        "rust" => "Rust",
        "scala" => "Scala",
        "scheme" => "Scheme",
        "scss" => "SCSS",
        "smalltalk" => "Smalltalk",
        "sql" => "SQL",
        "swift" => "Swift",
        "tcl" => "Tcl",
        "twig" => "Twig",
        "typescript" => "TypeScript",
        "vbnet" => "Visual Basic .NET",
        "verilog" => "Verilog",
        "vhdl" => "VHDL",
        "vim" => "Vim Script",
        "wasm" => "WebAssembly",
        "x86asm" => "Intel x86 Assembly",
        "xml" => "HTML / XML",
        "yaml" => "YAML",
        _ => "Plain Text",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn detect(name: &str) -> DocumentKind {
        DocumentKind::detect(Some(Path::new(name)), "")
    }

    #[test]
    fn detects_by_name_and_extension() {
        assert_eq!(detect("/x/a.txt"), DocumentKind::Note);
        assert_eq!(detect("/x/a.RTF"), DocumentKind::Note);
        assert_eq!(
            DocumentKind::detect(Some(Path::new("/x/a.RTFD")), "#!/usr/bin/env python3\nprint(1)\n"),
            DocumentKind::Note,
        );
        assert_eq!(detect("/x/a.MD"), DocumentKind::Markdown);
        assert_eq!(detect("/x/main.rs"), DocumentKind::Code("rust"));
        assert_eq!(detect("/x/Makefile"), DocumentKind::Code("makefile"));
        assert_eq!(detect("/x/.zshrc"), DocumentKind::Code("bash"));
        assert_eq!(detect("/x/Dockerfile.dev"), DocumentKind::Code("dockerfile"));
        assert_eq!(detect("/x/api.dockerfile"), DocumentKind::Code("dockerfile"));
        assert_eq!(detect("/x/CMakeLists.txt"), DocumentKind::Code("cmake"));
        assert_eq!(detect("/x/server.log"), DocumentKind::Code("plaintext"));
        assert_eq!(DocumentKind::detect(None, "x"), DocumentKind::Note);
    }

    #[test]
    fn detects_shebangs_and_leaves_prose_alone() {
        let k = DocumentKind::detect(Some(Path::new("/x/run")), "#!/usr/bin/env python3\nprint(1)\n");
        assert_eq!(k, DocumentKind::Code("python"));
        let prose = "Remember to call the bank tomorrow.\nAlso: eggs, milk and bread (the good one).\n";
        assert_eq!(DocumentKind::detect(Some(Path::new("/x/todo")), prose), DocumentKind::Note);
    }

    #[test]
    fn every_known_extension_has_a_name_and_a_highlighter() {
        for (lang, _) in EXTENSIONS {
            if *lang != "plaintext" {
                assert_ne!(language_name(lang), "Plain Text", "{lang}");
                assert!(crate::highlight::supports(lang), "{lang}");
            }
        }
    }
}
