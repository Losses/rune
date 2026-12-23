use std::collections::HashMap;

use anyhow::Result;
use deunicode::deunicode;
use log::warn;
use sea_orm::{
    ActiveValue::Set,
    ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, FromQueryResult, QueryFilter,
    QueryOrder, QuerySelect,
    sea_query::{Alias, BinOper, Expr, ExprTrait, Order},
};

use crate::entities::search_index;

use super::{collection::CollectionQueryType, utils::DatabaseExecutor};

impl From<CollectionQueryType> for i64 {
    fn from(collection_type: CollectionQueryType) -> Self {
        match collection_type {
            CollectionQueryType::Track => 0,
            CollectionQueryType::Artist => 1,
            CollectionQueryType::Album => 2,
            CollectionQueryType::Directory => 3,
            CollectionQueryType::Playlist => 4,
            CollectionQueryType::Mix => 5,
            CollectionQueryType::Genre => 6,
        }
    }
}

impl TryFrom<i64> for CollectionQueryType {
    type Error = &'static str;

    fn try_from(value: i64) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(CollectionQueryType::Track),
            1 => Ok(CollectionQueryType::Artist),
            2 => Ok(CollectionQueryType::Album),
            3 => Ok(CollectionQueryType::Directory),
            4 => Ok(CollectionQueryType::Playlist),
            5 => Ok(CollectionQueryType::Mix),
            6 => Ok(CollectionQueryType::Genre),
            _ => Err("Invalid value for CollectionType"),
        }
    }
}

/// Build an FTS5 `MATCH` predicate targeting the `(key, entry_type)` owner pair.
///
/// Pairing this with exact `key = ? AND entry_type = ?` filters lets SQLite probe
/// the FTS5 inverted index in O(1) instead of scanning the entire virtual table.
pub(crate) fn fts5_owner_match(key: &str, entry_type: &str) -> Option<Expr> {
    if key.is_empty() || entry_type.is_empty() {
        return None;
    }
    let escaped_key = key.replace('"', "\"\"");
    let escaped_type = entry_type.replace('"', "\"\"");
    Some(Expr::col(Alias::new("search_index")).binary(
        BinOper::Custom("MATCH"),
        format!("key : \"{escaped_key}\" AND entry_type : \"{escaped_type}\""),
    ))
}

pub async fn remove_term<E>(main_db: &E, entry_type: CollectionQueryType, id: i32) -> Result<()>
where
    E: DatabaseExecutor + sea_orm::ConnectionTrait,
{
    let key = id.to_string();
    let entry_type = entry_type.to_string();
    let mut query = search_index::Entity::delete_many()
        .filter(search_index::Column::Key.eq(&key))
        .filter(search_index::Column::EntryType.eq(&entry_type));
    if let Some(fts_match) = fts5_owner_match(&key, &entry_type) {
        query = query.filter(fts_match);
    }
    query.exec(main_db).await?;

    Ok(())
}

pub async fn add_term<E>(
    main_db: &E,
    entry_type: CollectionQueryType,
    id: i32,
    name: &str,
) -> Result<()>
where
    E: DatabaseExecutor + sea_orm::ConnectionTrait,
{
    remove_term(main_db, entry_type.clone(), id).await?;

    let ascii = deunicode(name);
    let mut docs = vec![name.to_owned()];
    if ascii != name {
        docs.push(ascii);
    }
    search_index::Entity::insert_many(docs.into_iter().map(|doc| search_index::ActiveModel {
        id: Set(String::new()),
        key: Set(Some(id.to_string())),
        entry_type: Set(Some(entry_type.to_string())),
        doc: Set(Some(doc)),
    }))
    .exec_without_returning(main_db)
    .await?;

    Ok(())
}

/// Returns the number of FTS5 rows [`replace_catalog_terms`] writes for `texts`.
pub(crate) fn catalog_doc_count(texts: &[String]) -> u64 {
    texts
        .iter()
        .filter(|text| !text.trim().is_empty())
        .map(|text| if deunicode(text) == *text { 1u64 } else { 2u64 })
        .sum()
}

/// Replace the FTS5 documents of a catalog owner that no sync derived effect manages,
/// such as an album browse handle. Each text is indexed raw and transliterated.
pub async fn replace_catalog_terms<E: ConnectionTrait>(
    db: &E,
    entry_type: CollectionQueryType,
    id: i32,
    texts: &[String],
) -> Result<()> {
    let key = id.to_string();
    let entry_type = entry_type.to_string();
    let mut delete = search_index::Entity::delete_many()
        .filter(search_index::Column::Key.eq(&key))
        .filter(search_index::Column::EntryType.eq(&entry_type));
    if let Some(fts_match) = fts5_owner_match(&key, &entry_type) {
        delete = delete.filter(fts_match);
    }
    delete.exec(db).await?;

    let docs: Vec<String> = texts
        .iter()
        .filter(|text| !text.trim().is_empty())
        .flat_map(|text| {
            let ascii = deunicode(text);
            if ascii == *text {
                vec![text.clone()]
            } else {
                vec![text.clone(), ascii]
            }
        })
        .collect();
    if !docs.is_empty() {
        search_index::Entity::insert_many(docs.into_iter().map(|doc| search_index::ActiveModel {
            id: Set(String::new()),
            key: Set(Some(key.clone())),
            entry_type: Set(Some(entry_type.clone())),
            doc: Set(Some(doc)),
        }))
        .exec_without_returning(db)
        .await?;
    }
    Ok(())
}

/// Builds the FTS5 query for what the user typed. Each word is quoted, so symbols such as `@`
/// are searched as text instead of read as query syntax, and the words may come in any order.
/// A trailing `*` makes the last word match as a prefix; it goes after the closing quote,
/// because inside the quotes it would be plain text.
fn match_expression(query_str: &str) -> String {
    let words = query_str.trim_end_matches('*');
    let mut expression = words
        .split_whitespace()
        .map(|word| format!("\"{}\"", deunicode(word).trim().replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" ");
    if words.len() != query_str.len() && !expression.is_empty() {
        expression.push('*');
    }
    expression
}

#[derive(Debug, FromQueryResult)]
pub struct SearchResult {
    pub key: String,
    pub entry_type: String,
    pub doc: String,
}

pub async fn search_for(
    main_db: &DatabaseConnection,
    query_str: &str,
    search_fields: Option<Vec<CollectionQueryType>>,
    n: usize,
) -> Result<HashMap<CollectionQueryType, Vec<i64>>> {
    let mut results: HashMap<CollectionQueryType, Vec<i64>> = HashMap::new();

    let expression = match_expression(query_str);
    if expression.is_empty() {
        return Ok(results);
    }

    // Folders are not indexed.
    for collection_type in [
        CollectionQueryType::Track,
        CollectionQueryType::Artist,
        CollectionQueryType::Album,
        CollectionQueryType::Playlist,
        CollectionQueryType::Mix,
        CollectionQueryType::Genre,
    ] {
        if let Some(ref search_fields) = search_fields
            && !search_fields.contains(&collection_type)
        {
            continue;
        }

        let entry_type = collection_type.to_string();
        let escaped_type = entry_type.replace('"', "\"\"");
        let combined_match = format!("doc : ({expression}) AND entry_type : \"{escaped_type}\"");

        let top_keys = search_index::Entity::find()
            .select_only()
            .column(search_index::Column::Key)
            .filter(
                Expr::col(Alias::new("search_index"))
                    .binary(BinOper::Custom("MATCH"), combined_match),
            )
            .filter(search_index::Column::EntryType.eq(&entry_type))
            .order_by(Expr::col(Alias::new("rank")), Order::Asc)
            .limit(n.saturating_mul(2) as u64)
            .into_tuple::<String>()
            .all(main_db)
            .await?;

        for key in top_keys {
            if let Ok(id) = key.parse::<i64>() {
                results.entry(collection_type.clone()).or_default().push(id);
            } else {
                warn!("Invalid document ID found!");
            }
        }
    }

    for (collection, kind) in [
        (CollectionQueryType::Album, super::browse::Kind::Album),
        (CollectionQueryType::Artist, super::browse::Kind::Artist),
    ] {
        if search_fields
            .as_ref()
            .is_some_and(|fields| !fields.contains(&collection))
        {
            continue;
        }
        let legacy = results.remove(&collection).unwrap_or_default();
        let ids = super::browse::resolve_search(main_db, kind, query_str, &legacy, n).await?;
        if !ids.is_empty() {
            results.insert(collection, ids);
        }
    }
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::{
        ConnectionTrait, Database, DatabaseBackend, QueryTrait, Statement,
        sea_query::SqliteQueryBuilder,
    };

    #[tokio::test]
    async fn remove_term_uses_fts5_match_index_and_only_removes_exact_owner() -> Result<()> {
        let db = Database::connect("sqlite::memory:").await?;
        migration::up_with_actor(&db, Some("test-node"), None).await?;

        add_term(&db, CollectionQueryType::Track, 1, "Alpha Song").await?;
        add_term(&db, CollectionQueryType::Track, 10, "Beta Song").await?;
        add_term(&db, CollectionQueryType::Album, 1, "Alpha Album").await?;

        // Verify EXPLAIN QUERY PLAN uses the FTS5 MATCH index rather than a full scan.
        let key = "1".to_string();
        let entry_type = CollectionQueryType::Track.to_string();
        let mut delete_query = search_index::Entity::delete_many()
            .filter(search_index::Column::Key.eq(&key))
            .filter(search_index::Column::EntryType.eq(&entry_type));
        if let Some(fts_match) = fts5_owner_match(&key, &entry_type) {
            delete_query = delete_query.filter(fts_match);
        }
        let (sql, values) = delete_query.into_query().build(SqliteQueryBuilder);
        let plan_rows = db
            .query_all_raw(Statement::from_sql_and_values(
                DatabaseBackend::Sqlite,
                format!("EXPLAIN QUERY PLAN {sql}"),
                values,
            ))
            .await?;
        let plan = plan_rows
            .iter()
            .map(|r| r.try_get::<String>("", "detail").unwrap())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            plan.contains("VIRTUAL TABLE INDEX 0:M"),
            "expected FTS5 MATCH index probe in query plan, got:\n{plan}"
        );

        // Removing Track 1 must leave Track 10 and Album 1 untouched.
        remove_term(&db, CollectionQueryType::Track, 1).await?;
        let track_type = CollectionQueryType::Track.to_string();
        let album_type = CollectionQueryType::Album.to_string();
        let remaining = search_index::Entity::find().all(&db).await?;
        assert!(
            remaining.iter().all(|row| !(row.key.as_deref() == Some("1")
                && row.entry_type.as_deref() == Some(track_type.as_str()))),
            "Track 1 should have been removed"
        );
        assert!(
            remaining.iter().any(|row| row.key.as_deref() == Some("10")
                && row.entry_type.as_deref() == Some(track_type.as_str())),
            "Track 10 must remain"
        );
        assert!(
            remaining.iter().any(|row| row.key.as_deref() == Some("1")
                && row.entry_type.as_deref() == Some(album_type.as_str())),
            "Album 1 must remain"
        );
        Ok(())
    }

    #[tokio::test]
    async fn add_term_and_replace_catalog_terms_skip_duplicate_ascii_rows() -> Result<()> {
        let db = Database::connect("sqlite::memory:").await?;
        migration::up_with_actor(&db, Some("test-node"), None).await?;

        add_term(&db, CollectionQueryType::Track, 1, "Plain ASCII").await?;
        add_term(&db, CollectionQueryType::Track, 2, "Café").await?;

        let rows = search_index::Entity::find().all(&db).await?;
        let track1_docs: Vec<_> = rows
            .iter()
            .filter(|r| r.key.as_deref() == Some("1"))
            .filter_map(|r| r.doc.as_deref())
            .collect();
        assert_eq!(track1_docs, vec!["Plain ASCII"]);

        let track2_docs: Vec<_> = rows
            .iter()
            .filter(|r| r.key.as_deref() == Some("2"))
            .filter_map(|r| r.doc.as_deref())
            .collect();
        assert_eq!(track2_docs, vec!["Café", "Cafe"]);

        replace_catalog_terms(
            &db,
            CollectionQueryType::Album,
            3,
            &["Pure Title".to_owned(), "Über".to_owned(), "   ".to_owned()],
        )
        .await?;
        let rows = search_index::Entity::find().all(&db).await?;
        let album3_docs: Vec<_> = rows
            .iter()
            .filter(|r| r.key.as_deref() == Some("3"))
            .filter_map(|r| r.doc.as_deref())
            .collect();
        assert_eq!(album3_docs, vec!["Pure Title", "Über", "Uber"]);
        Ok(())
    }
}
