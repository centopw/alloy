//! Embedded schema migrations with checksum verification.
//!
//! The applied history lives in `schema_migrations`. A database whose recorded checksum differs
//! from the embedded file is rejected instead of silently diverging, and a database written by a
//! newer binary is rejected instead of being downgraded.

use rusqlite::Connection;
use sha2::{Digest, Sha256};

use crate::error::StoreError;
use crate::model::now_ms;

/// Highest schema version this binary knows how to produce.
pub const CURRENT_SCHEMA_VERSION: u32 = 10;

struct Migration {
    version: u32,
    name: &'static str,
    sql: &'static str,
}

impl Migration {
    fn checksum(&self) -> String {
        let digest = Sha256::digest(self.sql.as_bytes());
        format!("{digest:x}")
    }
}

/// Ordered, append-only. Add new migrations at the end; never edit a released file.
static MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "0001_init",
        sql: include_str!("../migrations/0001_init.sql"),
    },
    Migration {
        version: 2,
        name: "0002_engine",
        sql: include_str!("../migrations/0002_engine.sql"),
    },
    Migration {
        version: 3,
        name: "0003_pins",
        sql: include_str!("../migrations/0003_pins.sql"),
    },
    Migration {
        version: 4,
        name: "0004_topics",
        sql: include_str!("../migrations/0004_topics.sql"),
    },
    Migration {
        version: 5,
        name: "0005_tag_stamp",
        sql: include_str!("../migrations/0005_tag_stamp.sql"),
    },
    Migration {
        version: 6,
        name: "0006_account_history",
        sql: include_str!("../migrations/0006_account_history.sql"),
    },
    Migration {
        version: 7,
        name: "0007_media_thumbnails",
        sql: include_str!("../migrations/0007_media_thumbnails.sql"),
    },
    Migration {
        version: 8,
        name: "0008_mirror_time_index",
        sql: include_str!("../migrations/0008_mirror_time_index.sql"),
    },
    Migration {
        version: 9,
        name: "0009_participant_username",
        sql: include_str!("../migrations/0009_participant_username.sql"),
    },
    Migration {
        version: 10,
        name: "0010_stickers",
        sql: include_str!("../migrations/0010_stickers.sql"),
    },
];

/// Apply the PRAGMAs every connection needs. Call before any schema access.
pub(crate) fn configure(conn: &Connection) -> Result<(), StoreError> {
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "foreign_keys", true)?;
    conn.pragma_update(None, "busy_timeout", 5000)?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    // Bound the WAL file: without a limit it grows with the biggest write burst and is only
    // truncated at a checkpoint. A per-connection runtime pragma, no migration.
    conn.pragma_update(None, "journal_size_limit", 67_108_864i64)?;
    Ok(())
}

/// Apply the PRAGMAs every read-only pooled connection needs.
pub(crate) fn configure_reader(conn: &Connection) -> Result<(), StoreError> {
    conn.pragma_update(None, "query_only", "ON")?;
    conn.pragma_update(None, "busy_timeout", 5000)?;
    Ok(())
}

/// Bring `conn` to the newest schema version and return it.
///
/// Each pending migration runs in its own transaction, so a failure leaves earlier versions
/// applied and recorded rather than a half-built schema.
pub fn migrate(conn: &mut Connection) -> Result<u32, StoreError> {
    configure(conn)?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
             version    INTEGER PRIMARY KEY,
             name       TEXT NOT NULL,
             checksum   TEXT NOT NULL,
             applied_at INTEGER NOT NULL
         )",
    )?;

    let applied = {
        let mut stmt =
            conn.prepare("SELECT version, name, checksum FROM schema_migrations ORDER BY version")?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, u32>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };

    let db_version = applied.last().map_or(0, |(version, _, _)| *version);
    let binary_version = MIGRATIONS
        .iter()
        .map(|migration| migration.version)
        .max()
        .unwrap_or(0)
        .max(CURRENT_SCHEMA_VERSION);

    if db_version > binary_version {
        return Err(StoreError::SchemaTooNew {
            db: db_version,
            binary: binary_version,
        });
    }

    for (version, _name, checksum) in &applied {
        let Some(migration) = MIGRATIONS
            .iter()
            .find(|migration| migration.version == *version)
        else {
            return Err(StoreError::SchemaTooNew {
                db: db_version,
                binary: binary_version,
            });
        };
        if migration.checksum() != *checksum {
            return Err(StoreError::MigrationChecksumMismatch { version: *version });
        }
    }

    let mut current = db_version;
    for migration in MIGRATIONS
        .iter()
        .filter(|migration| migration.version > db_version)
    {
        let checksum = migration.checksum();
        let tx = conn.transaction()?;
        tx.execute_batch(migration.sql)?;
        tx.execute(
            "INSERT INTO schema_migrations (version, name, checksum, applied_at)
             VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![migration.version, migration.name, checksum, now_ms()],
        )?;
        tx.commit()?;
        current = migration.version;
    }

    Ok(current)
}

/// Newest applied version, 0 for a database without a history table.
pub(crate) fn current_version(conn: &Connection) -> Result<u32, StoreError> {
    let exists: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'schema_migrations')",
        [],
        |row| row.get(0),
    )?;
    if !exists {
        return Ok(0);
    }
    Ok(conn
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get::<_, Option<u32>>(0)
        })?
        .unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::{CURRENT_SCHEMA_VERSION, MIGRATIONS, migrate};
    use rusqlite::Connection;
    use sha2::Digest;

    /// Build a database that stopped at `version`, exactly as a device that has not reopened the
    /// app since that release would look: every earlier migration applied and recorded with its own
    /// checksum, nothing after it.
    fn at_version(version: u32) -> Connection {
        let conn = Connection::open_in_memory().expect("open in-memory database");
        super::configure(&conn).expect("configure");
        conn.execute_batch(
            "CREATE TABLE schema_migrations (
                 version    INTEGER PRIMARY KEY,
                 name       TEXT NOT NULL,
                 checksum   TEXT NOT NULL,
                 applied_at INTEGER NOT NULL
             )",
        )
        .expect("create the history table");
        for migration in MIGRATIONS.iter().filter(|m| m.version <= version) {
            conn.execute_batch(migration.sql).expect("apply migration");
            conn.execute(
                "INSERT INTO schema_migrations (version, name, checksum, applied_at)
                 VALUES (?1, ?2, ?3, 0)",
                rusqlite::params![migration.version, migration.name, migration.checksum()],
            )
            .expect("record migration");
        }
        conn
    }

    fn seed(conn: &Connection) {
        conn.execute_batch(
            "INSERT INTO accounts (account_id, network, state, created_at, updated_at)
             VALUES ('a1', 'telegram', 'active', 1, 1);
             INSERT INTO chats (chat_id, account_id, remote_chat_id, kind)
             VALUES ('c1', 'a1', 'r1', 'direct');
             INSERT INTO messages (message_id, chat_id, sender_remote_id, sent_at, kind, body)
             VALUES ('m1', 'c1', 'u1', 1700000000000, 'text', 'before the index');",
        )
        .expect("seed a message");
    }

    fn checksum_of(sql: &str) -> String {
        format!("{:x}", sha2::Sha256::digest(sql.as_bytes()))
    }

    #[test]
    fn stickers_upgrade_preserves_existing_rows() {
        let mut conn = at_version(9);
        seed(&conn);
        conn.execute(
            "INSERT INTO media(media_id, account_id, remote_ref) VALUES ('m', 'a1', 'ref')",
            [],
        )
        .unwrap();
        assert_eq!(migrate(&mut conn).unwrap(), 10);
        assert_eq!(migrate(&mut conn).unwrap(), 10);
        let flags: (bool,Option<String>) = conn.query_row("SELECT stickers_as_photos, catalogue_sticker_id FROM chats JOIN media USING(account_id) WHERE chat_id='c1' AND remote_ref='ref'", [], |row| Ok((row.get(0)?,row.get(1)?))).unwrap();
        assert_eq!(flags, (false, None));
        assert_eq!(
            conn.query_row(
                "SELECT body FROM messages WHERE message_id='m1' AND chat_id='c1'",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            "before the index"
        );
    }

    #[test]
    fn existing_participants_have_no_username_after_upgrade() {
        let mut conn = at_version(8);
        seed(&conn);
        conn.execute("INSERT INTO participants (chat_id, remote_user_id, display_name) VALUES ('c1', 'u1', 'Ada')", []).expect("seed participant");
        migrate(&mut conn).expect("upgrade");
        let username: Option<String> = conn.query_row(
            "SELECT username FROM participants WHERE chat_id = 'c1' AND remote_user_id = 'u1' AND display_name = 'Ada'",
            [], |row| row.get(0),
        ).expect("preserved participant");
        assert_eq!(username, None);
    }

    /// 0008 is a `CREATE INDEX` on a table devices already have: it must apply on top of 0007
    /// without touching a row, and it must be recorded like every other migration.
    #[test]
    fn the_time_index_applies_over_a_v7_database_without_moving_data() {
        let mut conn = at_version(7);
        seed(&conn);
        let before: Vec<(String, String, i64, Option<String>)> = conn
            .prepare("SELECT message_id, chat_id, sent_at, body FROM messages ORDER BY seq")
            .expect("prepare")
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .expect("query")
            .collect::<rusqlite::Result<Vec<_>>>()
            .expect("collect");
        assert_eq!(before.len(), 1, "the fixture must have a row to preserve");

        let version = migrate(&mut conn).expect("migrate from 7 to the newest");
        assert_eq!(version, CURRENT_SCHEMA_VERSION);

        let after: Vec<(String, String, i64, Option<String>)> = conn
            .prepare("SELECT message_id, chat_id, sent_at, body FROM messages ORDER BY seq")
            .expect("prepare")
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .expect("query")
            .collect::<rusqlite::Result<Vec<_>>>()
            .expect("collect");
        assert_eq!(after, before, "0008 must not change any message row");

        let recorded: String = conn
            .query_row(
                "SELECT checksum FROM schema_migrations WHERE version = 8",
                [],
                |row| row.get(0),
            )
            .expect("version 8 is recorded");
        assert_eq!(
            recorded,
            checksum_of(MIGRATIONS[7].sql),
            "the recorded checksum must be the SHA-256 of the shipped file"
        );

        let index_sql: String = conn
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type = 'index' AND name = 'idx_messages_mirror_time'",
                [],
                |row| row.get(0),
            )
            .expect("0008 creates the mirror index");
        assert!(
            index_sql.contains("(sent_at DESC, message_id DESC)"),
            "unexpected index definition: {index_sql}"
        );

        // A re-open at the same version must be a no-op, not a re-application.
        assert_eq!(
            migrate(&mut conn).expect("second migrate"),
            CURRENT_SCHEMA_VERSION
        );
    }

    /// SHA-256 of every migration already in a released history, plus the one this slice ships.
    /// A released file is append-only: if one of these moves, every device that applied it has a
    /// `schema_migrations` row that no longer matches, and `migrate` refuses to open the database.
    /// The pinned digest turns that silent edit into a failing test; adding a migration means
    /// adding its line here, deliberately.
    const RELEASED: &[(&str, &str)] = &[
        (
            "0001_init",
            "17f13a5e6ffa4e2bb129a621b6c0544bfe6dd8f2d15a90d4330c95badef738cf",
        ),
        (
            "0002_engine",
            "6e923691cd5b846035a91f06629b65ef6baafc0bfa497ea138ca251d99032f02",
        ),
        (
            "0003_pins",
            "f98b3184c541a78a20abd3d03502b342f7f7e0d7eb9787c58ba2a31df1fa4d26",
        ),
        (
            "0004_topics",
            "8219968fe5659c36718801d5112cce79e5a1f311026d101bbc992cf538138955",
        ),
        (
            "0005_tag_stamp",
            "435281ffb82c92dcd7313c310c1dfabbb5588e5c5c31c06e78f0b3eb7d273260",
        ),
        (
            "0006_account_history",
            "eac8c66feb8587ad77c23a10164cd7517881454581ec2ecdefc61edbdb015048",
        ),
        (
            "0007_media_thumbnails",
            "c4f8916fb6a81b6d3c93e8c97aad3e024f89b8bf7e02746a46b880f7b195bc18",
        ),
        (
            "0008_mirror_time_index",
            "f0ab5ee8433a5ad0e28ce5fe81c48058142db536c2321620ae2a18f1bab4a61f",
        ),
        (
            "0009_participant_username",
            "366b5217c5be16c4f64d39d0111d0ab3e2a4dd93fee1e5d24f86e432ce881863",
        ),
        (
            "0010_stickers",
            "0e869970de444cc129cdcc322b91a8528277a454bcff2f1671a018e02488f328",
        ),
    ];

    #[test]
    fn released_migrations_keep_their_checksums() {
        for (name, expected) in RELEASED {
            let migration = MIGRATIONS
                .iter()
                .find(|migration| migration.name == *name)
                .unwrap_or_else(|| panic!("{name} is registered"));
            // The digests are of the repository's LF files. Windows checkouts convert them to CRLF
            // and Windows builds have always recorded that digest, so compare without CRLF here and
            // never normalize `checksum()` or force eol=lf: existing Windows databases would no
            // longer match and `migrate` would refuse to open them.
            assert_eq!(
                &checksum_of(&migration.sql.replace("\r\n", "\n")),
                expected,
                "{name} was edited after release; devices that applied it will refuse to open"
            );
        }
        assert_eq!(
            RELEASED.len(),
            MIGRATIONS.len(),
            "a new migration needs its checksum pinned here"
        );
    }
}
