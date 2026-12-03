//! Identifier checks, bound values and the SQL text of the store.
//!
//! Every statement is built from fixed text and from names that
//! `validate_identifier` accepted. Values are always bound, so the text can be
//! passed to sqlx as `AssertSqlSafe`.

use cashier::store::{StoreError, SubscriptionQuery, SubscriptionScope};
use sqlx::types::Uuid;
use sqlx::types::chrono::NaiveDateTime;
use stripe_status::{INCOMPLETE, INCOMPLETE_EXPIRED, PAST_DUE, UNPAID};

use crate::Settings;

const MAX_IDENTIFIER_LENGTH: usize = 64;

/// The Stripe subscription statuses that the scopes compare against.
mod stripe_status {
    pub const INCOMPLETE: &str = "incomplete";
    pub const INCOMPLETE_EXPIRED: &str = "incomplete_expired";
    pub const PAST_DUE: &str = "past_due";
    pub const UNPAID: &str = "unpaid";
}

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

/// A value bound to a placeholder.
#[derive(Debug, Clone)]
pub(crate) enum Value {
    Int(i64),
    OptInt(Option<i64>),
    Text(String),
    OptText(Option<String>),
    OptTime(Option<NaiveDateTime>),
    Uuid(Uuid),
}

/// How one database writes the SQL of the store.
pub(crate) struct Dialect {
    /// The character that quotes an identifier.
    pub quote: char,
    /// Whether placeholders are numbered (`$1`) or anonymous (`?`).
    pub numbered_placeholders: bool,
    /// The type name that `CAST` uses to read a key column as text.
    pub text_type: &'static str,
    /// The type name that `CAST` uses to read an integer column as a signed
    /// 64-bit integer, or `None` when the column already decodes as one.
    pub int_type: Option<&'static str>,
    /// The type name that `CAST` uses to read a timestamp column as a
    /// timestamp without time zone, or `None` when it already decodes as one.
    pub time_type: Option<&'static str>,
    /// Whether a UUID billable key is bound as its hyphenated text.
    pub uuid_as_text: bool,
}

impl Dialect {
    pub fn quoted(&self, identifier: &str) -> String {
        // `validate_identifier` has already rejected every character that
        // could end the quotes, so the name needs no escaping.
        format!("{0}{identifier}{0}", self.quote)
    }

    /// An integer column, read as a signed 64-bit integer.
    fn int(&self, column: &str) -> String {
        match self.int_type {
            Some(int_type) => format!("cast({column} as {int_type})"),
            None => column.to_owned(),
        }
    }

    /// A timestamp column, read as a timestamp without time zone.
    fn time(&self, column: &str) -> String {
        match self.time_type {
            Some(time_type) => format!("cast({column} as {time_type})"),
            None => column.to_owned(),
        }
    }

    /// A key column, read as text.
    fn key(&self, column: &str) -> String {
        format!("cast({column} as {})", self.text_type)
    }

    /// Prepares a value for binding: a UUID becomes text where the database
    /// stores UUID keys as text.
    pub fn value(&self, value: Value) -> Value {
        match value {
            Value::Uuid(id) if self.uuid_as_text => Value::Text(id.to_string()),
            other => other,
        }
    }

    pub fn statement(&self) -> Statement<'_> {
        Statement {
            dialect: self,
            sql: String::new(),
            values: Vec::new(),
        }
    }

    /// Builds the fixed statements for the validated names in `settings`.
    #[allow(
        clippy::too_many_lines,
        reason = "one statement per field of `Queries`, in the order of the struct"
    )]
    pub fn queries(&self, settings: &Settings) -> Queries {
        let users = self.quoted(&settings.table);
        let key = self.quoted(&settings.key);
        let foreign_key = self.quoted(&settings.foreign_key);
        let subscriptions = self.quoted("subscriptions");
        let items = self.quoted("subscription_items");
        let kind = self.quoted("type");
        let mut p = Placeholders::new(self.numbered_placeholders);

        let billable_columns = format!(
            "{}, stripe_id, pm_type, pm_last_four, {}",
            self.key(&key),
            self.time("trial_ends_at")
        );
        let subscription_columns = format!(
            "{}, {}, {kind}, stripe_id, stripe_status, stripe_price, {}, {}, {}, {}, {}",
            self.int("id"),
            self.key(&foreign_key),
            self.int("quantity"),
            self.time("trial_ends_at"),
            self.time("ends_at"),
            self.time("created_at"),
            self.time("updated_at"),
        );
        let item_columns = format!(
            "{}, {}, stripe_id, stripe_product, stripe_price, meter_id, {}, meter_event_name, {}, {}",
            self.int("id"),
            self.int("subscription_id"),
            self.int("quantity"),
            self.time("created_at"),
            self.time("updated_at"),
        );

        Queries {
            find_by_stripe_id: format!(
                "select {billable_columns} from {users} where stripe_id = {}",
                p.first()
            ),
            find_billable: format!(
                "select {billable_columns} from {users} where {key} = {}",
                p.first()
            ),
            set_stripe_id: format!(
                "update {users} set stripe_id = {} where {key} = {}",
                p.first(),
                p.next()
            ),
            set_payment_method: format!(
                "update {users} set pm_type = {}, pm_last_four = {} where {key} = {}",
                p.first(),
                p.next(),
                p.next()
            ),
            set_trial_ends_at: format!(
                "update {users} set trial_ends_at = {} where {key} = {}",
                p.first(),
                p.next()
            ),
            billable_exists: format!("select count(*) from {users} where {key} = {}", p.first()),
            subscription_select: format!("select {subscription_columns} from {subscriptions}"),
            insert_subscription: format!(
                "insert into {subscriptions} ({foreign_key}, {kind}, stripe_id, stripe_status, \
                 stripe_price, quantity, trial_ends_at, ends_at, created_at, updated_at) \
                 values ({})",
                p.list(10)
            ),
            update_subscription: format!(
                "update {subscriptions} set {foreign_key} = {}, {kind} = {}, stripe_id = {}, \
                 stripe_status = {}, stripe_price = {}, quantity = {}, trial_ends_at = {}, \
                 ends_at = {}, created_at = {}, updated_at = {} where id = {}",
                p.first(),
                p.next(),
                p.next(),
                p.next(),
                p.next(),
                p.next(),
                p.next(),
                p.next(),
                p.next(),
                p.next(),
                p.next()
            ),
            delete_subscription: format!("delete from {subscriptions} where id = {}", p.first()),
            subscription_exists: format!(
                "select count(*) from {subscriptions} where id = {}",
                p.first()
            ),
            item_select: format!("select {item_columns} from {items}"),
            insert_item: format!(
                "insert into {items} (subscription_id, stripe_id, stripe_product, stripe_price, \
                 meter_id, quantity, meter_event_name, created_at, updated_at) values ({})",
                p.list(9)
            ),
            find_item: format!(
                "select {item_columns} from {items} where subscription_id = {} and stripe_id = {}",
                p.first(),
                p.next()
            ),
            update_item: format!(
                "update {items} set subscription_id = {}, stripe_id = {}, stripe_product = {}, \
                 stripe_price = {}, meter_id = {}, quantity = {}, meter_event_name = {}, \
                 created_at = {}, updated_at = {} where id = {}",
                p.first(),
                p.next(),
                p.next(),
                p.next(),
                p.next(),
                p.next(),
                p.next(),
                p.next(),
                p.next(),
                p.next()
            ),
            item_exists: format!("select count(*) from {items} where id = {}", p.first()),
            foreign_key,
            kind,
            items,
        }
    }
}

/// The fixed statements of the store, built once when the store is built.
#[derive(Debug, Clone)]
pub(crate) struct Queries {
    pub find_by_stripe_id: String,
    pub find_billable: String,
    pub set_stripe_id: String,
    pub set_payment_method: String,
    pub set_trial_ends_at: String,
    pub billable_exists: String,
    /// `select .. from subscriptions`, without a `where` clause.
    pub subscription_select: String,
    pub insert_subscription: String,
    pub update_subscription: String,
    pub delete_subscription: String,
    pub subscription_exists: String,
    /// `select .. from subscription_items`, without a `where` clause.
    pub item_select: String,
    pub insert_item: String,
    pub find_item: String,
    pub update_item: String,
    pub item_exists: String,
    /// The quoted foreign key column of `subscriptions`.
    foreign_key: String,
    /// The quoted `type` column of `subscriptions`.
    kind: String,
    /// The quoted `subscription_items` table.
    items: String,
}

impl Queries {
    /// The statement that selects the subscriptions matching `query`, newest
    /// first. `billable_key` and `now` are already in their bound form.
    pub fn subscriptions(
        &self,
        dialect: &Dialect,
        query: &SubscriptionQuery,
        billable_key: Option<Value>,
        now: NaiveDateTime,
    ) -> (String, Vec<Value>) {
        let mut statement = dialect.statement();
        statement.push(&self.subscription_select);
        statement.push(" where 1 = 1");
        if let Some(key) = billable_key {
            statement.push(&format!(" and {} = ", self.foreign_key));
            statement.bind(key);
        }
        if let Some(type_) = &query.type_ {
            statement.push(&format!(" and {} = ", self.kind));
            statement.bind(Value::Text(type_.clone()));
        }
        if let Some(stripe_id) = &query.stripe_id {
            statement.push(" and stripe_id = ");
            statement.bind(Value::Text(stripe_id.clone()));
        }
        for scope in &query.scopes {
            statement.push(" and ");
            scope_condition(&mut statement, *scope, query, now);
        }
        statement.push(" order by created_at is null, created_at desc, id desc");
        statement.finish()
    }

    /// The statement that selects the items of the given subscriptions, in
    /// the order they were created.
    pub fn items_of(&self, dialect: &Dialect, subscription_ids: &[i64]) -> (String, Vec<Value>) {
        let mut statement = dialect.statement();
        statement.push(&self.item_select);
        statement.push(" where subscription_id in (");
        statement.bind_list(subscription_ids.iter().map(|id| Value::Int(*id)));
        statement.push(") order by id");
        statement.finish()
    }

    /// The statement that deletes the items of a subscription whose Stripe ID
    /// is not in `keep`.
    pub fn delete_items(
        &self,
        dialect: &Dialect,
        subscription_id: i64,
        keep: &[&str],
    ) -> (String, Vec<Value>) {
        let mut statement = dialect.statement();
        statement.push(&format!(
            "delete from {} where subscription_id = ",
            self.items
        ));
        statement.bind(Value::Int(subscription_id));
        if !keep.is_empty() {
            statement.push(" and stripe_id not in (");
            statement.bind_list(keep.iter().map(|id| Value::Text((*id).to_owned())));
            statement.push(")");
        }
        statement.finish()
    }
}

/// Writes the condition of one scope. Each condition selects the same
/// subscriptions as the predicate of the same name on the subscription model.
fn scope_condition(
    statement: &mut Statement<'_>,
    scope: SubscriptionScope,
    query: &SubscriptionQuery,
    now: NaiveDateTime,
) {
    let now = || Value::OptTime(Some(now));
    match scope {
        SubscriptionScope::Active => {
            statement.push("(ends_at is null or ends_at > ");
            statement.bind(now());
            statement.push(") and stripe_status not in (");
            let mut excluded = vec![INCOMPLETE_EXPIRED, UNPAID];
            if query.deactivate_past_due {
                excluded.push(PAST_DUE);
            }
            if query.deactivate_incomplete {
                excluded.push(INCOMPLETE);
            }
            statement.bind_list(excluded.into_iter().map(|s| Value::Text(s.to_owned())));
            statement.push(")");
        }
        SubscriptionScope::Incomplete => {
            statement.push("stripe_status = ");
            statement.bind(Value::Text(INCOMPLETE.to_owned()));
        }
        SubscriptionScope::PastDue => {
            statement.push("stripe_status = ");
            statement.bind(Value::Text(PAST_DUE.to_owned()));
        }
        SubscriptionScope::Recurring => {
            statement.push("(trial_ends_at is null or trial_ends_at <= ");
            statement.bind(now());
            statement.push(") and ends_at is null");
        }
        SubscriptionScope::Canceled => statement.push("ends_at is not null"),
        SubscriptionScope::NotCanceled => statement.push("ends_at is null"),
        SubscriptionScope::Ended => {
            statement.push("ends_at is not null and ends_at <= ");
            statement.bind(now());
        }
        SubscriptionScope::OnTrial => {
            statement.push("trial_ends_at is not null and trial_ends_at > ");
            statement.bind(now());
        }
        SubscriptionScope::ExpiredTrial => {
            statement.push("trial_ends_at is not null and trial_ends_at < ");
            statement.bind(now());
        }
        SubscriptionScope::NotOnTrial => {
            statement.push("(trial_ends_at is null or trial_ends_at <= ");
            statement.bind(now());
            statement.push(")");
        }
        SubscriptionScope::OnGracePeriod => {
            statement.push("ends_at is not null and ends_at > ");
            statement.bind(now());
        }
        SubscriptionScope::NotOnGracePeriod => {
            statement.push("(ends_at is null or ends_at <= ");
            statement.bind(now());
            statement.push(")");
        }
        // A scope this store does not know selects nothing, so a query never
        // returns more than it asked for.
        _ => statement.push("1 = 0"),
    }
}

/// A statement under construction: SQL text and the values of its
/// placeholders, in order.
pub(crate) struct Statement<'a> {
    dialect: &'a Dialect,
    sql: String,
    values: Vec<Value>,
}

impl Statement<'_> {
    fn push(&mut self, text: &str) {
        self.sql.push_str(text);
    }

    fn bind(&mut self, value: Value) {
        self.values.push(self.dialect.value(value));
        if self.dialect.numbered_placeholders {
            self.sql.push('$');
            self.sql.push_str(&self.values.len().to_string());
        } else {
            self.sql.push('?');
        }
    }

    fn bind_list(&mut self, values: impl IntoIterator<Item = Value>) {
        for (index, value) in values.into_iter().enumerate() {
            if index > 0 {
                self.sql.push_str(", ");
            }
            self.bind(value);
        }
    }

    fn finish(self) -> (String, Vec<Value>) {
        (self.sql, self.values)
    }
}

/// Numbers the placeholders of a fixed statement.
struct Placeholders {
    numbered: bool,
    position: usize,
}

impl Placeholders {
    fn new(numbered: bool) -> Self {
        Self {
            numbered,
            position: 0,
        }
    }

    fn first(&mut self) -> String {
        self.position = 0;
        self.next()
    }

    fn next(&mut self) -> String {
        self.position += 1;
        if self.numbered {
            format!("${}", self.position)
        } else {
            "?".to_owned()
        }
    }

    fn list(&mut self, count: usize) -> String {
        self.position = 0;
        (0..count)
            .map(|_| self.next())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::KeyType;
    use chrono_tz::Tz;

    fn settings() -> Settings {
        Settings {
            table: "users".to_owned(),
            key: "id".to_owned(),
            key_type: KeyType::Int,
            foreign_key: "user_id".to_owned(),
            timezone: Tz::UTC,
        }
    }

    const NUMBERED: Dialect = Dialect {
        quote: '"',
        numbered_placeholders: true,
        text_type: "text",
        int_type: Some("bigint"),
        time_type: None,
        uuid_as_text: false,
    };

    const ANONYMOUS: Dialect = Dialect {
        quote: '`',
        numbered_placeholders: false,
        text_type: "char",
        int_type: Some("signed"),
        time_type: Some("datetime"),
        uuid_as_text: true,
    };

    #[test]
    fn numbered_dialect_quotes_names_and_numbers_placeholders() {
        let queries = NUMBERED.queries(&settings());

        assert_eq!(
            queries.set_stripe_id,
            r#"update "users" set stripe_id = $1 where "id" = $2"#
        );
        assert_eq!(
            queries.billable_exists,
            r#"select count(*) from "users" where "id" = $1"#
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
        assert!(queries.update_subscription.ends_with("where id = $11"));
    }

    #[test]
    fn anonymous_dialect_uses_its_own_quote_and_casts() {
        let queries = ANONYMOUS.queries(&settings());

        assert_eq!(
            queries.set_stripe_id,
            "update `users` set stripe_id = ? where `id` = ?"
        );
        assert!(
            queries
                .find_by_stripe_id
                .starts_with("select cast(`id` as char)")
        );
        assert!(
            queries
                .find_by_stripe_id
                .contains("cast(trial_ends_at as datetime)")
        );
        assert!(
            queries
                .subscription_select
                .starts_with("select cast(id as signed), cast(`user_id` as char), `type`")
        );
    }

    #[test]
    fn subscription_query_numbers_every_bound_value() {
        let queries = NUMBERED.queries(&settings());
        let query = SubscriptionQuery::new()
            .type_("default")
            .scope(SubscriptionScope::Active)
            .scope(SubscriptionScope::OnTrial);
        let now = NaiveDateTime::default();

        let (sql, values) = queries.subscriptions(&NUMBERED, &query, Some(Value::Int(1)), now);

        assert!(sql.contains(r#""user_id" = $1 and "type" = $2"#), "{sql}");
        assert!(sql.contains("ends_at > $3) and stripe_status not in ($4, $5, $6, $7)"));
        assert!(sql.contains("trial_ends_at > $8"));
        assert!(sql.ends_with("order by created_at is null, created_at desc, id desc"));
        assert_eq!(values.len(), 8);
    }

    #[test]
    fn active_scope_keeps_statuses_that_are_not_deactivated() {
        let queries = ANONYMOUS.queries(&settings());
        let query = SubscriptionQuery::new()
            .scope(SubscriptionScope::Active)
            .deactivate_past_due(false)
            .deactivate_incomplete(false);

        let (sql, values) =
            queries.subscriptions(&ANONYMOUS, &query, None, NaiveDateTime::default());

        assert!(sql.contains("stripe_status not in (?, ?)"), "{sql}");
        assert_eq!(values.len(), 3);
    }

    #[test]
    fn delete_items_lists_the_kept_ids() {
        let queries = NUMBERED.queries(&settings());

        let (all, _) = queries.delete_items(&NUMBERED, 4, &[]);
        let (some, values) = queries.delete_items(&NUMBERED, 4, &["si_1", "si_2"]);

        assert_eq!(
            all,
            r#"delete from "subscription_items" where subscription_id = $1"#
        );
        assert!(some.ends_with("and stripe_id not in ($2, $3)"));
        assert_eq!(values.len(), 3);
    }

    #[test]
    fn uuid_values_become_text_where_the_dialect_says_so() {
        let id = Uuid::nil();

        assert!(matches!(NUMBERED.value(Value::Uuid(id)), Value::Uuid(_)));
        assert!(matches!(ANONYMOUS.value(Value::Uuid(id)), Value::Text(t) if t == id.to_string()));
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
