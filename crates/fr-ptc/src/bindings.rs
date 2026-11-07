// Rust guideline compliant 2026-11-07
//! Binding-name validation before any process starts (dsh
//! `ptc-runtime-node/src/bindings.ts` 1:1: `validateBindings`).
//!
//! The vocabulary is the shared portable set (dsh
//! `ptc-runtime/src/index.ts` lines 42-89: `RESERVED_BINDING_GLOBALS`,
//! `RESERVED_ERROR_MEMBERS`, `DUNDER_MEMBER`, `PORTABLE_RESERVED_WORDS`).
//!
//! The portability promise is the contract: a namespace list valid on
//! one backend must be valid on every backend, so the reserved-word
//! check is the ECMAScript union Python set (not one language's), the
//! reserved globals refuse every backend-owned slot (`console` is this
//! backend's log-capture slot; the dunder entries exist for the
//! Python side and are refused here too), and `__proto__` is never
//! refused — names that satisfy the identifier rule are injected as
//! ordinary own keys on null-prototype hosts.

use std::collections::BTreeSet;

/// ASCII-letter or underscore, then alphanumerics or underscore
/// (checked char-by-char; [`is_identifier`]).
fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    let starts = first.is_ascii_alphabetic() || first == '_';
    starts && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

/// Backend-owned global slots every backend refuses.
///
/// The dsh `RESERVED_BINDING_GLOBALS` rationale: `console` is the
/// log-capture slot; `__dsh_main__`/`__builtins__`/`__name__` are the
/// Python backend's wrapper and seeded globals; `__debug__` is a
/// the `CPython` compile-time constant an injected global could never
/// shadow.
pub const RESERVED_BINDING_GLOBALS: [&str; 5] = [
    "console",
    "__dsh_main__",
    "__builtins__",
    "__name__",
    "__debug__",
];

/// Error-member names every backend refuses (dsh
/// `RESERVED_ERROR_MEMBERS`): the JS `Error` exclusions plus Python's
/// exception-protocol members; dunder forms are refused wholesale by
/// [`is_dunder_member`].
pub const RESERVED_ERROR_MEMBERS: [&str; 6] = [
    "name",
    "message",
    "stack",
    "args",
    "with_traceback",
    "add_note",
];

/// Reserved words of every portable target language.
///
/// The dsh `PORTABLE_RESERVED_WORDS` table: ECMAScript reserved words
/// and reserved-in-strict-mode names, plus Python 3.x keywords and
/// soft keywords not already above (`type` and `_` are soft keywords:
/// legal in practice, reserved here for safety).
pub const PORTABLE_RESERVED_WORDS: &[&str] = &[
    // ECMAScript reserved words and reserved-in-strict-mode names.
    "await",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "debugger",
    "default",
    "delete",
    "do",
    "else",
    "enum",
    "export",
    "extends",
    "false",
    "finally",
    "for",
    "function",
    "if",
    "import",
    "in",
    "instanceof",
    "new",
    "null",
    "return",
    "super",
    "switch",
    "this",
    "throw",
    "true",
    "try",
    "typeof",
    "var",
    "void",
    "while",
    "with",
    "yield",
    "let",
    "static",
    "implements",
    "interface",
    "package",
    "private",
    "protected",
    "public",
    "arguments",
    "eval",
    // Python 3.x keywords and soft keywords not already above.
    "False",
    "None",
    "True",
    "and",
    "as",
    "assert",
    "async",
    "def",
    "del",
    "elif",
    "except",
    "from",
    "global",
    "is",
    "lambda",
    "nonlocal",
    "not",
    "or",
    "pass",
    "raise",
    "match",
    "type",
    "_",
];

/// Whether one name has the dunder form (dsh `DUNDER_MEMBER`:
/// The `__x__` form with a non-empty middle).
#[must_use]
pub fn is_dunder_member(name: &str) -> bool {
    let Some(middle) = name.strip_prefix("__") else {
        return false;
    };
    middle.ends_with("__") && middle.len() > 2
}

/// The binding rejection (dsh `validateBindings` thrown messages,
/// verbatim: the model-facing refusal text stays byte-identical).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BindingError {
    /// The global failed the identifier or reserved-word rule.
    #[error("dsh-ptc-runtime-node: binding global {0} is not a usable identifier")]
    NotUsableIdentifier(String),
    /// The global names a backend-owned slot.
    #[error("dsh-ptc-runtime-node: reserved binding global {0}")]
    ReservedGlobal(String),
    /// The same global was declared twice.
    #[error("dsh-ptc-runtime-node: duplicate binding global {0}")]
    DuplicateGlobal(String),
    /// The error-class name failed the identifier or reserved-word rule.
    #[error("dsh-ptc-runtime-node: binding error class {0} is not a usable identifier")]
    NotUsableErrorClass(String),
    /// The error-class name collided with a namespace global or sibling class.
    #[error("dsh-ptc-runtime-node: duplicate injected global {0}")]
    DuplicateInjectedGlobal(String),
    /// The error member was empty, reserved, or dunder-form.
    #[error("dsh-ptc-runtime-node: binding error member property {0} is not usable")]
    NotUsableErrorMember(String),
}

impl BindingError {
    /// The rejected name, quoted the dsh `JSON.stringify` way (the
    /// message bodies embed the quoted name verbatim).
    fn quoted(name: &str) -> String {
        format!("\"{name}\"")
    }
}

/// One declared error-class contract (dsh `PtcBindingErrorClass`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorClassDecl {
    /// Constructor global and resulting `Error.name`.
    pub name: String,
    /// Non-empty own property carrying the failed member name.
    pub member_name_property: String,
}

/// One declared binding namespace, post-validation view (the function
/// bodies stay host-side; only the names cross into the boot payload).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamespaceDecl {
    /// The global identifier the program sees.
    pub global: String,
    /// The callable member names, in declaration order.
    pub names: Vec<String>,
    /// The optional typed-rejection contract.
    pub error_class: Option<ErrorClassDecl>,
}

/// Validates one namespace declaration (dsh `validateBindings` global
/// pass, bindings.ts lines 13-33).
///
/// # Errors
///
/// The first refusal in the dsh iteration order: identifier rule,
/// reserved slot, duplicate.
pub fn validate_namespace_decl(
    decl: &NamespaceDecl,
    seen: &mut BTreeSet<String>,
) -> Result<(), BindingError> {
    let quoted = BindingError::quoted(&decl.global);
    if !is_identifier(&decl.global) || PORTABLE_RESERVED_WORDS.contains(&decl.global.as_str()) {
        return Err(BindingError::NotUsableIdentifier(quoted));
    }
    if RESERVED_BINDING_GLOBALS.contains(&decl.global.as_str()) {
        return Err(BindingError::ReservedGlobal(quoted));
    }
    if !seen.insert(decl.global.clone()) {
        return Err(BindingError::DuplicateGlobal(quoted));
    }
    Ok(())
}

/// Validates the error-class half of the declarations (dsh
/// `validateBindings` second pass, bindings.ts lines 34-53).
///
/// # Errors
///
/// The first refusal: the class-name rules, the duplicate-injected
/// rule against both namespace globals and sibling classes, then the
/// member-property rules.
pub fn validate_error_class_decls(decls: &[NamespaceDecl]) -> Result<(), BindingError> {
    let mut error_class_names: Vec<String> = Vec::new();
    for decl in decls {
        let Some(class) = &decl.error_class else {
            continue;
        };
        let quoted = BindingError::quoted(&class.name);
        if !is_identifier(&class.name) || PORTABLE_RESERVED_WORDS.contains(&class.name.as_str()) {
            return Err(BindingError::NotUsableErrorClass(quoted));
        }
        if RESERVED_BINDING_GLOBALS.contains(&class.name.as_str()) {
            return Err(BindingError::ReservedGlobal(quoted));
        }
        let collides_namespace = decls.iter().any(|other| other.global == class.name);
        if collides_namespace || error_class_names.iter().any(|name| name == &class.name) {
            return Err(BindingError::DuplicateInjectedGlobal(quoted));
        }
        let member = &class.member_name_property;
        if member.is_empty()
            || RESERVED_ERROR_MEMBERS.contains(&member.as_str())
            || is_dunder_member(member)
        {
            return Err(BindingError::NotUsableErrorMember(BindingError::quoted(
                member,
            )));
        }
        error_class_names.push(class.name.clone());
    }
    Ok(())
}

/// The full pre-spawn validation: every namespace global, then every
/// error class (dsh `validateBindings`).
///
/// # Errors
///
/// The first refusal across both passes.
pub fn validate_bindings(decls: &[NamespaceDecl]) -> Result<(), BindingError> {
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for decl in decls {
        validate_namespace_decl(decl, &mut seen)?;
    }
    validate_error_class_decls(decls)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn namespace(global: &str) -> NamespaceDecl {
        NamespaceDecl {
            global: global.to_owned(),
            names: vec!["probe".to_owned()],
            error_class: None,
        }
    }

    fn tools_with(class: Option<ErrorClassDecl>) -> NamespaceDecl {
        NamespaceDecl {
            global: "tools".to_owned(),
            names: vec!["__proto__".to_owned(), "constructor".to_owned()],
            error_class: class,
        }
    }

    #[test]
    fn reserved_globals_are_rejected() {
        for name in [
            "console",
            "__dsh_main__",
            "__builtins__",
            "__name__",
            "__debug__",
        ] {
            assert_eq!(
                validate_bindings(&[namespace(name)]),
                Err(BindingError::ReservedGlobal(format!("\"{name}\""))),
                "{name}"
            );
        }
        for word in ["lambda", "await", "class", "eval", "match", "type", "_"] {
            assert!(
                matches!(
                    validate_bindings(&[namespace(word)]),
                    Err(BindingError::NotUsableIdentifier(_))
                ),
                "{word}"
            );
        }
    }

    #[test]
    fn proto_and_dunder_globals_pass() {
        // `__proto__` and dunder forms are valid portable identifiers;
        // they become ordinary own keys, never prototype collisions.
        validate_bindings(&[namespace("__proto__")]).expect("__proto__ global is portable");
        validate_bindings(&[namespace("__middle__")]).expect("dunder global is portable");
        // The member-name view the boot payload carries.
        let decls = vec![tools_with(None)];
        validate_bindings(&decls).expect("member names are not validated");
        assert_eq!(decls[0].names, vec!["__proto__", "constructor"]);
    }

    #[test]
    fn duplicates_fail_in_both_passes() {
        let dup = [namespace("tools"), namespace("tools")];
        assert_eq!(
            validate_bindings(&dup),
            Err(BindingError::DuplicateGlobal("\"tools\"".to_owned()))
        );
        let class = ErrorClassDecl {
            name: "sibling".to_owned(),
            member_name_property: "toolName".to_owned(),
        };
        let collision = [namespace("sibling"), tools_with(Some(class))];
        assert_eq!(
            validate_bindings(&collision),
            Err(BindingError::DuplicateInjectedGlobal(
                "\"sibling\"".to_owned()
            ))
        );
        let sibling = ErrorClassDecl {
            name: "ToolCallError".to_owned(),
            member_name_property: "toolName".to_owned(),
        };
        let twin = [
            tools_with(Some(sibling.clone())),
            NamespaceDecl {
                global: "extra".to_owned(),
                names: Vec::new(),
                error_class: Some(sibling),
            },
        ];
        assert_eq!(
            validate_bindings(&twin),
            Err(BindingError::DuplicateInjectedGlobal(
                "\"ToolCallError\"".to_owned()
            ))
        );
    }

    #[test]
    fn dunder_error_member_rejected() {
        for member in [
            "name",
            "message",
            "stack",
            "args",
            "with_traceback",
            "add_note",
        ] {
            let class = ErrorClassDecl {
                name: "ToolCallError".to_owned(),
                member_name_property: member.to_owned(),
            };
            assert_eq!(
                validate_bindings(&[tools_with(Some(class))]),
                Err(BindingError::NotUsableErrorMember(format!("\"{member}\""))),
                "{member}"
            );
        }
        for member in ["__x__", "__proto__"] {
            let class = ErrorClassDecl {
                name: "ToolCallError".to_owned(),
                member_name_property: member.to_owned(),
            };
            assert!(
                matches!(
                    validate_bindings(&[tools_with(Some(class))]),
                    Err(BindingError::NotUsableErrorMember(_))
                ),
                "{member}"
            );
        }
        // A same-spelling name on the global side is not an error member.
        validate_bindings(&[namespace("name")]).expect("global side is not an error member");
        // Empty member is refused.
        let empty = ErrorClassDecl {
            name: "ToolCallError".to_owned(),
            member_name_property: String::new(),
        };
        assert!(matches!(
            validate_bindings(&[tools_with(Some(empty))]),
            Err(BindingError::NotUsableErrorMember(_))
        ));
    }
}
