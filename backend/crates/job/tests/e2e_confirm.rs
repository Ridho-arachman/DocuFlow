//! T-033 service-level integration test: confirm saga charges exactly once.
//! Exercises the ConfirmJob use case end-to-end (use case → job repository →
//! fake wallet client → fake storage) with a real job_db schema. Validates the
//! charge-exactly-once guarantee and object-missing rejection.
//!
//! Skips with a clear message when DOCUFLOW_TEST_DATABASE_URL is unset, per
//! the repo's existing convention (crates/wallet/tests/ledger_dedup.rs).

use docuflow_common::adapters::s3::ObjectStoragePort;
use docuflow_job::adapters::sqlx_job_repository::SqlxJobRepository;
use docuflow_job::application::ports::{InternalWalletClient, JobRepository};
use docuflow_job::application::use_cases::{ConfirmJob, ConfirmJobInput, ConfirmJobUseCase};
use docuflow_job::domain::{Job, JobStatus, OperationCode};
use sqlx::{postgres::PgConnectOptions, Connection, Executor, PgPool};
use std::collections::HashMap;
use std::str::FromStr;
use std::sync::Arc;
use uuid::Uuid;

const MIGRATIONS_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../migrations/job");

struct FakeStorage {
    objects: std::sync::RwLock<HashMap<String, Vec<u8>>>,
}

#[async_trait::async_trait]
impl ObjectStoragePort for FakeStorage {
    async fn presigned_put(
        &self,
        _bucket: &str,
        key: &str,
        _content_type: &str,
        _expires_seconds: u64,
    ) -> Result<String, docuflow_common::adapters::s3::ObjectStorageError> {
        Ok(format!("http://fake/put/{key}"))
    }
    async fn presigned_get(
        &self,
        _bucket: &str,
        _key: &str,
        _expires_seconds: u64,
    ) -> Result<String, docuflow_common::adapters::s3::ObjectStorageError> {
        Ok(format!("http://fake/get/{_key}"))
    }
    async fn head_object(
        &self,
        _bucket: &str,
        key: &str,
    ) -> Result<
        Option<docuflow_common::adapters::s3::ObjectHead>,
        docuflow_common::adapters::s3::ObjectStorageError,
    > {
        let objects = self.objects.read().unwrap();
        Ok(objects
            .get(key)
            .map(|b| docuflow_common::adapters::s3::ObjectHead {
                content_length: b.len() as u64,
                content_type: Some("application/octet-stream".to_string()),
            }))
    }
    async fn get_object(
        &self,
        _bucket: &str,
        _key: &str,
    ) -> Result<Vec<u8>, docuflow_common::adapters::s3::ObjectStorageError> {
        unimplemented!()
    }
    async fn put_object(
        &self,
        _bucket: &str,
        _key: &str,
        _body: Vec<u8>,
        _content_type: &str,
    ) -> Result<(), docuflow_common::adapters::s3::ObjectStorageError> {
        unimplemented!()
    }
}

struct FakeWalletClient {
    debits: std::sync::Mutex<Vec<(Uuid, i64)>>,
}

#[async_trait::async_trait]
impl InternalWalletClient for FakeWalletClient {
    async fn debit(
        &self,
        _user_id: Uuid,
        job_id: Uuid,
        amount: i64,
        _operation_code: &str,
    ) -> Result<
        docuflow_job::application::ports::DebitResult,
        docuflow_job::application::ports::WalletClientError,
    > {
        self.debits.lock().unwrap().push((job_id, amount));
        Ok(docuflow_job::application::ports::DebitResult {
            debited: true,
            balance: 1000 - amount,
        })
    }
    async fn refund(
        &self,
        _user_id: Uuid,
        _job_id: Uuid,
        _amount: i64,
    ) -> Result<
        docuflow_job::application::ports::RefundResult,
        docuflow_job::application::ports::WalletClientError,
    > {
        unimplemented!()
    }
    async fn debit_status(
        &self,
        _job_id: Uuid,
    ) -> Result<
        docuflow_job::application::ports::DebitStatus,
        docuflow_job::application::ports::WalletClientError,
    > {
        unimplemented!()
    }
    async fn balance(
        &self,
        _user_id: Uuid,
    ) -> Result<i64, docuflow_job::application::ports::WalletClientError> {
        Ok(1000)
    }
    async fn list_tariffs(
        &self,
    ) -> Result<
        Vec<docuflow_job::application::ports::Tariff>,
        docuflow_job::application::ports::WalletClientError,
    > {
        Ok(vec![docuflow_job::application::ports::Tariff {
            operation_code: "IMG_TO_WEBP".to_string(),
            cost: 1,
            platforms: vec!["web".to_string()],
            active: true,
        }])
    }
}

/// Split a SQL script into individual statements (honoring comments, string
/// literals, identifiers, and dollar-quoted bodies).
fn split_sql(sql: &str) -> Vec<String> {
    let bytes = sql.as_bytes();
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::with_capacity(sql.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\'' => {
                cur.push('\'');
                i += 1;
                while i < bytes.len() {
                    let d = bytes[i];
                    cur.push(d as char);
                    i += 1;
                    if d == b'\'' {
                        if i < bytes.len() && bytes[i] == b'\'' {
                            cur.push('\'');
                            i += 1;
                        } else {
                            break;
                        }
                    }
                }
            }
            b'"' => {
                cur.push('"');
                i += 1;
                while i < bytes.len() {
                    let d = bytes[i];
                    cur.push(d as char);
                    i += 1;
                    if d == b'"' {
                        break;
                    }
                }
            }
            b'-' if sql[i..].starts_with("--") => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if sql[i..].starts_with("/*") => {
                i += 2;
                let mut depth = 1;
                while i < bytes.len() && depth > 0 {
                    if sql[i..].starts_with("/*") {
                        depth += 1;
                        i += 2;
                    } else if sql[i..].starts_with("*/") {
                        depth -= 1;
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
            }
            b'$' => {
                let mut j = i + 1;
                while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'$' {
                    let tag = &sql[i..=j];
                    cur.push_str(tag);
                    i = j + 1;
                    match sql[i..].find(tag) {
                        Some(pos) => {
                            cur.push_str(&sql[i..i + pos]);
                            cur.push_str(tag);
                            i += pos + tag.len();
                        }
                        None => {
                            cur.push_str(&sql[i..]);
                            i = bytes.len();
                        }
                    }
                } else {
                    cur.push('$');
                    i += 1;
                }
            }
            b';' => {
                let stmt = cur.trim();
                if !stmt.is_empty() {
                    out.push(stmt.to_string());
                }
                cur.clear();
                i += 1;
            }
            _ => {
                let ch = sql[i..].chars().next().expect("valid utf-8");
                cur.push(ch);
                i += ch.len_utf8();
            }
        }
    }
    let stmt = cur.trim();
    if !stmt.is_empty() {
        out.push(stmt.to_string());
    }
    out
}

#[test]
fn split_sql_respects_quoted_semicolons_comments_and_dollar_quotes() {
    let sql = "-- line comment; with semicolon\n\
               CREATE TABLE t (a TEXT DEFAULT 'x;y', b TEXT DEFAULT 'it''s;ok');\n\
               COMMENT ON COLUMN t.a IS 'TTL expiry; key treated as new request after this';\n\
               /* block; comment */\n\
               CREATE FUNCTION f() RETURNS void AS $$ BEGIN PERFORM 1; END; $$ LANGUAGE plpgsql;";
    let stmts = split_sql(sql);
    assert_eq!(stmts.len(), 3, "statements: {stmts:#?}");
    assert!(stmts[0].contains("'x;y'") && stmts[0].contains("'it''s;ok'"));
    assert!(stmts[1].contains("'TTL expiry; key treated as new request after this'"));
    assert!(stmts[2].contains("PERFORM 1; END;"));
}

async fn apply_migrations(pool: &PgPool) {
    let mut paths: Vec<_> = std::fs::read_dir(MIGRATIONS_DIR)
        .expect("read migrations dir")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("sql"))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with(".up.sql"))
        })
        .collect();
    paths.sort();
    for path in paths {
        let sql = std::fs::read_to_string(&path).unwrap();
        for stmt in split_sql(&sql) {
            let stmt = stmt.trim();
            if stmt.is_empty() {
                continue;
            }
            pool.execute(stmt).await.unwrap();
        }
    }
}

async fn test_pool() -> Option<PgPool> {
    let url = std::env::var("DOCUFLOW_TEST_DATABASE_URL").ok()?;
    let schema = format!("t033_{}", Uuid::new_v4().as_simple());
    let mut conn = sqlx::postgres::PgConnection::connect(&url).await.ok()?;
    conn.execute(format!("CREATE SCHEMA IF NOT EXISTS {schema}").as_str())
        .await
        .ok()?;
    let pool = PgPool::connect_with(
        PgConnectOptions::from_str(&url)
            .unwrap()
            .options([("search_path", &schema)]),
    )
    .await
    .ok()?;
    apply_migrations(&pool).await;
    Some(pool)
}

fn new_job(user_id: Uuid, source_object_key: &str) -> Job {
    Job {
        id: Uuid::new_v4(),
        user_id,
        operation_code: OperationCode::ImgToWebp.as_str().to_string(),
        status: JobStatus::UploadPending,
        source_object_key: source_object_key.to_string(),
        result_object_key: None,
        input_size_bytes: 1000,
        credits_charged: 1,
        failure_code: None,
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
        completed_at: None,
    }
}

#[tokio::test]
async fn confirm_charges_exactly_once() {
    let Some(pool) = test_pool().await else {
        eprintln!("SKIP: DOCUFLOW_TEST_DATABASE_URL not set; T-033 E2E needs a test PostgreSQL");
        return;
    };
    let user_id = Uuid::new_v4();
    let fake_storage = Arc::new(FakeStorage {
        objects: std::sync::RwLock::new(HashMap::new()),
    });
    let fake_wallet = Arc::new(FakeWalletClient {
        debits: std::sync::Mutex::new(Vec::new()),
    });
    let jobs: Arc<dyn JobRepository> = Arc::new(SqlxJobRepository::new(pool));
    let confirm = ConfirmJob {
        jobs: Arc::clone(&jobs),
        wallet: Arc::clone(&fake_wallet) as Arc<dyn InternalWalletClient>,
        storage: Arc::clone(&fake_storage) as Arc<dyn ObjectStoragePort>,
    };

    let skey = "fake-source-key".to_string();
    let job = new_job(user_id, &skey);
    jobs.insert(&job).await.unwrap();

    // 1. confirm with missing object -> error, no debit
    let err = confirm
        .execute(ConfirmJobInput {
            job_id: job.id,
            user_id,
        })
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            docuflow_job::application::use_cases::UseCaseError::FileNotFound
        ),
        "missing object -> FileNotFound, got {err:?}"
    );
    assert!(
        fake_wallet.debits.lock().unwrap().is_empty(),
        "no debit before upload"
    );

    // 2. seed object, confirm -> QUEUED, exactly one debit
    fake_storage
        .objects
        .write()
        .unwrap()
        .insert(skey.clone(), vec![b'd'; 1000]);
    let out = confirm
        .execute(ConfirmJobInput {
            job_id: job.id,
            user_id,
        })
        .await
        .unwrap();
    assert_eq!(out.status, JobStatus::Queued.as_str());
    assert_eq!(out.credits_charged, 1);
    {
        let debits = fake_wallet.debits.lock().unwrap();
        assert_eq!(debits.len(), 1, "exactly one debit");
        assert_eq!(debits[0].0, job.id);
    } // guard dropped before any await

    // 3. second confirm (job now QUEUED) -> invalid transition, no second debit
    let err2 = confirm
        .execute(ConfirmJobInput {
            job_id: job.id,
            user_id,
        })
        .await
        .unwrap_err();
    assert!(
        matches!(
            err2,
            docuflow_job::application::use_cases::UseCaseError::InvalidTransition
        ),
        "re-confirm queued job -> InvalidTransition, got {err2:?}"
    );
    let debits = fake_wallet.debits.lock().unwrap();
    assert_eq!(debits.len(), 1, "still exactly one debit");
}
