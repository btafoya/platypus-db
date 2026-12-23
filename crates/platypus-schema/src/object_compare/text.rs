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
    /// A quoted name without its quotes, lower-cased.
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
                TokenKind::QuotedIdent => (Kind::Quoted, unquote(raw).to_lowercase()),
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
    toks[i].is_name() && toks[i].text == schema && toks.get(i + 1).is_some_and(|t| t.is_symbol("."))
}

/// A definition as a database that reformats it would still give it back the same: tokens
/// separated by one space, names and keywords in lower case without their quotes, comments
/// and the final `;` gone, the qualifier of `schema` (the schema the definition is read
/// from) and the `DEFINER` of MySQL left out. String literals and dollar-quoted bodies stay
/// as they were.
pub(super) fn normalize(dialect: Dialect, schema: &str, sql: &str) -> String {
    let toks = tokenize(dialect, sql);
    let schema = schema.to_lowercase();
    let mut parts: Vec<&str> = Vec::with_capacity(toks.len());
    let mut i = 0;
    while i < toks.len() {
        if qualifier_at(&toks, i, &schema) {
            i += 2;
        } else if definer_at(dialect, &toks, i) {
            i = after_definer(&toks, i + 2);
        } else {
            parts.push(&toks[i].text);
            i += 1;
        }
    }
    while parts.last().is_some_and(|p| matches!(*p, ";" | "/")) {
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
        let b = "create or replace view \"public\".\"V\" as select a,b from t -- comment\n";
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
        // Literals are not touched.
        let (sql, _) = retarget(
            Dialect::Postgres,
            "CREATE VIEW one.v AS SELECT 'one.x'",
            &target,
        );
        assert_eq!(sql, "CREATE VIEW two.v AS SELECT 'one.x'");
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
