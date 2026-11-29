//! Word lists and rules for each language handled by the shared scanner.

use super::code::{BASE, Lang, Quote, flag::*, q, qm, raw};

const C_QUOTES: &[Quote] = &[q("\"", "\""), q("'", "'")];
const JS_QUOTES: &[Quote] = &[q("\"", "\""), q("'", "'"), qm("`", "`")];
const HASH: &[&str] = &["#"];
const SLASH: &[&str] = &["//"];
const DASH: &[&str] = &["--"];
const SEMI: &[&str] = &[";"];
const NO_BLOCK: &[(&str, &str)] = &[];
const ML_BLOCK: &[(&str, &str)] = &[("(*", "*)")];

const JS_KEYWORDS: &str = "as async await break case catch class const continue debugger default delete do else enum export extends finally for from function get global console if implements import in instanceof interface let new of package private protected public return set static super switch this throw try typeof var void while with yield";
const JS_BUILTINS: &str = "window document module require globalThis setTimeout setInterval clearTimeout clearInterval parseInt parseFloat isNaN encodeURIComponent decodeURIComponent exports arguments";

const SHELL_KEYWORDS: &str =
    "if then else elif fi for while until do done in case esac function select time return break continue";
const SHELL_BUILTINS: &str = "alias bg bind builtin caller cd command compgen complete declare dirs disown echo enable eval exec exit export fc fg getopts hash help history jobs kill let local logout mapfile popd printf pushd pwd read readarray readonly set shift shopt source suspend test times trap type typeset ulimit umask unalias unset wait basename cat chmod chown cp curl cut date dirname grep head ln ls mkdir mktemp mv rm rmdir sed sleep sort tail tar touch tr uniq wc awk find xargs";

const C_KEYWORDS: &str = "auto break case const continue default do else enum extern for goto if inline register restrict return sizeof static struct switch typedef union volatile while _Alignas _Alignof _Atomic _Generic _Noreturn _Static_assert _Thread_local";
const C_TYPES: &str = "void char short int long float double signed unsigned bool size_t ssize_t ptrdiff_t int8_t int16_t int32_t int64_t uint8_t uint16_t uint32_t uint64_t intptr_t uintptr_t wchar_t char16_t char32_t FILE";

static LANGUAGES: &[Lang] = &[
    Lang {
        names: "javascript js",
        keywords: JS_KEYWORDS,
        literals: "true false null undefined NaN Infinity",
        builtins: JS_BUILTINS,
        type_intro: "class extends interface new instanceof implements",
        func_intro: "function",
        quotes: JS_QUOTES,
        flags: CALLS | CAPS_TYPES | REGEX | CONSTANTS | AT_META | PROPERTIES | INTERPOLATE,
        ..BASE
    },
    Lang {
        names: "typescript ts",
        keywords: "as async await break case catch class const continue debugger declare default delete do else enum export extends finally for from function get global console if implements import in infer instanceof interface is keyof let namespace new of package private protected public readonly return satisfies set static super switch this throw try type typeof var void while with yield abstract override",
        literals: "true false null undefined NaN Infinity",
        types: "string number boolean any unknown never object symbol bigint",
        builtins: JS_BUILTINS,
        type_intro: "class extends interface new instanceof implements type enum namespace",
        func_intro: "function",
        quotes: JS_QUOTES,
        flags: CALLS | CAPS_TYPES | REGEX | CONSTANTS | AT_META | PROPERTIES | INTERPOLATE,
        ..BASE
    },
    Lang {
        names: "python py",
        keywords: "and as assert async await break case class continue def del elif else except finally for from global if import in is lambda match nonlocal not or pass raise return try while with yield",
        literals: "True False None Ellipsis NotImplemented",
        builtins: "abs all any ascii bin bool breakpoint bytearray bytes callable chr classmethod compile complex delattr dict dir divmod enumerate eval exec filter float format frozenset getattr globals hasattr hash help hex id input int isinstance issubclass iter len list locals map max memoryview min next object oct open ord pow print property range repr reversed round set setattr slice sorted staticmethod str sum super tuple type vars zip",
        type_intro: "class",
        func_intro: "def",
        line_comments: HASH,
        block_comments: NO_BLOCK,
        quotes: &[qm("\"\"\"", "\"\"\""), qm("'''", "'''"), q("\"", "\""), q("'", "'")],
        flags: AT_META,
        ..BASE
    },
    Lang {
        names: "ruby rb",
        keywords: "alias and begin break case class def defined do else elsif end ensure for if in module next not or redo rescue retry return self super then undef unless until when while yield",
        literals: "true false nil",
        builtins: "include extend require require_relative attr_accessor attr_reader attr_writer private protected public raise lambda proc",
        type_intro: "class module",
        func_intro: "def",
        line_comments: HASH,
        block_comments: &[("=begin", "=end")],
        quotes: &[q("\"", "\""), q("'", "'"), qm("`", "`")],
        flags: CAPS_TYPES | REGEX | SYMBOLS | DOLLAR_VARS | AT_META | AT_VARIABLE,
        ..BASE
    },
    Lang {
        names: "java",
        keywords: "abstract assert break case catch class const continue default do else enum exports extends final finally for goto if implements import instanceof interface module native new non-sealed open opens package permits private protected provides public record requires return sealed static strictfp super switch synchronized this throw throws to transient transitive try uses var volatile while with yield boolean byte char double float int long short void",
        literals: "true false null",
        type_intro: "class interface enum record extends implements",
        flags: DEFINITIONS | AT_META,
        quotes: &[qm("\"\"\"", "\"\"\""), q("\"", "\""), q("'", "'")],
        ..BASE
    },
    Lang {
        names: "kotlin kt",
        keywords: "abstract actual annotation as break by catch class companion const constructor continue crossinline data delegate do dynamic else enum expect external final finally for fun get if import in infix init inline inner interface internal is lateinit noinline object open operator out override package private protected public reified return sealed set super suspend tailrec this throw try typealias typeof val var vararg when where while",
        literals: "true false null",
        types: "Any Boolean Byte Char Double Float Int Long Nothing Short String Unit",
        type_intro: "class interface object typealias",
        func_intro: "fun",
        quotes: &[raw("\"\"\"", "\"\"\""), q("\"", "\""), q("'", "'")],
        flags: CALLS | CAPS_TYPES | AT_META,
        ..BASE
    },
    Lang {
        names: "swift",
        keywords: "actor any as associatedtype associativity async await borrowing break case catch class consuming continue convenience default defer deinit didSet do dynamic else enum extension fallthrough fileprivate final for func get guard if import in indirect infix init inout internal is isolated lazy let macro mutating nonisolated nonmutating open operator optional override postfix precedence precedencegroup prefix private protocol public repeat required rethrows return self Self set some static struct subscript super switch throw throws try typealias unowned var weak where while willSet _ copy Any",
        literals: "true false nil",
        builtins: "print debugPrint assert assertionFailure fatalError precondition preconditionFailure min max abs zip stride type swap readLine",
        type_intro: "class struct enum protocol extension typealias actor associatedtype",
        func_intro: "func macro",
        quotes: &[raw("#\"\"\"", "\"\"\"#"), raw("#\"", "\"#"), qm("\"\"\"", "\"\"\""), q("\"", "\"")],
        flags: CAPS_TYPES | AT_META | AT_KEYWORD | NESTED_COMMENTS,
        ..BASE
    },
    Lang {
        names: "c h",
        keywords: C_KEYWORDS,
        literals: "true false NULL",
        types: C_TYPES,
        builtins: "printf fprintf sprintf snprintf scanf malloc calloc realloc free memcpy memmove memset strlen strcpy strncpy strcmp strncmp exit abort assert fopen fclose",
        type_intro: "struct union enum",
        quotes: C_QUOTES,
        flags: CALLS | PREPROCESSOR,
        ..BASE
    },
    Lang {
        names: "cpp c++ cc hpp",
        keywords: "alignas alignof and asm auto break case catch class co_await co_return co_yield concept const consteval constexpr constinit const_cast continue decltype default delete do dynamic_cast else enum explicit export extern final for friend goto if inline mutable namespace new noexcept not operator or override private protected public register reinterpret_cast requires return sizeof static static_assert static_cast struct switch template this thread_local throw try typedef typeid typename union using virtual volatile while",
        literals: "true false nullptr NULL",
        types: C_TYPES,
        builtins: "std string vector map unordered_map set array deque list pair tuple optional variant unique_ptr shared_ptr weak_ptr make_unique make_shared cout cin cerr endl printf malloc free memcpy",
        type_intro: "class struct union enum namespace concept",
        quotes: &[raw("R\"(", ")\""), q("\"", "\""), q("'", "'")],
        flags: CALLS | PREPROCESSOR,
        ..BASE
    },
    Lang {
        names: "objectivec objc",
        keywords: "auto break case const continue default do else enum extern for goto if inline return sizeof static struct switch typedef union volatile while self super in @interface @implementation @end @property @protocol @class @selector @synthesize @dynamic @autoreleasepool @try @catch @finally @throw @optional @required @public @private @import nonatomic strong weak copy assign readonly readwrite",
        literals: "true false YES NO nil NULL",
        types: "void char short int long float double signed unsigned BOOL id instancetype NSInteger NSUInteger CGFloat SEL IMP Class",
        type_intro: "struct enum union",
        quotes: &[q("@\"", "\""), q("\"", "\""), q("'", "'")],
        flags: CALLS | CAPS_TYPES | AT_META | PREPROCESSOR,
        ..BASE
    },
    Lang {
        names: "csharp cs",
        keywords: "abstract add alias as ascending async await base break by case catch checked class const continue default delegate descending do else enum event explicit extern finally fixed for foreach from get global goto group if implicit in init interface internal into is join let lock nameof namespace new notnull on operator orderby out override params partial private protected public readonly record ref remove required return sealed select set sizeof stackalloc static struct switch this throw try typeof unchecked unsafe unmanaged using value var virtual volatile when where while with yield void",
        literals: "true false null default",
        builtins: "bool byte char decimal double dynamic float int long nint nuint object sbyte short string uint ulong ushort",
        type_intro: "class struct interface enum record",
        func_intro: "namespace",
        quotes: &[
            raw("\"\"\"", "\"\"\""),
            raw("@\"", "\""),
            raw("$@\"", "\""),
            q("$\"", "\""),
            q("\"", "\""),
            q("'", "'"),
        ],
        flags: DEFINITIONS | PREPROCESSOR,
        ..BASE
    },
    Lang {
        names: "go golang",
        keywords: "break case chan const continue default defer else fallthrough for func go goto if import interface map package range return select struct switch type var",
        literals: "true false nil iota",
        types: "any bool byte comparable complex64 complex128 error float32 float64 int int8 int16 int32 int64 rune string uint uint8 uint16 uint32 uint64 uintptr",
        builtins: "append cap clear close complex copy delete imag len make max min new panic print println real recover",
        func_intro: "func",
        quotes: &[q("\"", "\""), q("'", "'"), raw("`", "`")],
        flags: 0,
        ..BASE
    },
    Lang {
        names: "rust rs",
        keywords: "abstract as async await become box break const continue crate do dyn else enum extern final fn for if impl in let loop macro match mod move mut override priv pub ref return self Self static struct super trait try type typeof union unsafe unsized use virtual where while yield",
        literals: "true false None",
        types: "i8 i16 i32 i64 i128 isize u8 u16 u32 u64 u128 usize f32 f64 bool char str String Vec Box Option Result Rc Arc Cell RefCell HashMap HashSet BTreeMap",
        builtins: "assert assert_eq assert_ne debug_assert println print eprintln eprint format vec panic todo unimplemented unreachable write writeln include_str include_bytes concat env cfg dbg",
        type_intro: "struct enum trait type union impl",
        func_intro: "fn",
        quotes: &[raw("r##\"", "\"##"), raw("r#\"", "\"#"), raw("br#\"", "\"#"), qm("\"", "\""), q("'", "'")],
        flags: CALLS | TICK_NAMES | HASH_ATTR | NESTED_COMMENTS | LET_VARIABLE,
        ..BASE
    },
    Lang {
        names: "php",
        keywords: "abstract and array as break callable case catch class clone const continue declare default do echo else elseif empty enddeclare endfor endforeach endif endswitch endwhile enum extends final finally fn for foreach function global goto if implements include include_once instanceof insteadof interface isset list match namespace new or print private protected public readonly require require_once return static switch throw trait try unset use var while xor yield int float string bool void mixed iterable object never self parent",
        literals: "true false null TRUE FALSE NULL",
        func_intro: "function class interface trait enum extends implements",
        line_comments: &["//", "#"],
        flags: CALLS | DOLLAR_VARS,
        ..BASE
    },
    Lang {
        names: "bash sh zsh shell",
        keywords: SHELL_KEYWORDS,
        literals: "true false",
        builtins: SHELL_BUILTINS,
        line_comments: HASH,
        block_comments: NO_BLOCK,
        quotes: &[qm("\"", "\""), raw("'", "'")],
        flags: DOLLAR_VARS | DASH_IDENT | COMMENT_NEEDS_SPACE | INTERPOLATE | DEFINITIONS,
        ..BASE
    },
    Lang {
        names: "dockerfile docker",
        keywords: "from run cmd label maintainer expose env add copy entrypoint volume user workdir arg onbuild stopsignal healthcheck shell as",
        builtins: SHELL_BUILTINS,
        line_comments: HASH,
        block_comments: NO_BLOCK,
        flags: DOLLAR_VARS | NO_CASE | DASH_IDENT | COMMENT_NEEDS_SPACE,
        ..BASE
    },
    Lang {
        names: "makefile make",
        keywords: "define endef include sinclude override export unexport ifdef ifndef ifeq ifneq else endif vpath private",
        builtins: "subst patsubst strip findstring filter sort word words wordlist firstword lastword dir notdir suffix basename addsuffix addprefix join wildcard realpath abspath foreach call value eval origin flavor shell error warning info if or and",
        line_comments: HASH,
        block_comments: NO_BLOCK,
        flags: DOLLAR_VARS | DASH_IDENT,
        ..BASE
    },
    Lang {
        names: "cmake",
        keywords: "add_compile_definitions add_compile_options add_custom_command add_custom_target add_definitions add_dependencies add_executable add_library add_subdirectory add_test cmake_minimum_required cmake_policy configure_file else elseif endforeach endfunction endif endmacro endwhile execute_process file find_library find_package find_path find_program foreach function if include include_directories install link_directories link_libraries list macro message option project return set set_property set_target_properties string target_compile_definitions target_compile_features target_compile_options target_include_directories target_link_libraries unset while",
        literals: "ON OFF TRUE FALSE",
        line_comments: HASH,
        block_comments: &[("#[[", "]]")],
        flags: DOLLAR_VARS | NO_CASE,
        ..BASE
    },
    Lang {
        names: "sql",
        keywords: "add all alter analyze and any as asc begin between by cascade case cast check column commit constraint create cross database declare default delete desc distinct drop each else end except exists explain foreign for from full function grant group having if ilike in index inner insert intersect into is join key left like limit natural not null offset on or order outer over partition primary procedure references replace returning revoke right rollback row rows schema select set table then to transaction trigger truncate union unique update using values view when where window with without",
        literals: "true false unknown",
        types: "bigint binary bit blob boolean char character clob date datetime decimal double float int integer interval json jsonb nchar numeric nvarchar real serial smallint text time timestamp tinyint uuid varbinary varchar",
        builtins: "abs avg ceil coalesce concat count current_date current_timestamp dense_rank extract floor greatest lag lead least length lower max min mod now nullif rank round row_number substring sum trim upper",
        line_comments: DASH,
        quotes: &[qm("'", "'"), q("\"", "\""), q("`", "`")],
        flags: NO_CASE,
        ..BASE
    },
    Lang {
        names: "graphql gql",
        keywords: "query mutation subscription fragment on schema scalar type interface union enum input extend directive implements repeatable",
        literals: "true false null",
        types: "Int Float String Boolean ID",
        type_intro: "type interface union enum input scalar fragment",
        func_intro: "query mutation subscription",
        line_comments: HASH,
        block_comments: NO_BLOCK,
        quotes: &[raw("\"\"\"", "\"\"\""), q("\"", "\"")],
        flags: CALLS | AT_META | DOLLAR_VARS,
        ..BASE
    },
    Lang {
        names: "protobuf proto",
        keywords: "enum extend extensions import message oneof option optional package public repeated required reserved returns rpc service stream syntax to map weak",
        literals: "true false",
        types: "bool bytes double fixed32 fixed64 float int32 int64 sfixed32 sfixed64 sint32 sint64 string uint32 uint64",
        type_intro: "message enum service",
        func_intro: "rpc",
        ..BASE
    },
    Lang {
        names: "lua",
        keywords: "and break do else elseif end for function goto if in local not or repeat return then until while",
        literals: "true false nil",
        builtins: "assert collectgarbage dofile error getmetatable ipairs load loadfile next pairs pcall print rawequal rawget rawlen rawset require select setmetatable tonumber tostring type xpcall string table math io os coroutine self",
        func_intro: "function",
        line_comments: DASH,
        block_comments: &[("--[[", "]]")],
        quotes: &[q("\"", "\""), q("'", "'"), raw("[[", "]]")],
        ..BASE
    },
    Lang {
        names: "perl pl",
        keywords: "and bless chomp chop continue die do else elsif eq for foreach ge gt if last le local lt my ne next no not or our package print printf redo ref require return say sub unless until use wantarray warn while",
        builtins: "chdir chmod chown close defined delete each exists exit join keys lc length map open pop push reverse shift sort splice split sprintf substr uc unshift values",
        func_intro: "sub",
        line_comments: HASH,
        block_comments: &[("=pod", "=cut"), ("=head1", "=cut")],
        flags: DOLLAR_VARS | REGEX | COMMENT_NEEDS_SPACE,
        ..BASE
    },
    Lang {
        names: "powershell pwsh ps1",
        keywords: "begin break catch class continue data define do dynamicparam else elseif end enum exit filter finally for foreach from function if in param process return static switch throw trap try until using var while workflow",
        literals: "$true $false $null",
        builtins: "Get-ChildItem Get-Content Set-Content Write-Host Write-Output Write-Error New-Item Remove-Item Copy-Item Move-Item Test-Path Join-Path ForEach-Object Where-Object Select-Object Sort-Object Get-Item Invoke-WebRequest Start-Process Import-Module",
        func_intro: "function",
        line_comments: HASH,
        block_comments: &[("<#", "#>")],
        quotes: &[raw("@\"", "\"@"), raw("@'", "'@"), q("\"", "\""), raw("'", "'")],
        flags: DOLLAR_VARS | NO_CASE | DASH_IDENT,
        ..BASE
    },
    Lang {
        names: "dos bat cmd",
        keywords: "if else goto for in do call exit setlocal endlocal set shift echo off on not exist defined errorlevel pause start cd dir copy del move ren mkdir rmdir type cls title",
        line_comments: &["REM", "rem", "Rem", "::"],
        block_comments: NO_BLOCK,
        quotes: &[q("\"", "\""), q("%", "%")],
        flags: NO_CASE | COMMENT_LINE_START,
        ..BASE
    },
    Lang {
        names: "r",
        keywords: "break else for function if in next repeat return while library require",
        literals: "TRUE FALSE NULL NA Inf NaN",
        builtins: "c cat paste paste0 print length seq rep sum mean median max min list data.frame matrix vector lapply sapply vapply apply names nrow ncol head tail str summary",
        line_comments: HASH,
        block_comments: NO_BLOCK,
        ..BASE
    },
    Lang {
        names: "dart",
        keywords: "abstract as assert async await base break case catch class const continue covariant default deferred do else enum export extends extension external factory final finally for get hide if implements import in interface is late library mixin new of on operator part required rethrow return sealed set show static super switch sync this throw try typedef var when while with yield",
        literals: "true false null",
        types: "bool double dynamic int num void",
        type_intro: "class mixin enum extension typedef",
        quotes: &[qm("\"\"\"", "\"\"\""), qm("'''", "'''"), q("\"", "\""), q("'", "'")],
        flags: CALLS | CAPS_TYPES | AT_META,
        ..BASE
    },
    Lang {
        names: "scala",
        keywords: "abstract case catch class def do else enum export extends final finally for forSome given if implicit import lazy match new object override package private protected return sealed super then this throw trait try type using val var while with yield",
        literals: "true false null",
        type_intro: "class object trait type enum",
        func_intro: "def",
        quotes: &[raw("\"\"\"", "\"\"\""), q("\"", "\""), q("'", "'")],
        flags: CALLS | CAPS_TYPES | AT_META,
        ..BASE
    },
    Lang {
        names: "groovy gradle",
        keywords: "abstract as assert break case catch class const continue def default do else enum extends final finally for goto if implements import in instanceof interface native new package private protected public return static super switch synchronized this throw throws trait transient try var void volatile while task apply plugin dependencies repositories",
        literals: "true false null",
        type_intro: "class interface enum trait",
        func_intro: "def",
        quotes: &[qm("\"\"\"", "\"\"\""), qm("'''", "'''"), q("\"", "\""), q("'", "'")],
        flags: CALLS | CAPS_TYPES | AT_META,
        ..BASE
    },
    Lang {
        names: "haskell hs elm",
        keywords: "as case class data default deriving do else family forall foreign hiding if import in infix infixl infixr instance let module newtype of port exposing alias then type where qualified",
        type_intro: "data newtype class instance type",
        line_comments: DASH,
        block_comments: &[("{-", "-}")],
        flags: CAPS_TYPES | NESTED_COMMENTS | TICK_NAMES,
        ..BASE
    },
    Lang {
        names: "elixir ex",
        keywords: "after alias and case catch cond def defp defmodule defstruct defmacro defprotocol defimpl do else end fn for if import in not or quote raise receive require rescue try unless unquote use when with",
        literals: "true false nil",
        type_intro: "defmodule defprotocol",
        func_intro: "def defp defmacro",
        line_comments: HASH,
        block_comments: NO_BLOCK,
        quotes: &[raw("\"\"\"", "\"\"\""), q("\"", "\""), q("'", "'")],
        flags: CALLS | CAPS_TYPES | SYMBOLS | AT_META,
        ..BASE
    },
    Lang {
        names: "erlang erl",
        keywords: "after and andalso band begin bnot bor bsl bsr bxor case catch cond div end fun if let not of or orelse receive rem try when xor module export import define record include",
        literals: "true false",
        line_comments: &["%"],
        block_comments: NO_BLOCK,
        flags: CALLS | CAPS_TYPES,
        ..BASE
    },
    Lang {
        names: "clojure clj",
        keywords: "def defn defn- defmacro let fn if if-not when when-not cond case do loop recur for doseq ns require import use quote try catch finally throw -> ->>",
        literals: "true false nil",
        builtins: "map filter reduce first rest cons conj assoc dissoc get count str println prn apply partial comp",
        line_comments: SEMI,
        block_comments: NO_BLOCK,
        quotes: &[qm("\"", "\"")],
        flags: LISP_CALLS | SYMBOLS | DASH_IDENT,
        ..BASE
    },
    Lang {
        names: "lisp scheme",
        keywords: "defun defvar defparameter defconstant defmacro define lambda let let* letrec if cond when unless progn setq setf loop quote begin case and or not",
        literals: "t nil #t #f",
        builtins: "car cdr cons list append mapcar format print apply funcall",
        line_comments: SEMI,
        block_comments: &[("#|", "|#")],
        quotes: &[qm("\"", "\"")],
        flags: LISP_CALLS | SYMBOLS | DASH_IDENT,
        ..BASE
    },
    Lang {
        names: "julia jl",
        keywords: "abstract baremodule begin break catch const continue do else elseif end export finally for function global if import in isa let local macro module mutable primitive quote return struct try type using where while",
        literals: "true false nothing missing Inf NaN",
        builtins: "println print length push! pop! map filter sum maximum minimum zeros ones size typeof",
        type_intro: "struct type module",
        func_intro: "function macro",
        line_comments: HASH,
        block_comments: &[("#=", "=#")],
        quotes: &[raw("\"\"\"", "\"\"\""), q("\"", "\""), q("'", "'")],
        flags: CALLS | CAPS_TYPES | AT_META | SYMBOLS | NESTED_COMMENTS,
        ..BASE
    },
    Lang {
        names: "ocaml ml reasonml",
        keywords: "and as assert begin class constraint do done downto else end exception external for fun function functor if in include inherit initializer lazy let match method module mutable new nonrec object of open or private rec sig struct then to try type val virtual when while with switch",
        literals: "true false",
        types: "int float bool char string bytes unit list array option exn",
        type_intro: "type module class exception",
        line_comments: &[],
        block_comments: ML_BLOCK,
        quotes: &[qm("\"", "\""), q("'", "'")],
        flags: CAPS_TYPES | TICK_NAMES | NESTED_COMMENTS,
        ..BASE
    },
    Lang {
        names: "fsharp fs",
        keywords: "abstract and as assert base begin class default delegate do done downcast downto elif else end exception extern finally fixed for fun function global if in inherit inline interface internal lazy let match member module mutable namespace new not of open or override private public rec return select static struct then to try type upcast use val void when while with yield",
        literals: "true false null",
        types: "int float bool char string unit list array option seq",
        type_intro: "type module namespace exception",
        line_comments: SLASH,
        block_comments: ML_BLOCK,
        quotes: &[raw("\"\"\"", "\"\"\""), raw("@\"", "\""), q("\"", "\""), q("'", "'")],
        flags: CAPS_TYPES | TICK_NAMES,
        ..BASE
    },
    Lang {
        names: "nim",
        keywords: "addr and as asm bind block break case cast concept const continue converter defer discard distinct div do elif else end enum except export finally for from func if import in include interface is isnot iterator let macro method mixin mod nil not notin object of or out proc ptr raise ref return shl shr static template try tuple type using var when while xor yield",
        literals: "true false nil",
        types: "int int8 int16 int32 int64 uint float bool char string seq array",
        func_intro: "proc func method iterator template macro converter",
        line_comments: HASH,
        block_comments: &[("#[", "]#")],
        quotes: &[raw("\"\"\"", "\"\"\""), q("\"", "\""), q("'", "'")],
        flags: CALLS | CAPS_TYPES | NESTED_COMMENTS,
        ..BASE
    },
    Lang {
        names: "crystal cr",
        keywords: "abstract alias annotation as begin break case class def do else elsif end ensure enum extend for fun if in include lib macro module next of out private protected require rescue return select self struct super then type union unless until verbatim when while with yield",
        literals: "true false nil",
        type_intro: "class module struct enum lib",
        func_intro: "def fun macro",
        line_comments: HASH,
        block_comments: NO_BLOCK,
        flags: CAPS_TYPES | SYMBOLS | AT_META,
        ..BASE
    },
    Lang {
        names: "d",
        keywords: "abstract alias align asm assert auto body break case cast catch class const continue debug default delegate delete deprecated do else enum export extern final finally for foreach foreach_reverse function goto if immutable import in inout interface invariant is lazy mixin module new nothrow out override package pragma private protected public pure ref return scope shared static struct super switch synchronized template this throw try typeid typeof union unittest version while with",
        literals: "true false null",
        types: "bool byte ubyte short ushort int uint long ulong float double real char wchar dchar void string",
        type_intro: "class struct enum interface union template",
        quotes: &[raw("`", "`"), q("\"", "\""), q("'", "'")],
        block_comments: &[("/*", "*/"), ("/+", "+/")],
        ..BASE
    },
    Lang {
        names: "coffeescript coffee",
        keywords: "and break by catch class continue delete do else extends finally for if in instanceof is isnt loop new not of or own return super switch then this throw try typeof unless until when while yield await",
        literals: "true false null undefined yes no on off",
        builtins: JS_BUILTINS,
        type_intro: "class extends new",
        line_comments: HASH,
        block_comments: &[("###", "###")],
        quotes: &[qm("\"\"\"", "\"\"\""), qm("'''", "'''"), q("\"", "\""), q("'", "'"), q("`", "`")],
        flags: CALLS | CAPS_TYPES | REGEX,
        ..BASE
    },
    Lang {
        names: "vbnet vb",
        keywords: "addhandler addressof alias and andalso as byref byval call case catch class const continue declare default delegate dim directcast do each else elseif end enum erase error event exit finally for friend function get gettype global goto handles if implements imports in inherits interface is isnot let lib like loop me mod module mustinherit mustoverride mybase myclass namespace narrowing new next not notinheritable notoverridable of on operator option optional or orelse overloads overridable overrides paramarray partial private property protected public raiseevent readonly redim removehandler resume return select set shadows shared static step stop structure sub synclock then throw to try trycast typeof until using when while widening with withevents writeonly xor",
        literals: "true false nothing",
        types: "boolean byte char date decimal double integer long object sbyte short single string uinteger ulong ushort",
        type_intro: "class structure interface enum module",
        func_intro: "function sub",
        line_comments: &["'"],
        block_comments: NO_BLOCK,
        quotes: &[q("\"", "\"")],
        flags: CALLS | NO_CASE,
        ..BASE
    },
    Lang {
        names: "delphi pascal",
        keywords: "and array as asm begin case class const constructor destructor div do downto else end except exports file finalization finally for function goto if implementation in inherited initialization inline interface is label library mod not object of on or out packed procedure program property raise record repeat resourcestring set shl shr then threadvar to try type unit until uses var while with xor private public protected published override virtual",
        literals: "true false nil",
        types: "integer cardinal boolean char string real double single byte word longint int64 pointer variant",
        func_intro: "function procedure constructor destructor",
        block_comments: &[("{", "}"), ("(*", "*)")],
        quotes: &[raw("'", "'")],
        flags: CALLS | NO_CASE,
        ..BASE
    },
    Lang {
        names: "fortran f90",
        keywords: "allocate allocatable call case character common complex contains continue cycle deallocate dimension do double else elseif elsewhere end enddo endif exit external format function goto if implicit in inout integer intent interface intrinsic logical module none only open out parameter pointer precision print private program public read real recursive result return save select stop subroutine target then type use where while write",
        literals: ".true. .false.",
        func_intro: "function subroutine program module",
        line_comments: &["!"],
        block_comments: NO_BLOCK,
        quotes: &[q("\"", "\""), q("'", "'")],
        flags: CALLS | NO_CASE,
        ..BASE
    },
    Lang {
        names: "ada",
        keywords: "abort abs abstract accept access aliased all and array at begin body case constant declare delay delta digits do else elsif end entry exception exit for function generic goto if in interface is limited loop mod new not null of or others out overriding package pragma private procedure protected raise range record rem renames requeue return reverse select separate some subtype synchronized tagged task terminate then type until use when while with xor",
        literals: "true false",
        types: "integer natural positive float boolean character string duration",
        type_intro: "type subtype",
        func_intro: "function procedure package",
        line_comments: DASH,
        block_comments: NO_BLOCK,
        quotes: &[q("\"", "\"")],
        flags: NO_CASE,
        ..BASE
    },
    Lang {
        names: "vhdl",
        keywords: "abs access after alias all and architecture array assert attribute begin block body buffer bus case component configuration constant disconnect downto else elsif end entity exit file for function generate generic group guarded if impure in inertial inout is label library linkage literal loop map mod nand new next nor not null of on open or others out package port postponed procedure process pure range record register reject rem report return rol ror select severity shared signal sla sll sra srl subtype then to transport type unaffected units until use variable wait when while with xnor xor",
        literals: "true false",
        types: "std_logic std_logic_vector integer natural positive boolean bit bit_vector signed unsigned",
        line_comments: DASH,
        quotes: &[q("\"", "\""), q("'", "'")],
        flags: NO_CASE,
        ..BASE
    },
    Lang {
        names: "verilog systemverilog",
        keywords: "always always_comb always_ff always_latch assign automatic begin break case casex casez class const continue default defparam do else end endcase endclass endfunction endgenerate endmodule endpackage endtask enum for forever function generate genvar if import initial inout input integer interface localparam logic modport module negedge output package parameter posedge repeat return signed struct task typedef union unique unsigned wait while wire reg",
        types: "bit byte int longint shortint real time",
        func_intro: "module function task",
        flags: DOLLAR_VARS,
        quotes: &[q("\"", "\"")],
        ..BASE
    },
    Lang {
        names: "glsl",
        keywords: "attribute break const continue discard do else flat for highp if in inout invariant layout lowp mediump out precision return smooth struct uniform varying while",
        literals: "true false",
        types: "void bool int uint float double vec2 vec3 vec4 ivec2 ivec3 ivec4 uvec2 uvec3 uvec4 bvec2 bvec3 bvec4 mat2 mat3 mat4 sampler2D sampler3D samplerCube",
        builtins: "abs acos asin atan ceil clamp cos cross degrees distance dot exp floor fract length log max min mix mod normalize pow radians reflect refract sign sin smoothstep sqrt step tan texture texture2D gl_Position gl_FragColor gl_FragCoord",
        flags: CALLS | PREPROCESSOR,
        ..BASE
    },
    Lang {
        names: "haxe hx",
        keywords: "abstract break case cast catch class continue default do dynamic else enum extends extern final for function if implements import in inline interface macro new override package private public return static super switch this throw try typedef untyped using var while",
        literals: "true false null",
        type_intro: "class interface enum typedef abstract",
        func_intro: "function",
        flags: CALLS | CAPS_TYPES | AT_META | REGEX,
        ..BASE
    },
    Lang {
        names: "actionscript as",
        keywords: "as break case catch class const continue default delete do dynamic else extends final finally for function get if implements import in include instanceof interface internal is namespace native new override package private protected public return set static super switch this throw try typeof use var void while with",
        literals: "true false null undefined",
        type_intro: "class interface extends implements new",
        func_intro: "function",
        flags: CALLS | CAPS_TYPES | REGEX,
        ..BASE
    },
    Lang {
        names: "x86asm asm",
        keywords: "mov add sub mul imul div idiv inc dec and or xor not shl shr sar rol ror push pop call ret jmp je jne jz jnz jg jge jl jle ja jae jb jbe cmp test lea nop int syscall loop rep movsb stosb xchg adc sbb neg cdq cqo leave enter section global extern db dw dd dq resb resw resd resq equ segment",
        types: "byte word dword qword ptr",
        builtins: "rax rbx rcx rdx rsi rdi rbp rsp r8 r9 r10 r11 r12 r13 r14 r15 eax ebx ecx edx esi edi ebp esp ax bx cx dx al bl cl dl ah bh ch dh xmm0 xmm1 xmm2 xmm3",
        line_comments: SEMI,
        block_comments: NO_BLOCK,
        flags: NO_CASE,
        ..BASE
    },
    Lang {
        names: "armasm arm",
        keywords: "mov add sub mul and orr eor mvn lsl lsr asr ldr str ldp stp ldm stm push pop b bl bx blx cbz cbnz cmp tst beq bne bgt blt bge ble ret adr adrp svc nop",
        builtins: "r0 r1 r2 r3 r4 r5 r6 r7 r8 r9 r10 r11 r12 sp lr pc x0 x1 x2 x3 x4 x5 x6 x7 x8 x9 x29 x30 w0 w1 w2 w3",
        line_comments: &["//", ";", "@"],
        flags: NO_CASE,
        ..BASE
    },
    Lang {
        names: "llvm",
        keywords: "define declare global constant ret br switch call invoke add sub mul sdiv udiv and or xor shl lshr ashr alloca load store getelementptr inbounds icmp fcmp phi select trunc zext sext bitcast to label align private internal external nounwind",
        types: "void i1 i8 i16 i32 i64 float double ptr label",
        literals: "true false null undef",
        line_comments: SEMI,
        block_comments: NO_BLOCK,
        flags: 0,
        ..BASE
    },
    Lang {
        names: "wasm wat",
        keywords: "module func param result local global memory data table elem type import export start block loop if then else end br br_if br_table return call call_indirect drop select",
        types: "i32 i64 f32 f64 v128 funcref externref",
        line_comments: &[";;"],
        block_comments: &[("(;", ";)")],
        quotes: &[q("\"", "\"")],
        flags: DOLLAR_VARS | NESTED_COMMENTS,
        ..BASE
    },
    Lang {
        names: "nginx",
        keywords: "server location http events upstream if map include listen server_name root index try_files proxy_pass proxy_set_header return rewrite add_header ssl_certificate ssl_certificate_key access_log error_log worker_processes worker_connections gzip client_max_body_size fastcgi_pass",
        literals: "on off",
        line_comments: HASH,
        block_comments: NO_BLOCK,
        flags: DOLLAR_VARS | COMMENT_NEEDS_SPACE,
        ..BASE
    },
    Lang {
        names: "apache",
        keywords: "ServerName ServerAlias DocumentRoot Directory VirtualHost RewriteEngine RewriteRule RewriteCond Redirect ErrorDocument Require Options AllowOverride Order Allow Deny Header SetEnv LoadModule Listen Location Files FilesMatch IfModule ProxyPass ProxyPassReverse",
        literals: "on off",
        line_comments: HASH,
        block_comments: NO_BLOCK,
        quotes: &[q("\"", "\"")],
        flags: NO_CASE | COMMENT_NEEDS_SPACE,
        ..BASE
    },
    Lang {
        names: "http",
        keywords: "GET POST PUT PATCH DELETE HEAD OPTIONS CONNECT TRACE",
        line_comments: HASH,
        block_comments: NO_BLOCK,
        quotes: &[q("\"", "\"")],
        flags: COMMENT_LINE_START,
        ..BASE
    },
    Lang {
        names: "applescript",
        keywords: "about above after against and around as at back before beginning behind below beneath beside between but by considering contain contains continue copy div does eighth else end equal equals error every exit fifth first for fourth from front get given global if ignoring in into is it its last local me middle mod my ninth not of on onto or out over prop property put ref reference repeat return returning script second set seventh since sixth some tell tenth that the then third through thru timeout times to transaction try until where while whose with without",
        literals: "true false missing",
        builtins: "display dialog notification say log count run activate quit open close make delete",
        line_comments: &["--", "#"],
        block_comments: ML_BLOCK,
        quotes: &[q("\"", "\"")],
        flags: NO_CASE,
        ..BASE
    },
    Lang {
        names: "tcl",
        keywords: "proc set unset if then else elseif for foreach while switch break continue return expr incr global upvar uplevel namespace package source catch error eval after",
        builtins: "puts gets open close read string list lindex llength lappend lrange split join format regexp regsub array dict file exec info",
        func_intro: "proc",
        line_comments: HASH,
        block_comments: NO_BLOCK,
        quotes: &[q("\"", "\"")],
        flags: DOLLAR_VARS | COMMENT_NEEDS_SPACE,
        ..BASE
    },
    Lang {
        names: "vim",
        keywords: "if else elseif endif for endfor while endwhile function endfunction return let unlet set setlocal call map nmap imap vmap noremap nnoremap inoremap vnoremap autocmd augroup syntax highlight colorscheme filetype source command execute echo try catch finally endtry",
        func_intro: "function",
        line_comments: &["\""],
        block_comments: NO_BLOCK,
        quotes: &[q("\"", "\""), raw("'", "'")],
        flags: CALLS | COMMENT_LINE_START,
        ..BASE
    },
    Lang {
        names: "awk",
        keywords: "BEGIN END if else while for do break continue next exit function return delete in print printf getline",
        builtins: "length substr index split sub gsub match sprintf toupper tolower int sqrt exp log sin cos rand srand system close",
        line_comments: HASH,
        block_comments: NO_BLOCK,
        quotes: &[q("\"", "\"")],
        flags: CALLS | DOLLAR_VARS | REGEX | COMMENT_NEEDS_SPACE,
        ..BASE
    },
    Lang {
        names: "prolog",
        keywords: "is not dynamic discontiguous module use_module",
        literals: "true false fail",
        line_comments: &["%"],
        flags: CALLS | CAPS_TYPES,
        ..BASE
    },
    Lang {
        names: "smalltalk st",
        keywords: "self super thisContext",
        literals: "true false nil",
        line_comments: &[],
        block_comments: &[("\"", "\"")],
        quotes: &[raw("'", "'")],
        flags: CAPS_TYPES | SYMBOLS,
        ..BASE
    },
];

pub(crate) fn find(name: &str) -> Option<&'static Lang> {
    LANGUAGES.iter().find(|l| l.names.split(' ').any(|n| n == name))
}
