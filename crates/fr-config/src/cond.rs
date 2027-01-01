//! Restricted declarative condition subset for patch expressions.
//!
//! Replaces dsh's `!!js` tag per PRD 5 / CONFIG-4 (2026-10-22 Q3A ruling):
//! env chains with `??` defaults, equality comparisons, platform ternaries,
//! bare env reads, literals, the profile-context boolean, and the one
//! `jsonParse(string)` call form (PRD decision 48 Q1A: the dsh shipped sdk
//! profile's JSON.parse env mapping). Arbitrary JS is never evaluated.
//! Precedence matches JS (dsh `!!js` expressions run under real JS):
//! ternary < `??` < equality < operands, so `env.X ?? 'a' === 'b'`
//! coalesces `env.X` with `'a' === 'b'`.

use serde_json::Value;

use crate::startup::HeadlessStartupFacts;

/// Boxed environment lookup shared by all evaluation contexts.
pub type EnvLookup = Box<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// Evaluation environment for one patch parse.
///
/// `env` resolves an environment variable name; `has_profile_context` is the
/// fr equivalent of dsh's `ctx.get('profileContext')` (an entry/profile
/// context exists); `platform` is one of `linux` / `macos` / `windows`.
pub struct EvalContext {
    /// Environment lookup (name to value).
    pub env: EnvLookup,
    /// Whether an entry/profile context exists.
    pub has_profile_context: bool,
    /// Platform identifier used by `platform` operands.
    pub platform: &'static str,
    /// The headless startup facts `ctx.headlessStartup.*` operands read
    /// (empty outside a headless profile compile).
    pub headless_startup: HeadlessStartupFacts,
}

impl std::fmt::Debug for EvalContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EvalContext")
            .field("has_profile_context", &self.has_profile_context)
            .field("platform", &self.platform)
            .finish_non_exhaustive()
    }
}

impl EvalContext {
    /// A context over the live process environment and host platform.
    #[must_use]
    pub fn process(has_profile_context: bool) -> Self {
        Self {
            env: Box::new(process_env),
            has_profile_context,
            platform: host_platform(),
            headless_startup: HeadlessStartupFacts::default(),
        }
    }

    /// A neutral context for tests and offline tooling: empty environment,
    /// profile context present, linux platform.
    #[must_use]
    pub fn neutral() -> Self {
        Self {
            env: Box::new(|_name| None),
            has_profile_context: true,
            platform: "linux",
            headless_startup: HeadlessStartupFacts::default(),
        }
    }

    /// Binds the headless startup facts for `ctx.headlessStartup.*`
    /// operands (the host's pre-compile argv scan of a headless profile).
    #[must_use]
    pub fn with_headless_startup(mut self, facts: HeadlessStartupFacts) -> Self {
        self.headless_startup = facts;
        self
    }
}

fn process_env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// Maps the host OS to the subset's platform identifier.
#[must_use]
pub const fn host_platform() -> &'static str {
    std::env::consts::OS
}

/// Upper bound on nested expression depth (parentheses, ternary branches,
/// `jsonParse` arguments).
///
/// dsh runs real JS, whose parser rejects runaway nesting before any
/// evaluation happens. The subset must refuse it too instead of recursing
/// until the process aborts on a stack overflow: an abort carries no patch-row
/// diagnostic and no exit code, so it would bypass every fail-closed channel
/// the configuration layer promises.
const MAX_NESTING_DEPTH: usize = 64;

/// One node of the restricted expression grammar.
///
/// Parsing builds this tree first and evaluation walks it afterwards. That
/// split is what keeps the two JS evaluation-order properties the subset must
/// preserve — a ternary and `??` evaluate only the branch they select —
/// without asking the parser to short-circuit while it is still consuming
/// tokens.
#[derive(Debug, Clone, PartialEq)]
enum Expr {
    Literal(Value),
    Env(String),
    ProfileContext,
    NegatedProfileContext,
    Platform,
    HeadlessStartupAdditionalWritableRoots,
    JsonParse(Box<Self>),
    Ternary {
        cond: Box<Self>,
        when_true: Box<Self>,
        when_false: Box<Self>,
    },
    Coalesce {
        lhs: Box<Self>,
        rhs: Box<Self>,
    },
    Equality {
        lhs: Box<Self>,
        rhs: Box<Self>,
        strict: bool,
    },
}

impl Expr {
    fn evaluate(&self, ctx: &EvalContext) -> Result<Value, String> {
        match self {
            Self::Literal(value) => Ok(value.clone()),
            Self::Env(name) => Ok((ctx.env)(name).map_or(Value::Null, Value::String)),
            Self::ProfileContext => Ok(Value::Bool(ctx.has_profile_context)),
            Self::NegatedProfileContext => Ok(Value::Bool(!ctx.has_profile_context)),
            Self::Platform => Ok(Value::String(ctx.platform.to_owned())),
            Self::HeadlessStartupAdditionalWritableRoots => Ok(ctx
                .headless_startup
                .additional_writable_roots
                .as_ref()
                .map_or_else(
                    || Value::Null,
                    |roots| Value::Array(roots.iter().cloned().map(Value::String).collect()),
                )),
            Self::JsonParse(inner) => {
                let Value::String(text) = inner.evaluate(ctx)? else {
                    return Err("jsonParse requires a string argument".to_owned());
                };
                serde_json::from_str::<Value>(&text)
                    .map_err(|error| format!("jsonParse argument is not valid JSON: {error}"))
            }
            Self::Ternary {
                cond,
                when_true,
                when_false,
            } => match cond.evaluate(ctx)? {
                Value::Bool(true) => when_true.evaluate(ctx),
                Value::Bool(false) => when_false.evaluate(ctx),
                other => Err(format!("ternary condition must be boolean, got {other}")),
            },
            Self::Coalesce { lhs, rhs } => {
                // JS `??` evaluates the right side only when the left side is
                // nullish. The subset's `Null` covers both JS `null` and an
                // absent `env.X` (`process.env.X` is `undefined`), so this
                // also short-circuits an unset variable.
                let left = lhs.evaluate(ctx)?;
                if left.is_null() {
                    rhs.evaluate(ctx)
                } else {
                    Ok(left)
                }
            }
            Self::Equality { lhs, rhs, strict } => {
                let left = lhs.evaluate(ctx)?;
                let right = rhs.evaluate(ctx)?;
                Ok(Value::Bool(if *strict {
                    strict_eq(&left, &right)
                } else {
                    js_loose_eq(&left, &right)
                }))
            }
        }
    }
}

/// Evaluates one expression of the restricted subset.
///
/// # Errors
///
/// Returns a human-readable reason for expressions outside the subset
/// (unsupported syntax, malformed literals, unbalanced parentheses, nesting
/// deeper than the nesting limit); the caller rejects the whole patch
/// document (fail-closed).
pub fn eval(text: &str, ctx: &EvalContext) -> Result<Value, String> {
    let mut parser = Parser::new(text);
    let expr = parser.parse_ternary()?;
    parser.finish()?;
    expr.evaluate(ctx)
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
    depth: usize,
}

impl Parser {
    fn new(text: &str) -> Self {
        Self {
            chars: text.chars().collect(),
            pos: 0,
            depth: 0,
        }
    }

    /// Guards one level of recursion. Every path that re-enters the grammar
    /// goes through this, so a deeply nested document is refused with a
    /// diagnostic instead of overflowing the stack.
    fn enter(&mut self) -> Result<(), String> {
        self.depth += 1;
        if self.depth > MAX_NESTING_DEPTH {
            return Err(format!(
                "expression nesting too deep (limit {MAX_NESTING_DEPTH})"
            ));
        }
        Ok(())
    }

    const fn leave(&mut self) {
        self.depth -= 1;
    }

    fn finish(&mut self) -> Result<(), String> {
        self.skip_ws();
        if self.pos < self.chars.len() {
            Err(format!(
                "unexpected trailing input at column {}: {}",
                self.pos,
                self.rest_head()
            ))
        } else {
            Ok(())
        }
    }

    fn rest_head(&self) -> String {
        self.chars[self.pos..(self.pos + 24).min(self.chars.len())]
            .iter()
            .collect()
    }

    fn skip_ws(&mut self) {
        while self.pos < self.chars.len() && self.chars[self.pos].is_whitespace() {
            self.pos += 1;
        }
    }

    fn eat(&mut self, token: &str) -> bool {
        self.skip_ws();
        let token_chars: Vec<char> = token.chars().collect();
        if self.chars[self.pos..].starts_with(token_chars.as_slice()) {
            self.pos += token_chars.len();
            true
        } else {
            false
        }
    }

    fn lookahead_is(&mut self, token: &str) -> bool {
        self.skip_ws();
        let token_chars: Vec<char> = token.chars().collect();
        self.chars[self.pos..].starts_with(token_chars.as_slice())
    }

    fn parse_ternary(&mut self) -> Result<Expr, String> {
        self.enter()?;
        let outcome = self.parse_ternary_inner();
        self.leave();
        outcome
    }

    fn parse_ternary_inner(&mut self) -> Result<Expr, String> {
        let cond = self.parse_coalesce()?;
        // A single `?` opens a ternary; `??` is the nullish-coalescing
        // default operator and must not be consumed here.
        if self.lookahead_is("?") && !self.lookahead_is("??") {
            self.eat("?");
            let when_true = self.parse_ternary()?;
            if !self.eat(":") {
                return Err("ternary requires ':' before the false branch".to_owned());
            }
            let when_false = self.parse_ternary()?;
            return Ok(Expr::Ternary {
                cond: Box::new(cond),
                when_true: Box::new(when_true),
                when_false: Box::new(when_false),
            });
        }
        Ok(cond)
    }

    /// JS nullish coalescing sits between the ternary and equality levels
    /// (`a ?? b === c` is `a ?? (b === c)` under real JS, which is what dsh
    /// `!!js` expressions run): the chain is left-associative and coalesces
    /// only a null lhs.
    fn parse_coalesce(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_equality()?;
        while self.lookahead_is("??") {
            self.eat("??");
            let rhs = self.parse_equality()?;
            lhs = Expr::Coalesce {
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_equality(&mut self) -> Result<Expr, String> {
        let lhs = self.parse_operand()?;
        self.skip_ws();
        // `===` must be tried before `==`, and both before a lone operand.
        if self.eat("===") {
            let rhs = self.parse_operand()?;
            return Ok(Expr::Equality {
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                strict: true,
            });
        }
        if self.eat("==") {
            let rhs = self.parse_operand()?;
            return Ok(Expr::Equality {
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                strict: false,
            });
        }
        Ok(lhs)
    }

    fn parse_operand(&mut self) -> Result<Expr, String> {
        if self.eat("(") {
            let inner = self.parse_ternary()?;
            if !self.eat(")") {
                return Err("unbalanced '('".to_owned());
            }
            return Ok(inner);
        }
        if self.lookahead_is("jsonParse(") {
            // The one call form (the dsh shipped sdk profile's
            // JSON.parse mapping, PRD decision 48 Q1A): the argument is
            // a string-valued subset expression whose text parses as
            // JSON; anything else fails closed. A name only spelled like
            // the call (jsonParseX) falls through to the literal
            // refusal.
            self.eat("jsonParse(");
            let inner = self.parse_ternary()?;
            self.skip_ws();
            if !self.eat(")") {
                return Err("unbalanced '(' in jsonParse".to_owned());
            }
            return Ok(Expr::JsonParse(Box::new(inner)));
        }
        if self.eat("!profile-context") {
            return Ok(Expr::NegatedProfileContext);
        }
        if self.eat("profile-context") {
            return Ok(Expr::ProfileContext);
        }
        if self.eat("platform") {
            return Ok(Expr::Platform);
        }
        if self.eat("ctx.headlessStartup.additionalWritableRoots") {
            return Ok(Expr::HeadlessStartupAdditionalWritableRoots);
        }
        if self.eat("env.") {
            let name = self.parse_ident("env variable name")?;
            return Ok(Expr::Env(name));
        }
        self.parse_literal()
    }

    fn parse_ident(&mut self, what: &str) -> Result<String, String> {
        self.skip_ws();
        let mut ident = String::new();
        while let Some(&ch) = self.chars.get(self.pos) {
            if ch.is_ascii_alphanumeric() || ch == '_' || ch == '$' {
                ident.push(ch);
                self.pos += 1;
            } else {
                break;
            }
        }
        // JS identifier-start without the unicode escapes: a letter, `_`, or
        // `$` (dsh reads `process.env._JAVA_OPTIONS` through real JS dot
        // access); a digit-leading name is not dot-accessible JS and stays
        // rejected.
        if ident.is_empty()
            || !ident
                .chars()
                .next()
                .is_some_and(|ch: char| ch.is_ascii_alphabetic() || ch == '_' || ch == '$')
        {
            return Err(format!("expected {what} at column {}", self.pos));
        }
        Ok(ident)
    }

    fn parse_literal(&mut self) -> Result<Expr, String> {
        self.skip_ws();
        if self.pos >= self.chars.len() {
            return Err("unexpected end of expression".to_owned());
        }
        let first = self.chars[self.pos];
        // String literals accept single or double quotes; the subset defines
        // no escape sequences, so the content is taken verbatim.
        if matches!(first, '"' | '\'') {
            self.pos += 1;
            let mut content = String::new();
            loop {
                match self.chars.get(self.pos) {
                    None => {
                        return Err(format!("unterminated string literal starting with {first}"));
                    }
                    Some(&ch) => {
                        self.pos += 1;
                        if ch == first {
                            break;
                        }
                        content.push(ch);
                    }
                }
            }
            return Ok(Expr::Literal(Value::String(content)));
        }
        // Bare token: extends until a subset boundary (whitespace, operator,
        // or punctuation).
        let mut token = String::new();
        while let Some(&ch) = self.chars.get(self.pos) {
            if ch.is_whitespace() || matches!(ch, '?' | ':' | '(' | ')' | '=') {
                break;
            }
            token.push(ch);
            self.pos += 1;
        }
        serde_json::from_str::<Value>(&token)
            .map(Expr::Literal)
            .map_err(|e| format!("unsupported or malformed literal token `{token}`: {e}"))
    }
}

fn strict_eq(lhs: &Value, rhs: &Value) -> bool {
    match (lhs, rhs) {
        // JS `===` compares Numbers by f64 value: `1 === 1.0` is true, and
        // precision loss above 2**53 is part of the semantics (dsh `!!js`
        // expressions run under real JS). serde_json Numbers are finite,
        // so the f64 projection has no NaN/inf case.
        (Value::Number(lhs), Value::Number(rhs)) => lhs.as_f64() == rhs.as_f64(),
        _ => lhs == rhs,
    }
}

/// JS abstract equality (`==`), the subset of the coercion table the
/// restricted grammar can reach.
///
/// dsh runs real JS, so `env.FR_PORT == 8080` compares the string `"8080"`
/// with the number `8080` and yields `true`. Encoding `==` as `===` silently
/// sends such a document down the false branch with no diagnostic — the worst
/// of both worlds, since the subset advertises JS precedence and semantics.
///
/// The reachable operands are JSON scalars (string, finite number, boolean,
/// `null`) and structures the grammar cannot build (no arrays or objects), so
/// the ES2023 abstract-equality algorithm collapses to these rules:
///
/// - same type: strict comparison (numbers by f64 value)
/// - `null` equals only `null`/`undefined` (the subset has one `Null` for
///   both); it never equals `0`, `false`, or `""`
/// - boolean against any other type: the boolean coerces to `0`/`1` first
/// - string against number: the string coerces to a number (`""` is `0`, a
///   non-numeric string is `NaN`, and `NaN` equals nothing)
fn js_loose_eq(lhs: &Value, rhs: &Value) -> bool {
    if same_js_type(lhs, rhs) {
        return strict_eq(lhs, rhs);
    }
    match (lhs, rhs) {
        // The subset models JS `null` and `undefined` as one `Null`, so no
        // cross-type coercion of null applies: `null == 0` is false.
        (Value::Null, _) | (_, Value::Null) => false,
        // A boolean against any other type coerces to 0/1 first, then the
        // comparison restarts (`false == 0`, `false == ""`, `true == 1`).
        (Value::Bool(flag), other) | (other, Value::Bool(flag)) => {
            js_loose_eq(&Value::Number(u64::from(*flag).into()), other)
        }
        // A string against a number coerces the string to a number; a
        // non-numeric string is `NaN` and compares equal to nothing.
        (Value::String(text), Value::Number(rhs_number)) => {
            js_string_to_number(text).is_some_and(|coerced| coerced == js_number(rhs_number))
        }
        (Value::Number(lhs_number), Value::String(text)) => {
            js_string_to_number(text).is_some_and(|coerced| js_number(lhs_number) == coerced)
        }
        // JSON scalars are the only reachable operands; anything else is not
        // a shape this grammar can build.
        _ => false,
    }
}

/// The numeric identity of a JSON number as JS sees it (an f64).
fn js_number(number: &serde_json::Number) -> f64 {
    number.as_f64().unwrap_or(f64::NAN)
}

/// Whether two values live in the same JS type bucket (`null` and `null`).
fn same_js_type(lhs: &Value, rhs: &Value) -> bool {
    std::mem::discriminant(lhs) == std::mem::discriminant(rhs) || (lhs.is_null() && rhs.is_null())
}

/// JS `Number(string)` for the cases abstract equality can reach: leading and
/// trailing whitespace is ignored, the empty string is `0`, a hex literal is
/// accepted, and anything else non-numeric is `NaN` (reported as `None`, which
/// compares equal to nothing).
fn js_string_to_number(text: &str) -> Option<f64> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Some(0.0);
    }
    let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    else {
        return trimmed
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite());
    };
    // A hex literal parses to an exact integer; the f64 conversion is the
    // comparison's numeric identity, and the mantissa rounding above 2**53 is
    // the same rounding JS `Number()` applies.
    #[expect(
        clippy::cast_precision_loss,
        reason = "JS Number() is an f64; the lossy conversion is the specified semantics"
    )]
    u64::from_str_radix(hex, 16).ok().map(|value| value as f64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ctx(env: Option<Vec<(&'static str, &'static str)>>) -> EvalContext {
        let map: std::collections::HashMap<String, String> = env
            .unwrap_or_default()
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect();
        EvalContext {
            env: Box::new(move |name: &str| map.get(name).cloned()),
            has_profile_context: true,
            platform: "linux",
            headless_startup: HeadlessStartupFacts::default(),
        }
    }

    #[test]
    fn strict_eq_compares_numbers_by_js_value() {
        let ctx = ctx(None);
        for text in [
            "60000 === 60000.0",
            "1 === 1",
            // Above 2**53 JS Numbers lose precision: both literals project
            // to the same f64, so JS (and this subset) compares them equal.
            "9007199254740993 === 9007199254740992",
        ] {
            assert_eq!(
                eval(text, &ctx).unwrap_or_else(|e| panic!("{text}: {e}")),
                Value::Bool(true),
                "{text}"
            );
        }
        for text in ["1 === 1.5", "1 === \"1\"", "1 === true"] {
            assert_eq!(
                eval(text, &ctx).unwrap_or_else(|e| panic!("{text}: {e}")),
                Value::Bool(false),
                "{text}"
            );
        }
    }

    #[test]
    fn js_precedence_nullish_binds_looser_than_equality() {
        // JS: `a ?? b === c` is `a ?? (b === c)` — a set lhs short-circuits
        // the comparison, a null lhs coalesces into the equality result.
        let set = ctx(Some(vec![("FR_X", "b")]));
        assert_eq!(
            eval("env.FR_X ?? 'a' === 'b'", &set).unwrap_or_else(|e| panic!("{e}")),
            json!("b"),
            "a set lhs short-circuits past the comparison"
        );
        assert_eq!(
            eval("env.FR_X ?? 'a' === 'b'", &ctx(None)).unwrap_or_else(|e| panic!("{e}")),
            json!(false),
            "null lhs coalesces into the equality result"
        );
        // The canonical dsh idiom with explicit parens is unchanged.
        assert_eq!(
            eval("(env.FR_X ?? 'a') === 'b'", &set).unwrap_or_else(|e| panic!("{e}")),
            json!(true)
        );
    }

    #[test]
    fn env_chain_accepts_env_reads_as_defaults() {
        // Defaults are equality-level expressions: `env.X ?? env.Y` is valid
        // JS under dsh and must evaluate, not reject.
        let y_only = ctx(Some(vec![("FR_Y", "z")]));
        assert_eq!(
            eval("env.FR_X ?? env.FR_Y", &y_only).unwrap_or_else(|e| panic!("{e}")),
            json!("z")
        );
        let x_set = ctx(Some(vec![("FR_X", "x"), ("FR_Y", "z")]));
        assert_eq!(
            eval("env.FR_X ?? env.FR_Y", &x_set).unwrap_or_else(|e| panic!("{e}")),
            json!("x")
        );
    }

    #[test]
    fn env_names_accept_js_identifier_leading_characters() {
        // JS dot access reaches `_`/`$`-leading names (`process.env
        // ._JAVA_OPTIONS` under dsh); digit-leading names are not
        // dot-accessible JS and stay rejected.
        let set = ctx(Some(vec![("_JAVA_OPTIONS", "j"), ("$VAR", "d")]));
        assert_eq!(
            eval("env._JAVA_OPTIONS", &set).unwrap_or_else(|e| panic!("{e}")),
            json!("j")
        );
        assert_eq!(
            eval("env.$VAR", &set).unwrap_or_else(|e| panic!("{e}")),
            json!("d")
        );
        assert!(
            eval("env.1VAR", &set).is_err(),
            "digit-leading names stay rejected"
        );
    }

    #[test]
    fn env_default_chain_matches_dsh_semantics() {
        // dsh: (process.env.DSH_PERMISSION_MODE ?? 'workspace-write') === 'danger-full-access'
        let set = ctx(Some(vec![("FR_PERMISSION_MODE", "danger-full-access")]));
        let absent = ctx(None);
        let other = ctx(Some(vec![("FR_PERMISSION_MODE", "bogus")]));
        let expr = "(env.FR_PERMISSION_MODE ?? 'workspace-write') === 'danger-full-access'";
        assert_eq!(
            eval(expr, &set).unwrap_or_else(|e| panic!("{e}")),
            json!(true)
        );
        assert_eq!(
            eval(expr, &absent).unwrap_or_else(|e| panic!("{e}")),
            json!(false)
        );
        assert_eq!(
            eval(expr, &other).unwrap_or_else(|e| panic!("{e}")),
            json!(false)
        );
    }

    #[test]
    fn json_parse_maps_the_shipped_env_the_q1a_way() {
        let neutral = ctx(None);
        assert_eq!(
            crate::cond::eval("jsonParse('true')", &neutral).expect("literal"),
            serde_json::json!(true)
        );
        assert_eq!(
            crate::cond::eval(
                "jsonParse(env.FR_MAX_TOKENS_AS_SUCCESS ?? 'true')",
                &neutral
            )
            .expect("unset maps true"),
            serde_json::json!(true)
        );
        let disabled = ctx(Some(vec![("FR_MAX_TOKENS_AS_SUCCESS", "false")]));
        assert_eq!(
            crate::cond::eval(
                "jsonParse(env.FR_MAX_TOKENS_AS_SUCCESS ?? 'true')",
                &disabled
            )
            .expect("given maps the parse"),
            serde_json::json!(false)
        );
        let route = ctx(Some(vec![("ROUTE", "{\"a\": [1, 2]}")]));
        assert_eq!(
            crate::cond::eval("jsonParse(env.ROUTE)", &route).expect("a json document"),
            serde_json::json!({ "a": [1, 2] })
        );
    }

    #[test]
    fn json_parse_refuses_non_string_and_illegal_arguments() {
        let bad = ctx(Some(vec![("BAD", "not json")]));
        let error = crate::cond::eval("jsonParse(env.BAD)", &bad).expect_err("illegal json");
        assert!(error.contains("not valid JSON"), "{error}");
        let error = crate::cond::eval("jsonParse(5)", &bad).expect_err("non-string");
        assert!(error.contains("string argument"), "{error}");
        let error = crate::cond::eval("jsonParse(env.MISSING)", &bad).expect_err("null operand");
        assert!(error.contains("string argument"), "{error}");
        // The unbalanced quote inside the argument refuses through the
        // string-literal rule (any parse error fails closed).
        crate::cond::eval("jsonParse(env.A ?? 'x", &bad).unwrap_err();
        // An unknown call-shaped name still fails closed as a literal.
        let error = crate::cond::eval("jsonParseX('true')", &bad).expect_err("unknown name");
        assert!(error.contains("jsonParseX"), "{error}");
    }

    #[test]
    fn ternary_selects_by_condition() {
        let set = ctx(Some(vec![("FR_PERMISSION_MODE", "danger-full-access")]));
        let expr = "(env.FR_PERMISSION_MODE ?? 'workspace-write') === 'danger-full-access' ? 'never' : 'ask'";
        assert_eq!(
            eval(expr, &set).unwrap_or_else(|e| panic!("{e}")),
            json!("never")
        );
        assert_eq!(
            eval(expr, &ctx(None)).unwrap_or_else(|e| panic!("{e}")),
            json!("ask")
        );
    }

    #[test]
    fn env_default_chain_supports_multiple_defaults() {
        // env.X absent: falls through both defaults; env.Y set: value kept.
        let absent = ctx(None);
        assert_eq!(
            eval("env.FR_X ?? 'a' ?? 'b'", &absent).unwrap_or_else(|e| panic!("{e}")),
            json!("a")
        );
        let set = ctx(Some(vec![("FR_Y", "")]));
        assert_eq!(
            eval("env.FR_Y ?? 'a' ?? 'b'", &set).unwrap_or_else(|e| panic!("{e}")),
            json!(""),
            "empty string is not nullish: default must not apply"
        );
    }

    #[test]
    fn bare_env_read_is_null_when_absent() {
        assert_eq!(
            eval("env.FR_TOOLS_MODE", &ctx(None)).unwrap_or_else(|e| panic!("{e}")),
            Value::Null
        );
        assert_eq!(
            eval(
                "env.FR_TOOLS_MODE",
                &ctx(Some(vec![("FR_TOOLS_MODE", "ptc")]))
            )
            .unwrap_or_else(|e| panic!("{e}")),
            json!("ptc")
        );
    }

    #[test]
    fn platform_ternary_and_equality() {
        let linux = EvalContext {
            env: Box::new(|_n| None),
            has_profile_context: true,
            platform: "linux",
            headless_startup: HeadlessStartupFacts::default(),
        };
        let macos = EvalContext {
            env: Box::new(|_n| None),
            has_profile_context: true,
            platform: "macos",
            headless_startup: HeadlessStartupFacts::default(),
        };
        let expr = "platform === 'linux' ? '/usr/bin' : null";
        assert_eq!(
            eval(expr, &linux).unwrap_or_else(|e| panic!("{e}")),
            json!("/usr/bin")
        );
        assert_eq!(
            eval(expr, &macos).unwrap_or_else(|e| panic!("{e}")),
            Value::Null
        );
    }

    #[test]
    fn profile_context_boolean_with_negation() {
        let yes = EvalContext {
            env: Box::new(|_n| None),
            has_profile_context: true,
            platform: "linux",
            headless_startup: HeadlessStartupFacts::default(),
        };
        let no = EvalContext {
            env: Box::new(|_n| None),
            has_profile_context: false,
            platform: "linux",
            headless_startup: HeadlessStartupFacts::default(),
        };
        assert_eq!(
            eval("profile-context", &yes).unwrap_or_else(|e| panic!("{e}")),
            json!(true)
        );
        assert_eq!(
            eval("!profile-context", &yes).unwrap_or_else(|e| panic!("{e}")),
            json!(false)
        );
        assert_eq!(
            eval("!profile-context", &no).unwrap_or_else(|e| panic!("{e}")),
            json!(true)
        );
    }

    #[test]
    fn literals_and_equality() {
        let neutral = ctx(None);
        assert_eq!(
            eval("null", &neutral).unwrap_or_else(|e| panic!("{e}")),
            Value::Null
        );
        assert_eq!(
            eval("true", &neutral).unwrap_or_else(|e| panic!("{e}")),
            json!(true)
        );
        assert_eq!(
            eval("'a' == \"a\"", &neutral).unwrap_or_else(|e| panic!("{e}")),
            json!(true)
        );
    }

    #[test]
    fn subset_rejects_arbitrary_js() {
        let neutral = ctx(None);
        let expressions = [
            "process.getBuiltinModule('node:path').resolve('')",
            "!ctx.get('profileContext')",
            "JSON.parse(env.X)",
            "['darwin'].includes('linux')",
            "env.X ?? {a: 1}",
        ];
        for expr in expressions {
            eval(expr, &neutral)
                .err()
                .unwrap_or_else(|| panic!("expression must be rejected: {expr}"));
        }
    }

    #[test]
    fn malformed_expressions_are_rejected() {
        let neutral = ctx(None);
        let _ = eval("(env.X ?? 'a'", &neutral).expect_err("unclosed paren");
        let _ = eval("env.X === ", &neutral).expect_err("dangling equality");
        let _ = eval("true ? 'a'", &neutral).expect_err("ternary missing colon");
        let _ = eval("1 ? 'a' : 'b' ?? ", &neutral).expect_err("dangling default");
    }

    /// Deeply nested input must come back as an ordinary `Err`, never as a
    /// stack overflow: an abort here would kill the process before any patch
    /// row diagnostic or exit code could be produced.
    #[test]
    fn deep_nesting_is_refused_without_overflowing_the_stack() {
        let neutral = ctx(None);
        for depth in [200usize, 2_000, 20_000] {
            let expression = format!("{}'x'{}", "(".repeat(depth), ")".repeat(depth));
            let error = eval(&expression, &neutral)
                .expect_err("nesting past the limit must be refused, not evaluated");
            assert!(
                error.contains("nesting too deep"),
                "depth {depth} must name the nesting limit, got: {error}"
            );
        }
        // Nested ternaries and jsonParse arguments share the same guard.
        let nested_ternary = format!("{}true{}", "true ? (".repeat(200), ") : null".repeat(200));
        let error = eval(&nested_ternary, &neutral).expect_err("ternary nesting is bounded");
        assert!(error.contains("nesting too deep"), "{error}");
        // A depth just inside the limit still evaluates. The outermost
        // `parse_ternary` call counts as one level, so the deepest accepted
        // parenthesis run is one short of the constant.
        let shallow = format!(
            "{}'x'{}",
            "(".repeat(MAX_NESTING_DEPTH - 1),
            ")".repeat(MAX_NESTING_DEPTH - 1)
        );
        assert_eq!(
            eval(&shallow, &neutral).unwrap_or_else(|e| panic!("{e}")),
            json!("x"),
            "the limit itself stays usable"
        );
        let too_deep = format!(
            "{}'x'{}",
            "(".repeat(MAX_NESTING_DEPTH),
            ")".repeat(MAX_NESTING_DEPTH)
        );
        assert!(
            eval(&too_deep, &neutral).is_err(),
            "one past the limit refuses"
        );
    }

    /// `==` is JS loose equality, not `===`: the whole point is that the
    /// string-typed environment compares equal to a numeric literal.
    #[test]
    fn loose_equality_follows_the_js_coercion_table() {
        let neutral = ctx(None);
        // The bug shape: an env value is always a string.
        let port = ctx(Some(vec![("FR_PORT", "8080")]));
        assert_eq!(
            eval("env.FR_PORT == 8080", &port).unwrap_or_else(|e| panic!("{e}")),
            json!(true),
            "a string env value equals its numeric literal under `==`"
        );
        assert_eq!(
            eval("env.FR_PORT === 8080", &port).unwrap_or_else(|e| panic!("{e}")),
            json!(false),
            "`===` still refuses the cross-type comparison"
        );
        for (expression, expected) in [
            ("'8080' == 8080", true),
            ("'1' == 1", true),
            ("'' == 0", true),
            ("'  1  ' == 1", true),
            ("false == 0", true),
            ("true == 1", true),
            ("null == null", true),
            ("'a' == 0", false),
            ("null == 0", false),
            ("null == false", false),
            ("null == ''", false),
            ("1 == 2", false),
        ] {
            assert_eq!(
                eval(expression, &neutral).unwrap_or_else(|e| panic!("{expression}: {e}")),
                json!(expected),
                "{expression}"
            );
        }
    }

    /// `??` and the ternary must not evaluate the branch they skip: an
    /// expression that would fail on the untaken side stays valid.
    #[test]
    fn unselected_branches_are_never_evaluated() {
        // A set lhs short-circuits the `??` right side, whose argument is not
        // valid JSON — evaluating it would reject the whole document.
        let set = ctx(Some(vec![("FR_X", "ready"), ("FR_BAD", "not json")]));
        assert_eq!(
            eval("env.FR_X ?? jsonParse(env.FR_BAD)", &set).unwrap_or_else(|e| panic!("{e}")),
            json!("ready"),
            "the nullish right side is skipped when the left side is set"
        );
        // Only the selected ternary branch is evaluated.
        assert_eq!(
            eval("platform === 'linux' ? 'ok' : jsonParse(env.FR_BAD)", &set)
                .unwrap_or_else(|e| panic!("{e}")),
            json!("ok"),
            "the unselected ternary branch is skipped"
        );
        // The taken branch is still evaluated, so its failure surfaces.
        let absent = ctx(Some(vec![("FR_BAD", "not json")]));
        let error = eval("env.FR_X ?? jsonParse(env.FR_BAD)", &absent)
            .expect_err("the taken branch's failure still fails closed");
        assert!(error.contains("not valid JSON"), "{error}");
    }

    #[test]
    fn headless_startup_additional_writable_roots_expression() {
        let facts = crate::startup::HeadlessStartupFacts {
            additional_writable_roots: Some(vec!["/tmp/one".to_owned(), "/tmp/two".to_owned()]),
        };
        let ctx = EvalContext::neutral().with_headless_startup(facts);
        assert_eq!(
            eval("ctx.headlessStartup.additionalWritableRoots", &ctx)
                .unwrap_or_else(|e| panic!("{e}")),
            json!(["/tmp/one", "/tmp/two"])
        );
        assert_eq!(
            eval(
                "ctx.headlessStartup.additionalWritableRoots",
                &EvalContext::neutral()
            )
            .unwrap_or_else(|e| panic!("{e}")),
            Value::Null
        );
        eval("ctx.other.field", &ctx).unwrap_err();
    }
}
