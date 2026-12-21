// PostgreSQL driver for the database explorer.
//
// `postgres` is the blocking client (the same shape as rusqlite here), so every
// call runs inside the command's `spawn_blocking`. TLS uses the platform
// verifier: SChannel on Windows, Security.framework on macOS, OpenSSL elsewhere.
use std::time::{Duration, Instant};

use ::postgres as pg;
use fallible_iterator::FallibleIterator;
use native_tls::TlsConnector;
use postgres_native_tls::MakeTlsConnector;
use serde_json::Value;

use super::{
    DatabaseColumn, DatabaseForeignKey, DatabaseQueryResult, DatabaseSchema, DatabaseTable,
};

pub(super) struct PgParams<'a> {
    pub host: &'a str,
    pub port: u16,
    pub database: &'a str,
    pub user: &'a str,
    pub password: Option<&'a str>,
    pub ssl_mode: &'a str,
    pub ssl_insecure: bool,
    pub read_only: bool,
}

pub(super) fn connect(params: PgParams<'_>) -> Result<pg::Client, String> {
    let mut config = pg::Config::new();
    config
        .host(params.host)
        .port(params.port)
        .user(params.user)
        .dbname(params.database)
        .application_name("haru")
        .connect_timeout(Duration::from_secs(10));
    if let Some(password) = params.password {
        config.password(password);
    }
    config.ssl_mode(match params.ssl_mode {
        "disable" => pg::config::SslMode::Disable,
        "require" => pg::config::SslMode::Require,
        _ => pg::config::SslMode::Prefer,
    });

    let tls = {
        let mut builder = TlsConnector::builder();
        if params.ssl_insecure {
            // Explicit, opt-in escape hatch for self-signed development
            // servers. The UI labels it; verification is on by default.
            builder.danger_accept_invalid_certs(true);
        }
        builder
            .build()
            .map_err(|e| format!("Could not initialise TLS: {e}"))?
    };
    let mut client = config
        .connect(MakeTlsConnector::new(tls))
        .map_err(|e| {
            let message = friendly_error(e);
            let hint = if message.to_ascii_lowercase().contains("certificate") {
                " If this is a trusted server with a self-signed certificate, enable \u{201c}Allow self-signed certificate\u{201d}."
            } else {
                ""
            };
            format!(
                "Could not connect to PostgreSQL at {}:{}: {}{}",
                params.host, params.port, message, hint
            )
        })?;

    if params.read_only {
        // The database itself is the guard here: every implicit transaction is
        // read-only, so even a statement the SQL classifier mislabels cannot
        // write. `db_query` also refuses obvious DML up front.
        client
            .batch_execute("SET default_transaction_read_only = on")
            .map_err(friendly_error)?;
    }
    Ok(client)
}

pub(super) fn friendly_error(error: pg::Error) -> String {
    if let Some(db) = error.as_db_error() {
        return match db.code().code() {
            "25006" => {
                "This connection is read-only. Enable writes in the database header and reconnect."
                    .to_string()
            }
            "28P01" => "PostgreSQL rejected the password for this user.".to_string(),
            "3D000" => "That PostgreSQL database does not exist.".to_string(),
            code => format!("{} (SQLSTATE {})", db.message(), code),
        };
    }
    if error.is_closed() {
        return "The PostgreSQL connection closed. Reopen the database to reconnect.".to_string();
    }
    error.to_string()
}

fn column_dto(column: &pg::Column) -> DatabaseColumn {
    DatabaseColumn {
        name: column.name().to_string(),
        decl_type: Some(column.type_().name().to_string()),
    }
}

pub(super) fn schema(
    client: &mut pg::Client,
    profile_id: &str,
    location: &str,
    read_only: bool,
) -> Result<DatabaseSchema, String> {
    let objects = client
        .query(
            // `::text` matters: information_schema columns are domains, and
            // postgres-types does not accept a domain as a Rust String.
            "SELECT table_schema::text, table_name::text, table_type::text \
             FROM information_schema.tables \
             WHERE table_schema NOT IN ('pg_catalog', 'information_schema') \
               AND table_schema NOT LIKE 'pg_temp%' \
               AND table_schema NOT LIKE 'pg_toast%' \
             ORDER BY 1, 2",
            &[],
        )
        .map_err(friendly_error)?;

    let mut tables: Vec<DatabaseTable> = Vec::with_capacity(objects.len());
    let mut index: std::collections::HashMap<(String, String), usize> =
        std::collections::HashMap::new();
    for row in objects {
        let schema: String = row.get(0);
        let name: String = row.get(1);
        let table_type: String = row.get(2);
        let display_schema = Some(schema.clone());
        index.insert((schema, name.clone()), tables.len());
        tables.push(DatabaseTable {
            name,
            schema: display_schema,
            kind: if table_type == "VIEW" {
                "view".to_string()
            } else {
                "table".to_string()
            },
            columns: Vec::new(),
            indexes: Vec::new(),
            foreign_keys: Vec::new(),
        });
    }

    let column_rows = client
        .query(
            "SELECT table_schema::text, table_name::text, column_name::text, data_type::text \
             FROM information_schema.columns \
             WHERE table_schema NOT IN ('pg_catalog', 'information_schema') \
               AND table_schema NOT LIKE 'pg_temp%' \
               AND table_schema NOT LIKE 'pg_toast%' \
             ORDER BY 1, 2, ordinal_position",
            &[],
        )
        .map_err(friendly_error)?;
    for row in column_rows {
        let key = (row.get::<_, String>(0), row.get::<_, String>(1));
        if let Some(&at) = index.get(&key) {
            tables[at].columns.push(DatabaseColumn {
                name: row.get(2),
                decl_type: row.get(3),
            });
        }
    }

    let index_rows = client
        .query(
            "SELECT schemaname::text, tablename::text, indexname::text FROM pg_indexes \
             WHERE schemaname NOT IN ('pg_catalog', 'information_schema') \
               AND schemaname NOT LIKE 'pg_temp%' \
               AND schemaname NOT LIKE 'pg_toast%' \
             ORDER BY 1, 2, 3",
            &[],
        )
        .map_err(friendly_error)?;
    for row in index_rows {
        let key = (row.get::<_, String>(0), row.get::<_, String>(1));
        if let Some(&at) = index.get(&key) {
            tables[at].indexes.push(row.get(2));
        }
    }

    let fk_rows = client
        .query(
            // pg_constraint keeps the two column arrays in the same order, so
            // composite foreign keys pair up correctly. information_schema's
            // constraint_column_usage has no ordinal and produces n² rows.
            "SELECT n.nspname::text, c.relname::text, a.attname::text, \
                    fn.nspname::text, fc.relname::text, fa.attname::text \
             FROM pg_constraint con \
             JOIN pg_class c ON c.oid = con.conrelid \
             JOIN pg_namespace n ON n.oid = c.relnamespace \
             JOIN pg_class fc ON fc.oid = con.confrelid \
             JOIN pg_namespace fn ON fn.oid = fc.relnamespace \
             JOIN LATERAL unnest(con.conkey, con.confkey) \
               WITH ORDINALITY AS k(attnum, fattnum, ord) ON true \
             JOIN pg_attribute a \
               ON a.attrelid = con.conrelid AND a.attnum = k.attnum \
             JOIN pg_attribute fa \
               ON fa.attrelid = con.confrelid AND fa.attnum = k.fattnum \
             WHERE con.contype = 'f' \
               AND n.nspname NOT IN ('pg_catalog', 'information_schema') \
               AND n.nspname NOT LIKE 'pg_temp%' \
               AND n.nspname NOT LIKE 'pg_toast%' \
             ORDER BY 1, 2, k.ord",
            &[],
        )
        .map_err(friendly_error)?;
    for row in fk_rows {
        let schema: String = row.get(0);
        let table: String = row.get(1);
        let from: String = row.get(2);
        let foreign_schema: String = row.get(3);
        let foreign_table: String = row.get(4);
        let to: String = row.get(5);
        if let Some(&at) = index.get(&(schema.clone(), table)) {
            let target = if foreign_schema == schema || foreign_schema == "public" {
                foreign_table
            } else {
                format!("{foreign_schema}.{foreign_table}")
            };
            tables[at].foreign_keys.push(DatabaseForeignKey {
                table: target,
                from,
                to,
            });
        }
    }

    Ok(DatabaseSchema {
        profile_id: profile_id.to_string(),
        kind: "postgres".to_string(),
        location: location.to_string(),
        read_only,
        tables,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Rows,
    Command,
}

fn first_keyword(sql: &str) -> String {
    let mut rest = sql.trim_start();
    loop {
        if rest.starts_with("--") {
            rest = rest.find('\n').map(|at| &rest[at + 1..]).unwrap_or("");
        } else if rest.starts_with("/*") {
            rest = rest.find("*/").map(|at| &rest[at + 2..]).unwrap_or("");
        } else {
            break;
        }
        rest = rest.trim_start();
    }
    rest.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .next()
        .unwrap_or("")
        .to_ascii_uppercase()
}

/// A word scan that ignores quoted strings and identifiers. Dollar-quoted
/// bodies are not parsed; `INSERT ... RETURNING` is the case that matters.
fn has_returning(sql: &str) -> bool {
    let mut chars = sql.chars().peekable();
    let mut quote: Option<char> = None;
    let mut word = String::new();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) => {
                if c == q {
                    if chars.peek() == Some(&q) {
                        chars.next();
                    } else {
                        quote = None;
                    }
                } else if c == '\\' && q == '\'' {
                    chars.next();
                }
            }
            None => {
                if c == '\'' || c == '"' {
                    quote = Some(c);
                    word.clear();
                } else if c.is_ascii_alphanumeric() || c == '_' {
                    word.push(c.to_ascii_uppercase());
                } else {
                    if word == "RETURNING" {
                        return true;
                    }
                    word.clear();
                }
            }
        }
    }
    word == "RETURNING"
}

fn classify(sql: &str) -> Kind {
    match first_keyword(sql).as_str() {
        "SELECT" | "WITH" | "SHOW" | "EXPLAIN" | "VALUES" | "TABLE" | "FETCH" | "DESCRIBE" => {
            Kind::Rows
        }
        "INSERT" | "UPDATE" | "DELETE" | "MERGE" => {
            if has_returning(sql) {
                Kind::Rows
            } else {
                Kind::Command
            }
        }
        _ => Kind::Command,
    }
}

fn supported_type(ty: &pg::types::Type) -> bool {
    use pg::types::Type;
    matches!(
        *ty,
        Type::BOOL
            | Type::INT2
            | Type::INT4
            | Type::INT8
            | Type::OID
            | Type::FLOAT4
            | Type::FLOAT8
            | Type::TEXT
            | Type::VARCHAR
            | Type::BPCHAR
            | Type::NAME
            | Type::UNKNOWN
            | Type::JSON
            | Type::JSONB
            | Type::BYTEA
            | Type::DATE
            | Type::TIME
            | Type::TIMESTAMP
            | Type::TIMESTAMPTZ
    )
}

fn cell<'a, T: pg::types::FromSql<'a>>(row: &'a pg::Row, index: usize) -> Option<T> {
    row.try_get::<_, Option<T>>(index).ok().flatten()
}

fn int(value: i64) -> Value {
    Value::Number(value.into())
}

fn float(value: f64) -> Value {
    serde_json::Number::from_f64(value)
        .map(Value::Number)
        .unwrap_or(Value::Null)
}

/// Typed conversion for the common column types. Anything else takes the text
/// path below, so there is no lossy placeholder for uuid / numeric / enums.
fn typed_cell(row: &pg::Row, column: usize) -> Value {
    use pg::types::Type;
    let ty = row.columns()[column].type_();
    match *ty {
        Type::BOOL => cell::<bool>(row, column)
            .map(Value::Bool)
            .unwrap_or(Value::Null),
        Type::INT2 => cell::<i16>(row, column)
            .map(|v| int(v.into()))
            .unwrap_or(Value::Null),
        Type::INT4 => cell::<i32>(row, column)
            .map(|v| int(v.into()))
            .unwrap_or(Value::Null),
        Type::INT8 => cell::<i64>(row, column).map(int).unwrap_or(Value::Null),
        Type::OID => cell::<u32>(row, column)
            .map(|v| int(v.into()))
            .unwrap_or(Value::Null),
        Type::FLOAT4 => cell::<f32>(row, column)
            .map(|v| float(v as f64))
            .unwrap_or(Value::Null),
        Type::FLOAT8 => cell::<f64>(row, column).map(float).unwrap_or(Value::Null),
        Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::NAME | Type::UNKNOWN => {
            cell::<String>(row, column)
                .map(Value::String)
                .unwrap_or(Value::Null)
        }
        Type::JSON | Type::JSONB => cell::<Value>(row, column).unwrap_or(Value::Null),
        Type::BYTEA => cell::<Vec<u8>>(row, column)
            .map(|v| Value::String(format!("<{} bytes>", v.len())))
            .unwrap_or(Value::Null),
        Type::DATE => cell::<chrono::NaiveDate>(row, column)
            .map(|v| Value::String(v.to_string()))
            .unwrap_or(Value::Null),
        Type::TIME => cell::<chrono::NaiveTime>(row, column)
            .map(|v| Value::String(v.to_string()))
            .unwrap_or(Value::Null),
        Type::TIMESTAMP => cell::<chrono::NaiveDateTime>(row, column)
            .map(|v| Value::String(v.to_string()))
            .unwrap_or(Value::Null),
        Type::TIMESTAMPTZ => cell::<chrono::DateTime<chrono::Utc>>(row, column)
            .map(|v| Value::String(v.to_rfc3339()))
            .unwrap_or(Value::Null),
        _ => Value::Null,
    }
}

pub(super) fn query(
    client: &mut pg::Client,
    sql: &str,
    limit: usize,
    read_only: bool,
) -> Result<DatabaseQueryResult, String> {
    let kind = classify(sql);
    if read_only && kind == Kind::Command {
        return Err(
            "This connection is read-only. Enable writes in the database header and reconnect."
                .to_string(),
        );
    }

    let started = Instant::now();
    let statement = client
        .prepare(sql)
        .map_err(|e| format!("PostgreSQL: {}", friendly_error(e)))?;

    if kind == Kind::Command {
        let rows_affected = client.execute(&statement, &[]).map_err(friendly_error)?;
        return Ok(DatabaseQueryResult {
            columns: Vec::new(),
            rows: Vec::new(),
            rows_affected,
            elapsed_ms: started.elapsed().as_millis() as u64,
            truncated: false,
        });
    }

    if statement
        .columns()
        .iter()
        .all(|c| supported_type(c.type_()))
    {
        let columns: Vec<DatabaseColumn> = statement.columns().iter().map(column_dto).collect();
        let mut rows = Vec::new();
        let mut truncated = false;
        let mut iter = client
            .query_raw(
                &statement,
                std::iter::empty::<&(dyn pg::types::ToSql + Sync)>(),
            )
            .map_err(friendly_error)?;
        while let Some(row) = iter.next().map_err(friendly_error)? {
            // Keep draining after the cap: dropping a RowStream mid-flight
            // would leave unread DataRow messages on the connection. The rows
            // are discarded, not stored, so memory stays bounded.
            if rows.len() >= limit {
                truncated = true;
                continue;
            }
            rows.push(
                (0..row.len())
                    .map(|column| typed_cell(&row, column))
                    .collect(),
            );
        }
        return Ok(DatabaseQueryResult {
            columns,
            rows,
            rows_affected: 0,
            elapsed_ms: started.elapsed().as_millis() as u64,
            truncated,
        });
    }

    // Text fallback. `simple_query` is the only API that returns arbitrary
    // types without per-type `FromSql` impls (uuid, numeric, enums, arrays).
    let messages = client.simple_query(sql).map_err(friendly_error)?;
    let mut columns: Vec<DatabaseColumn> = Vec::new();
    let mut rows = Vec::new();
    let mut rows_affected = 0;
    let mut truncated = false;
    for message in messages {
        match message {
            pg::SimpleQueryMessage::RowDescription(description) => {
                columns = description
                    .iter()
                    .map(|c| DatabaseColumn {
                        name: c.name().to_string(),
                        decl_type: None,
                    })
                    .collect();
            }
            pg::SimpleQueryMessage::Row(row) => {
                if rows.len() >= limit {
                    truncated = true;
                    continue;
                }
                let mut values = Vec::with_capacity(row.len());
                for i in 0..row.len() {
                    values.push(
                        row.get(i)
                            .map(|v| Value::String(v.to_string()))
                            .unwrap_or(Value::Null),
                    );
                }
                rows.push(values);
            }
            pg::SimpleQueryMessage::CommandComplete(count) => {
                rows_affected = count;
            }
            _ => {}
        }
    }
    Ok(DatabaseQueryResult {
        columns,
        rows,
        rows_affected,
        elapsed_ms: started.elapsed().as_millis() as u64,
        truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_reads_and_writes() {
        assert_eq!(classify("SELECT 1"), Kind::Rows);
        assert_eq!(
            classify("  with x as (select 1) select * from x"),
            Kind::Rows
        );
        assert_eq!(classify("EXPLAIN ANALYZE SELECT 1"), Kind::Rows);
        assert_eq!(classify("UPDATE users SET name = 'x'"), Kind::Command);
        assert_eq!(classify("CREATE TABLE t (id int)"), Kind::Command);
        assert_eq!(
            classify("INSERT INTO t VALUES (1) RETURNING id"),
            Kind::Rows
        );
    }

    #[test]
    fn leading_comments_do_not_hide_the_keyword() {
        assert_eq!(classify("-- explain later\nSELECT 1"), Kind::Rows);
        assert_eq!(classify("/* batch */ DELETE FROM t"), Kind::Command);
        assert_eq!(classify("/* select */ UPDATE t SET a = 1"), Kind::Command);
    }

    #[test]
    fn returning_in_a_string_literal_is_not_a_returning_clause() {
        assert!(!has_returning("UPDATE t SET note = 'returning soon'"));
        assert!(has_returning("UPDATE t SET note = 'x' RETURNING id"));
        assert!(!has_returning("SELECT \"RETURNING\" FROM t"));
    }

    #[test]
    fn comments_and_plain_select_are_safe_to_classify() {
        // Sanity check for the classifier used by the read-only guard.
        assert_eq!(first_keyword("--x\n\tSELECT 1"), "SELECT");
        assert_eq!(first_keyword("/* a */ /* b */ DELETE FROM t"), "DELETE");
        assert_eq!(first_keyword(""), "");
    }
}
