//! What the comparison does to the text of a definition: normalising it to tell a real change
//! from a reformatting, and rewriting it for the target (its schema, `OR REPLACE`, the
//! `DEFINER` of MySQL). The original text is kept for display; nothing here touches a database.

use std::collections::HashSet;

use platypus_sql::{Dialect, Lexer, TokenKind};

/// The kind of a [`Tok`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    /// A keyword or a bare name, lower-cased.
    Word,
    /// A quoted name without its quotes; lower-cased where the dialect does not tell the case
    /// of a quoted name from an unquoted one (see [`fold_quoted`]).
    Quoted,
    /// A string literal or a dollar-quoted body, as it was written.
    Literal,
    /// Any other character.
    Symbol,
}

/// A token of a definition without the whitespace and the comments around it.
#[derive(Debug, Clone)]
pub(super) struct Tok {
    pub kind: Kind,
    /// What the token compares as.
    pub text: String,
    /// Where the token is in the original text.
    pub start: usize,
    pub end: usize,
}

impl Tok {
    /// Whether the token is a name, quoted or not.
    fn is_name(&self) -> bool {
        matches!(self.kind, Kind::Word | Kind::Quoted)
    }

    fn is_symbol(&self, symbol: &str) -> bool {
        self.kind == Kind::Symbol && self.text == symbol
    }

    fn is_word(&self, word: &str) -> bool {
        self.kind == Kind::Word && self.text == word
    }
}

/// The name inside the quotes of a quoted identifier, its doubled closing quote undone.
fn unquote(quoted: &str) -> String {
    let mut chars = quoted.chars();
    let (Some(open), Some(close)) = (chars.next(), quoted.chars().next_back()) else {
        return String::new();
    };
    let inner = &quoted[open.len_utf8()..quoted.len().saturating_sub(close.len_utf8())];
    inner.replace(&format!("{close}{close}"), &close.to_string())
}

/// What a quoted name compares as. Where a quoted name keeps its case (PostgreSQL folds
/// unquoted names to lower case, Oracle to upper case) `"Total"` and `total` are different
/// columns, and only a name that is what the unquoted spelling would fold to compares as the
/// lower-case word; elsewhere (MySQL, SQL Server, SQLite, DuckDB) names are case-insensitive.
fn fold_quoted(dialect: Dialect, name: &str) -> String {
    let unquoted_form = match dialect {
        Dialect::Postgres => name.to_lowercase(),
        Dialect::Oracle => name.to_uppercase(),
        _ => return name.to_lowercase(),
    };
    if unquoted_form == name {
        name.to_lowercase()
    } else {
        name.to_owned()
    }
}

pub(super) fn tokenize(dialect: Dialect, sql: &str) -> Vec<Tok> {
    let mut out: Vec<Tok> = Vec::new();
    for tok in raw_tokens(dialect, sql) {
        // The lexer reads each digit of a number alone: put them back together.
        if let Some(prev) = out.last_mut()
            && tok.kind == Kind::Symbol
            && tok.text.chars().all(|c| c.is_ascii_digit())
            && prev.end == tok.start
            && prev.kind == Kind::Word
            && prev.text.chars().all(|c| c.is_ascii_digit())
        {
            prev.text.push_str(&tok.text);
            prev.end = tok.end;
            continue;
        }
        if tok.kind == Kind::Symbol && tok.text.chars().all(|c| c.is_ascii_digit()) {
            out.push(Tok {
                kind: Kind::Word,
                ..tok
            });
        } else {
            out.push(tok);
        }
    }
    out
}

fn raw_tokens(dialect: Dialect, sql: &str) -> Vec<Tok> {
    Lexer::new(sql, dialect)
        .filter_map(|t| {
            let raw = t.text(sql);
            let (kind, text) = match t.kind {
                TokenKind::Word => (Kind::Word, raw.to_lowercase()),
                TokenKind::QuotedIdent => (Kind::Quoted, fold_quoted(dialect, &unquote(raw))),
                TokenKind::String => (Kind::Literal, raw.to_owned()),
                TokenKind::Symbol => (Kind::Symbol, raw.to_owned()),
                _ => return None,
            };
            Some(Tok {
                kind,
                text,
                start: t.start,
                end: t.end,
            })
        })
        .collect()
}

/// `definer = user @ host` from the token after `=`: the index after the clause.
fn after_definer(toks: &[Tok], mut i: usize) -> usize {
    i += 1;
    if toks.get(i).is_some_and(|t| t.is_symbol("@")) {
        i += 2;
    }
    i
}

/// Whether `toks[i..]` starts the clause `DEFINER = …` of MySQL, whose value is not part of
/// what a definition says.
fn definer_at(dialect: Dialect, toks: &[Tok], i: usize) -> bool {
    dialect == Dialect::MySql
        && toks[i].is_word("definer")
        && toks.get(i + 1).is_some_and(|t| t.is_symbol("="))
}

/// Whether `toks[i..]` is `schema .`: the qualifier of a name in the schema `schema`
/// (lower case).
fn qualifier_at(toks: &[Tok], i: usize, schema: &str) -> bool {
    toks[i].is_name()
        && toks[i].text.to_lowercase() == schema
        && toks.get(i + 1).is_some_and(|t| t.is_symbol("."))
}

/// Whether `toks[i]` is the body of a routine or trigger written as a literal: a
/// dollar-quoted string, or the string after `AS` in PostgreSQL.
fn is_body(dialect: Dialect, toks: &[Tok], i: usize) -> bool {
    let t = &toks[i];
    t.kind == Kind::Literal
        && (t.text.starts_with('$')
            || (dialect == Dialect::Postgres
                && t.text.starts_with('\'')
                && i > 0
                && toks[i - 1].is_word("as")))
}

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// `body` with each qualifier `from.` (the schema `from`, in any case, quoted or not, that
/// starts a name: not preceded by a name character or a dot, and followed by one) replaced
/// by `with` and a dot, or dropped when `with` is `None`; and whether there was one.
fn requalify(body: &str, from: &str, with: Option<&str>) -> (String, bool) {
    let chars: Vec<char> = body.chars().collect();
    let name: Vec<char> = from.chars().collect();
    let is_name_at = |i: usize| {
        chars
            .get(i..i + name.len())
            .is_some_and(|w| w.iter().zip(&name).all(|(a, b)| a.eq_ignore_ascii_case(b)))
    };
    let starts_name = |i: usize| chars.get(i).is_some_and(|c| is_ident_char(*c) || *c == '"');
    let mut out = String::with_capacity(body.len());
    let mut found = false;
    let mut i = 0;
    while i < chars.len() {
        let before_ok = i == 0 || !(is_ident_char(chars[i - 1]) || chars[i - 1] == '.');
        let quoted = before_ok
            && chars[i] == '"'
            && is_name_at(i + 1)
            && chars.get(i + 1 + name.len()) == Some(&'"')
            && chars.get(i + 2 + name.len()) == Some(&'.')
            && starts_name(i + 3 + name.len());
        let plain = before_ok
            && !name.is_empty()
            && is_name_at(i)
            && chars.get(i + name.len()) == Some(&'.')
            && starts_name(i + name.len() + 1);
        let skip = if quoted {
            name.len() + 3
        } else if plain {
            name.len() + 1
        } else {
            0
        };
        if skip == 0 {
            out.push(chars[i]);
            i += 1;
        } else {
            found = true;
            if let Some(with) = with {
                out.push_str(with);
                out.push('.');
            }
            i += skip;
        }
    }
    (out, found)
}

/// Whether a routine or trigger body, written as a literal, names objects of the schema
/// `schema` with a qualifier.
pub(super) fn body_mentions(dialect: Dialect, sql: &str, schema: &str) -> bool {
    let toks = tokenize(dialect, sql);
    let schema = schema.to_lowercase();
    (0..toks.len()).any(|i| is_body(dialect, &toks, i) && requalify(&toks[i].text, &schema, None).1)
}

/// A definition as a database that reformats it would still give it back the same: tokens
/// separated by one space, names and keywords in lower case without their quotes, comments
/// and the final `;` gone, the qualifier of `schema` (the schema the definition is read
/// from) and the `DEFINER` of MySQL left out. String literals and dollar-quoted bodies stay
/// as they were.
pub(super) fn normalize(dialect: Dialect, schema: &str, sql: &str) -> String {
    let toks = tokenize(dialect, sql);
    let schema = schema.to_lowercase();
    let mut parts: Vec<std::borrow::Cow<'_, str>> = Vec::with_capacity(toks.len());
    let mut i = 0;
    while i < toks.len() {
        if qualifier_at(&toks, i, &schema) {
            i += 2;
        } else if definer_at(dialect, &toks, i) {
            i = after_definer(&toks, i + 2);
        } else if is_body(dialect, &toks, i) {
            parts.push(requalify(&toks[i].text, &schema, None).0.into());
            i += 1;
        } else {
            parts.push((&toks[i].text).into());
            i += 1;
        }
    }
    while parts.last().is_some_and(|p| matches!(&**p, ";" | "/")) {
        parts.pop();
    }
    parts.join(" ")
}

/// The words of `sql` in lower case, comments and literals included: a reference to
/// another object may be in a function's body, which is a literal to the lexer.
pub(super) fn words(sql: &str) -> HashSet<String> {
    sql.to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The names of the columns a view's `SELECT` gives, in order, as PostgreSQL writes it
/// (`pg_get_viewdef`: a name is either aliased or a column reference); `None` when the select
/// list cannot be read, e.g. a `*`.
pub(super) fn view_columns(dialect: Dialect, sql: &str) -> Option<Vec<String>> {
    let toks = tokenize(dialect, sql);
    let first = toks.iter().position(|t| t.is_word("select"))? + 1;
    let mut depth = 0_i32;
    let mut items: Vec<Vec<&Tok>> = vec![Vec::new()];
    for t in &toks[first..] {
        if t.kind == Kind::Symbol {
            match t.text.as_str() {
                "(" => depth += 1,
                ")" => depth -= 1,
                "," if depth == 0 => {
                    items.push(Vec::new());
                    continue;
                }
                ";" if depth == 0 => break,
                _ => {}
            }
        }
        if depth == 0
            && t.kind == Kind::Word
            && matches!(t.text.as_str(), "from" | "union" | "intersect" | "except")
        {
            break;
        }
        items.last_mut()?.push(t);
    }
    items
        .into_iter()
        .map(|item| {
            // `distinct` and `all` belong to the first item only.
            let item: Vec<&Tok> = item
                .into_iter()
                .skip_while(|t| t.is_word("distinct") || t.is_word("all"))
                .collect();
            let last = item.last()?;
            if !last.is_name() {
                return None;
            }
            let aliased = item.len() >= 3 && item[item.len() - 2].is_word("as");
            let reference =
                item.len() == 1 || (item.len() >= 3 && item[item.len() - 2].is_symbol("."));
            (aliased || reference).then(|| last.text.clone())
        })
        .collect()
}

/// The part of a PostgreSQL routine's definition that `CREATE OR REPLACE` cannot change: the
/// parameters (names, types, defaults) and what it returns, up to `LANGUAGE`, with the
/// qualifier of `schema` left out.
pub(super) fn routine_signature(dialect: Dialect, schema: &str, sql: &str) -> String {
    let toks = tokenize(dialect, sql);
    let schema = schema.to_lowercase();
    let start = toks
        .iter()
        .position(|t| t.kind == Kind::Word && matches!(t.text.as_str(), "function" | "procedure"))
        .map_or(toks.len(), |k| k + 1);
    let mut parts: Vec<&str> = Vec::new();
    let mut i = start;
    while i < toks.len() && !toks[i].is_word("language") && !is_body(dialect, &toks, i) {
        if qualifier_at(&toks, i, &schema) {
            i += 2;
        } else {
            parts.push(&toks[i].text);
            i += 1;
        }
    }
    // The name comes first: it is the same on both sides, but its qualifier may not be.
    parts.join(" ")
}

/// A change to the original text: `start..end` replaced by `with`.
struct Edit {
    start: usize,
    end: usize,
    with: String,
}

fn apply(sql: &str, mut edits: Vec<Edit>) -> String {
    edits.sort_by_key(|e| std::cmp::Reverse(e.start));
    let mut out = sql.to_owned();
    for e in edits {
        out.replace_range(e.start..e.end, &e.with);
    }
    out
}

/// The words that name the kind of object a `CREATE` statement makes.
const KINDS: [&str; 6] = [
    "view",
    "function",
    "procedure",
    "trigger",
    "sequence",
    "macro",
];

/// Where the definition is of: the object it creates and its table (a trigger's).
pub(super) struct Target<'a> {
    /// The schema the definition was read from and the one it is made for.
    pub schemas: (&'a str, &'a str),
    /// Whether the name of the object, written without a schema, takes the target's.
    pub qualify_name: bool,
    /// Whether the table a trigger is on (after `ON`) takes the target's schema too.
    pub qualify_table: bool,
}

/// The tokens that edit a definition's own name and table to the target schema; whether any
/// qualifier of the source schema was rewritten comes back with the new text.
pub(super) fn retarget(dialect: Dialect, sql: &str, target: &Target<'_>) -> (String, bool) {
    let toks = tokenize(dialect, sql);
    let (from, to) = (target.schemas.0.to_lowercase(), target.schemas.1);
    let quoted = dialect.quote_ident(to).into_owned();
    let mut edits = Vec::new();
    let mut rewritten = false;
    if from != to.to_lowercase() || target.schemas.0 != to {
        for i in 0..toks.len() {
            let after_dot = i > 0 && toks[i - 1].is_symbol(".");
            if !after_dot && qualifier_at(&toks, i, &from) {
                edits.push(Edit {
                    start: toks[i].start,
                    end: toks[i].end,
                    with: quoted.clone(),
                });
                rewritten = true;
            }
        }
    }
    if from != to.to_lowercase() || target.schemas.0 != to {
        for (i, tok) in toks.iter().enumerate() {
            if is_body(dialect, &toks, i) {
                let (body, found) = requalify(&tok.text, &from, Some(&quoted));
                if found {
                    edits.push(Edit {
                        start: tok.start,
                        end: tok.end,
                        with: body,
                    });
                }
            }
        }
    }
    let kind = toks
        .iter()
        .position(|t| t.kind == Kind::Word && KINDS.contains(&t.text.as_str()));
    if let Some(k) = kind.filter(|_| target.qualify_name) {
        unqualified(&toks, k + 1, &quoted, &mut edits);
    }
    if let Some(on) = kind
        .filter(|_| target.qualify_table)
        .and_then(|k| toks[k..].iter().position(|t| t.is_word("on")))
    {
        unqualified(
            &toks,
            kind.unwrap_or_default() + on + 1,
            &quoted,
            &mut edits,
        );
    }
    (apply(sql, edits), rewritten)
}

/// An edit that gives the name at `toks[i]` the schema `quoted` when it has none.
fn unqualified(toks: &[Tok], i: usize, quoted: &str, edits: &mut Vec<Edit>) {
    let Some(name) = toks.get(i).filter(|t| t.is_name()) else {
        return;
    };
    if toks.get(i + 1).is_some_and(|t| t.is_symbol(".")) {
        return;
    }
    edits.push(Edit {
        start: name.start,
        end: name.start,
        with: format!("{quoted}."),
    });
}

/// `CREATE OR <what> …` for a `CREATE …`, unless it already says `OR`.
pub(super) fn or_replace(dialect: Dialect, sql: &str, what: &str) -> String {
    let toks = tokenize(dialect, sql);
    let Some(create) = toks.iter().position(|t| t.is_word("create")) else {
        return sql.to_owned();
    };
    if toks.get(create + 1).is_some_and(|t| t.is_word("or")) {
        return sql.to_owned();
    }
    apply(
        sql,
        vec![Edit {
            start: toks[create].end,
            end: toks[create].end,
            with: format!(" OR {what}"),
        }],
    )
}

/// The definition without the `DEFINER` clause of MySQL, so that the target's user owns it.
pub(super) fn without_definer(dialect: Dialect, sql: &str) -> String {
    let toks = tokenize(dialect, sql);
    let Some(i) = (0..toks.len()).find(|&i| definer_at(dialect, &toks, i)) else {
        return sql.to_owned();
    };
    let last = after_definer(&toks, i + 2) - 1;
    apply(
        sql,
        vec![Edit {
            start: toks[i].start,
            end: toks[last].end + usize::from(sql[toks[last].end..].starts_with(' ')),
            with: String::new(),
        }],
    )
}

/// The text up to the statement that follows its `;`: Oracle's `GET_DDL` of a trigger ends
/// with `ALTER TRIGGER … ENABLE`.
pub(super) fn first_statement(dialect: Dialect, sql: &str) -> String {
    let toks = tokenize(dialect, sql);
    let cut = (1..toks.len())
        .find(|&i| toks[i].is_word("alter") && toks[i - 1].is_symbol(";"))
        .map_or(sql.len(), |i| toks[i].start);
    sql[..cut].trim().to_owned()
}

/// The statement without the terminator the catalog adds: the `;` of a plain statement and
/// the `/` line of a block. `keep_semicolon` keeps the `;` of PL/SQL, which it needs.
pub(super) fn bare(sql: &str, keep_semicolon: bool) -> String {
    let mut text = sql.trim();
    if let Some(rest) = text.strip_suffix('/')
        && rest.ends_with(['\n', ' ', ';'])
    {
        text = rest.trim_end();
    }
    if keep_semicolon {
        return text.to_owned();
    }
    while let Some(rest) = text.strip_suffix(';') {
        text = rest.trim_end();
    }
    text.to_owned()
}

/// The name of a routine without its argument types: PostgreSQL lists `add(integer, integer)`.
pub(super) fn base_name(name: &str) -> &str {
    name.split_once('(').map_or(name, |(base, _)| base).trim()
}

/// The arguments of a routine named `add(integer, integer)`, with their parentheses.
pub(super) fn arguments(name: &str) -> &str {
    name.find('(').map_or("", |i| &name[i..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formatting_does_not_make_a_change() {
        let a = "CREATE OR REPLACE VIEW public.v AS\n SELECT a, b\n FROM public.t;";
        let b = "create or replace view \"public\".\"v\" as select a,b from t -- comment\n";
        let na = normalize(Dialect::Postgres, "public", a);
        assert_eq!(na, "create or replace view v as select a , b from t");
        assert_eq!(na, normalize(Dialect::Postgres, "public", b));
    }

    #[test]
    fn literals_keep_their_case_and_spaces() {
        let n = normalize(
            Dialect::Postgres,
            "s",
            "SELECT 'Hello  World', $f$ A  b $f$",
        );
        assert_eq!(n, "select 'Hello  World' , $f$ A  b $f$");
        assert_ne!(
            normalize(Dialect::Sqlite, "main", "SELECT 'a'"),
            normalize(Dialect::Sqlite, "main", "SELECT 'A'")
        );
    }

    #[test]
    fn the_schema_of_each_side_is_left_out() {
        let src = normalize(Dialect::Postgres, "one", "SELECT * FROM one.t");
        let dst = normalize(Dialect::Postgres, "two", "SELECT * FROM two.t");
        assert_eq!(src, dst);
        // Another schema is part of the definition.
        assert_ne!(
            src,
            normalize(Dialect::Postgres, "one", "SELECT * FROM other.t")
        );
    }

    #[test]
    fn mysql_definer_and_quotes() {
        let a = "CREATE ALGORITHM=UNDEFINED DEFINER=`root`@`%` SQL SECURITY DEFINER VIEW `v` AS select `t`.`a` AS `a` from `db`.`t`";
        let b = "CREATE ALGORITHM=UNDEFINED DEFINER=`bob`@`localhost` SQL SECURITY DEFINER VIEW `v` AS select `t`.`a` AS `a` from `db`.`t`;";
        assert_eq!(
            normalize(Dialect::MySql, "db", a),
            normalize(Dialect::MySql, "db", b)
        );
        assert_eq!(
            without_definer(Dialect::MySql, b),
            "CREATE ALGORITHM=UNDEFINED SQL SECURITY DEFINER VIEW `v` AS select `t`.`a` AS `a` from `db`.`t`;"
        );
    }

    #[test]
    fn a_real_change_stays() {
        let a = normalize(Dialect::Sqlite, "main", "CREATE VIEW v AS SELECT a FROM t");
        let b = normalize(
            Dialect::Sqlite,
            "main",
            "CREATE VIEW v AS SELECT a, b FROM t",
        );
        assert_ne!(a, b);
    }

    #[test]
    fn retargets_the_schema_and_qualifies_the_name() {
        let target = Target {
            schemas: ("one", "two"),
            qualify_name: true,
            qualify_table: false,
        };
        let (sql, rewritten) = retarget(
            Dialect::Postgres,
            "CREATE VIEW one.v AS SELECT * FROM one.t JOIN other.u ON true",
            &target,
        );
        assert!(rewritten);
        assert_eq!(
            sql,
            "CREATE VIEW two.v AS SELECT * FROM two.t JOIN other.u ON true"
        );
        let (sql, rewritten) = retarget(Dialect::Sqlite, "CREATE VIEW v AS SELECT 1", &target);
        assert!(!rewritten);
        assert_eq!(sql, "CREATE VIEW two.v AS SELECT 1");
        // Data literals are not touched.
        let (sql, _) = retarget(
            Dialect::Postgres,
            "CREATE VIEW one.v AS SELECT 'one.x'",
            &target,
        );
        assert_eq!(sql, "CREATE VIEW two.v AS SELECT 'one.x'");
    }

    #[test]
    fn reads_the_columns_of_a_view() {
        let cols = |s: &str| view_columns(Dialect::Postgres, s);
        let names = |v: &[&str]| Some(v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>());
        assert_eq!(
            cols(
                "CREATE OR REPLACE VIEW s.v AS\n SELECT t.a, t.b AS x, count(*) AS n, COALESCE(c, 0) AS \"C2\"\n FROM t WHERE a > 1"
            ),
            names(&["a", "x", "n", "C2"])
        );
        assert_eq!(
            cols("CREATE VIEW v AS SELECT DISTINCT a, (b + 1) AS c FROM t UNION SELECT 1, 2"),
            names(&["a", "c"])
        );
        assert_eq!(cols("CREATE VIEW v AS SELECT * FROM t"), None);
        assert_eq!(cols("CREATE VIEW v AS SELECT a + 1 FROM t"), None);
    }

    #[test]
    fn a_routine_signature_is_its_parameters_and_result() {
        let sig = |s: &str| routine_signature(Dialect::Postgres, "a", s);
        let one = "CREATE OR REPLACE FUNCTION a.f(x integer)\n RETURNS integer\n LANGUAGE sql\nAS $function$ SELECT 1 $function$";
        let body = "CREATE OR REPLACE FUNCTION a.f(x integer)\n RETURNS integer\n LANGUAGE sql\nAS $function$ SELECT 2 $function$";
        let result = "CREATE OR REPLACE FUNCTION a.f(x integer)\n RETURNS bigint\n LANGUAGE sql\nAS $function$ SELECT 1 $function$";
        let param = "CREATE OR REPLACE FUNCTION a.f(y integer)\n RETURNS integer\n LANGUAGE sql\nAS $function$ SELECT 1 $function$";
        assert_eq!(sig(one), sig(body));
        assert_ne!(sig(one), sig(result));
        assert_ne!(sig(one), sig(param));
    }

    #[test]
    fn the_schema_in_a_routine_body_is_rewritten() {
        let target = Target {
            schemas: ("a", "b"),
            qualify_name: true,
            qualify_table: false,
        };
        let ddl = "CREATE FUNCTION a.f() RETURNS int LANGUAGE sql AS $$ SELECT count(*) FROM a.orders o JOIN other.a.x ON data.a.y = 1 WHERE note = 'x' $$";
        let (sql, rewritten) = retarget(Dialect::Postgres, ddl, &target);
        assert!(rewritten);
        assert_eq!(
            sql,
            "CREATE FUNCTION b.f() RETURNS int LANGUAGE sql AS $$ SELECT count(*) FROM b.orders o JOIN other.a.x ON data.a.y = 1 WHERE note = 'x' $$"
        );
        assert!(body_mentions(Dialect::Postgres, ddl, "a"));
        assert!(!body_mentions(Dialect::Postgres, ddl, "zzz"));
        // The old single-quoted body after AS too, quoted qualifier included.
        let (sql, _) = retarget(
            Dialect::Postgres,
            "CREATE FUNCTION a.f() RETURNS int AS 'SELECT 1 FROM \"A\".t' LANGUAGE sql",
            &target,
        );
        assert!(sql.contains("FROM b.t"), "{sql}");
        // A default, not a routine body, is left alone.
        let (sql, _) = retarget(
            Dialect::Postgres,
            "CREATE VIEW a.v AS SELECT 'a.orders' AS x",
            &target,
        );
        assert!(sql.contains("'a.orders'"), "{sql}");
    }

    #[test]
    fn a_body_that_names_the_schema_compares_as_one_that_does_not() {
        let src = "CREATE FUNCTION a.f() RETURNS int AS $$ SELECT count(*) FROM a.orders $$";
        let dst = "CREATE FUNCTION b.f() RETURNS int AS $$ SELECT count(*) FROM b.orders $$";
        assert_eq!(
            normalize(Dialect::Postgres, "a", src),
            normalize(Dialect::Postgres, "b", dst)
        );
        let still_a = "CREATE FUNCTION b.f() RETURNS int AS $$ SELECT count(*) FROM a.orders $$";
        assert_ne!(
            normalize(Dialect::Postgres, "a", src),
            normalize(Dialect::Postgres, "b", still_a)
        );
    }

    #[test]
    fn quoted_names_keep_their_case_where_the_dialect_does() {
        let pg = |s: &str| normalize(Dialect::Postgres, "public", s);
        assert_ne!(pg("SELECT \"Total\" FROM t"), pg("SELECT total FROM t"));
        assert_eq!(pg("SELECT \"total\" FROM t"), pg("SELECT TOTAL FROM t"));
        let ora = |s: &str| normalize(Dialect::Oracle, "hr", s);
        assert_ne!(ora("SELECT \"Total\" FROM t"), ora("SELECT total FROM t"));
        assert_eq!(ora("SELECT \"TOTAL\" FROM t"), ora("SELECT total FROM t"));
        // Case-insensitive names fold.
        assert_eq!(
            normalize(Dialect::MySql, "db", "SELECT `Total` FROM t"),
            normalize(Dialect::MySql, "db", "SELECT total FROM t")
        );
        assert_eq!(
            normalize(Dialect::SqlServer, "dbo", "SELECT [Total] FROM t"),
            normalize(Dialect::SqlServer, "dbo", "SELECT total FROM t")
        );
        assert_eq!(
            normalize(Dialect::Sqlite, "main", "SELECT \"Total\" FROM t"),
            normalize(Dialect::Sqlite, "main", "SELECT total FROM t")
        );
        assert_eq!(
            normalize(Dialect::DuckDb, "main", "SELECT \"Total\" FROM t"),
            normalize(Dialect::DuckDb, "main", "SELECT total FROM t")
        );
    }

    #[test]
    fn qualifies_the_table_of_a_trigger() {
        let target = Target {
            schemas: ("db", "db"),
            qualify_name: true,
            qualify_table: true,
        };
        let (sql, _) = retarget(
            Dialect::MySql,
            "CREATE TRIGGER `trg` BEFORE INSERT ON `t` FOR EACH ROW SET NEW.a = 1",
            &target,
        );
        assert_eq!(
            sql,
            "CREATE TRIGGER db.`trg` BEFORE INSERT ON db.`t` FOR EACH ROW SET NEW.a = 1"
        );
    }

    #[test]
    fn or_replace_is_added_once() {
        assert_eq!(
            or_replace(Dialect::DuckDb, "CREATE VIEW v AS SELECT 1", "REPLACE"),
            "CREATE OR REPLACE VIEW v AS SELECT 1"
        );
        assert_eq!(
            or_replace(
                Dialect::DuckDb,
                "CREATE OR REPLACE VIEW v AS SELECT 1",
                "REPLACE"
            ),
            "CREATE OR REPLACE VIEW v AS SELECT 1"
        );
        assert_eq!(
            or_replace(Dialect::SqlServer, "create view v as select 1", "ALTER"),
            "create OR ALTER view v as select 1"
        );
    }

    #[test]
    fn cuts_the_statements_after_the_first() {
        let sql = "CREATE OR REPLACE TRIGGER \"HR\".\"T\" BEFORE INSERT ON \"HR\".\"E\"\nBEGIN\n NULL;\nEND;\n\nALTER TRIGGER \"HR\".\"T\" ENABLE;";
        assert!(first_statement(Dialect::Oracle, sql).ends_with("END;"));
        assert_eq!(
            bare("CREATE VIEW v AS SELECT 1;\n/", false),
            "CREATE VIEW v AS SELECT 1"
        );
        assert_eq!(bare("BEGIN NULL; END;\n/", true), "BEGIN NULL; END;");
    }

    #[test]
    fn routine_names_have_arguments() {
        assert_eq!(base_name("add(integer, integer)"), "add");
        assert_eq!(arguments("add(integer, integer)"), "(integer, integer)");
        assert_eq!(base_name("f"), "f");
        assert_eq!(arguments("f"), "");
    }
}
