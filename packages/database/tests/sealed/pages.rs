#[path = "../common/sealer.rs"]
mod fixture_sealer;

use milestones_core::BoxError;
use milestones_core::domains::sealed::SealedRepository;
use rsauth::{AuthConfig, EncryptionConfig, RsAuth};
use serde_json::Value;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::{AssertSqlSafe, PgPool};
use uuid::Uuid;

use crate::operations::migrate;
use crate::repositories::sealed::{PAGE_BYTES, PgSealedRepository, RECORDS};

const PAGE: u32 = 1_000;
const TOTAL: i32 = 5_000;

async fn import(pool: &PgPool) -> Result<Uuid, BoxError> {
    migrate::prepare(pool, true).await?;
    // LIKE keeps the production indexes without the foreign keys to accounts and spaces.
    sqlx::raw_sql(
        "CREATE TEMP TABLE sealed_records (LIKE public.sealed_records INCLUDING ALL);
         ALTER TABLE sealed_records SET (autovacuum_enabled = false);
         INSERT INTO sealed_records (space_id, seq, id, kind, version, kid, sealed)
         SELECT gen_random_uuid(), 1, gen_random_uuid(), 'work', 1, repeat('K',22), 'other'
         FROM generate_series(1,10);
         ANALYZE sealed_records",
    )
    .execute(pool)
    .await?;
    let space = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO sealed_records (space_id, seq, id, kind, version, kid, sealed)
         SELECT $1, seq, gen_random_uuid(), 'work', 1, repeat('K',22), seq::text
         FROM generate_series(1,$2) AS seq",
    )
    .bind(space)
    .bind(TOTAL)
    .execute(pool)
    .await?;
    Ok(space)
}

fn rows_read(node: &Value) -> f64 {
    let children: f64 = node["Plans"]
        .as_array()
        .into_iter()
        .flatten()
        .map(rows_read)
        .sum();
    let rows = if node["Relation Name"] == "sealed_records" {
        node["Actual Rows"].as_f64().unwrap()
            + node["Rows Removed by Filter"].as_f64().unwrap_or(0.0)
    } else {
        // A nested loop can rescan the materialized page without another heap fetch.
        node["Rows Removed by Join Filter"].as_f64().unwrap_or(0.0)
    };
    children + rows * node["Actual Loops"].as_f64().unwrap()
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_page_is_read_once_with_old_statistics(
    options: PgPoolOptions,
    connection: PgConnectOptions,
) -> Result<(), BoxError> {
    let pool = options.max_connections(1).connect_with(connection).await?;
    let space = import(&pool).await?;
    let config = AuthConfig::builder()
        .public_url("https://app.example.org")
        .opaque_setup(rsauth::opaque::generate_setup())
        .encryption(EncryptionConfig::new(
            rsauth::testing::Fakes::ENCRYPTION_KEY,
        )?)
        .build()?;
    let auth = RsAuth::builder()
        .pool(pool.clone())
        .config(config)
        .build()
        .await?;
    let repository =
        PgSealedRepository::new(pool.clone(), auth, fixture_sealer::sealer(), None, u64::MAX);
    // EXPLAIN reports rounded averages per loop. A page of 1,000 divides evenly
    // across 100 requested spaces, including the occupied one.
    let empty: Vec<_> = (0..99).map(|_| Uuid::now_v7()).collect();
    let mut after = 0;
    let mut reads = 0.0;
    while after < i64::from(TOTAL) {
        let asked: Vec<_> = empty
            .iter()
            .map(|&id| (id, 0))
            .chain(std::iter::once((space, after)))
            .collect();
        let (ids, positions): (Vec<_>, Vec<_>) = asked.iter().copied().unzip();
        let mut groups = repository.records(&asked, PAGE).await?;
        assert_eq!(groups.len(), 1);
        let (id, page) = groups.pop().expect("one space");
        assert_eq!(id, space);
        assert_eq!(page.len(), usize::try_from(PAGE)?);
        let plan: Value = sqlx::query_scalar(AssertSqlSafe(format!(
            "EXPLAIN (ANALYZE, TIMING OFF, FORMAT JSON) {RECORDS}"
        )))
        .bind(ids)
        .bind(positions)
        .bind(i64::from(PAGE))
        .bind(PAGE_BYTES)
        .fetch_one(&pool)
        .await?;
        reads += rows_read(&plan[0]["Plan"]);
        for record in page {
            after += 1;
            assert_eq!(record.seq, after);
            assert_eq!(record.content.data, after.to_string());
        }
    }
    assert!(
        repository
            .records(&[(space, after)], PAGE)
            .await?
            .is_empty()
    );
    let total = f64::from(TOTAL);
    assert!((total..2.0 * total).contains(&reads), "read {reads} rows");
    pool.close().await;
    Ok(())
}
