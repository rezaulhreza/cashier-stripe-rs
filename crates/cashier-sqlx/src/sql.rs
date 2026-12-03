//! Identifier checks and the SQL text of the two customer queries.

use std::sync::Arc;

use cashier::store::StoreError;

use crate::Settings;

const MAX_IDENTIFIER_LENGTH: usize = 64;

/// Accepts `^[A-Za-z_][A-Za-z0-9_]{0,63}$`.
pub(crate) fn validate_identifier(name: &str) -> Result<(), StoreError> {
    let mut chars = name.chars();
    let valid_start = chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_');
    let valid_rest = chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
    if valid_start && valid_rest && name.len() <= MAX_IDENTIFIER_LENGTH {
        Ok(())
    } else {
        Err(StoreError::InvalidIdentifier(name.to_owned()))
    }
}

/// How one database writes the SQL of the store.
pub(crate) struct Dialect {
    /// The character that quotes an identifier.
    pub quote: char,
    /// Whether placeholders are numbered (`$1`) or anonymous (`?`).
    pub numbered_placeholders: bool,
    /// The type name that `CAST` uses to read a key column as text.
    pub text_type: &'static str,
}

/// The SQL text of the store, built once when the store is built.
///
/// The text holds only names that `validate_identifier` accepted, so the
/// queries can be passed to sqlx as `AssertSqlSafe`. Values are always bound.
#[derive(Debug, Clone)]
pub(crate) struct Queries {
    pub find_by_stripe_id: Arc<str>,
    pub set_stripe_id: Arc<str>,
    pub billable_exists: Arc<str>,
}

impl Dialect {
    /// Builds the queries for the validated names in `settings`.
    ///
    /// The key is read as text, so one decoding path serves integer, UUID and
    /// string billable keys, and an unsigned MySQL key needs no special case.
    pub fn queries(&self, settings: &Settings) -> Queries {
        let table = self.quoted(&settings.table);
        let key = self.quoted(&settings.key);
        let text_type = self.text_type;
        let first = self.placeholder(1);
        let second = self.placeholder(2);
        Queries {
            find_by_stripe_id: format!(
                "select cast({key} as {text_type}), stripe_id, pm_type, pm_last_four, \
                 trial_ends_at from {table} where stripe_id = {first}"
            )
            .into(),
            set_stripe_id: format!("update {table} set stripe_id = {first} where {key} = {second}")
                .into(),
            billable_exists: format!("select 1 from {table} where {key} = {first}").into(),
        }
    }

    fn quoted(&self, identifier: &str) -> String {
        // `validate_identifier` has already rejected every character that
        // could end the quotes, so the name needs no escaping.
        format!("{0}{identifier}{0}", self.quote)
    }

    fn placeholder(&self, position: usize) -> String {
        if self.numbered_placeholders {
            format!("${position}")
        } else {
            "?".to_owned()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::KeyType;

    fn settings() -> Settings {
        Settings {
            table: "users".to_owned(),
            key: "id".to_owned(),
            key_type: KeyType::Int,
        }
    }

    #[test]
    fn numbered_dialect_quotes_names_and_numbers_placeholders() {
        let dialect = Dialect {
            quote: '"',
            numbered_placeholders: true,
            text_type: "text",
        };

        let queries = dialect.queries(&settings());

        assert_eq!(
            &*queries.set_stripe_id,
            r#"update "users" set stripe_id = $1 where "id" = $2"#
        );
        assert_eq!(
            &*queries.billable_exists,
            r#"select 1 from "users" where "id" = $1"#
        );
        assert!(
            queries
                .find_by_stripe_id
                .starts_with(r#"select cast("id" as text)"#)
        );
        assert!(
            queries
                .find_by_stripe_id
                .ends_with(r#"from "users" where stripe_id = $1"#)
        );
    }

    #[test]
    fn anonymous_dialect_uses_its_own_quote_and_text_type() {
        let dialect = Dialect {
            quote: '`',
            numbered_placeholders: false,
            text_type: "char",
        };

        let queries = dialect.queries(&settings());

        assert_eq!(
            &*queries.set_stripe_id,
            "update `users` set stripe_id = ? where `id` = ?"
        );
        assert!(
            queries
                .find_by_stripe_id
                .starts_with("select cast(`id` as char)")
        );
    }

    #[test]
    fn identifiers_of_the_allowed_shape_pass() {
        for name in ["users", "_x", "A1_b2", &"a".repeat(64)] {
            assert!(validate_identifier(name).is_ok(), "{name}");
        }
    }

    #[test]
    fn identifiers_outside_the_allowed_shape_fail() {
        for name in ["", "1a", "a-b", "a b", "a;", "a\"", "é", &"a".repeat(65)] {
            assert!(
                matches!(validate_identifier(name), Err(StoreError::InvalidIdentifier(n)) if n == name),
                "{name}"
            );
        }
    }
}
