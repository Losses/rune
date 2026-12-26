use std::{
    fs,
    io::Read,
    os::unix::{fs::MetadataExt, io::AsRawFd},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use jni::JNIEnv;
use jni::objects::{JMethodID, JObject, JString, JValue};
use jni::signature::{Primitive, ReturnType};
use rusqlite::{Connection, params};
use tokio_util::sync::CancellationToken;

use super::android_jni::{Operation, checked_result, with_document_cursor, with_document_env};
use super::saf_resolve::{
    ParentChildrenCache, SafDocument, SafQuery, SafResolver, SafRow, SafSource,
    parent_names_from_rows,
};
use super::{DirWalk, FileIo, FileIoError, FileStream, FsNode, OpenMode, StorageLocation};
use std::time as std_time;

const DIRECTORY_MIME_TYPE: &str = "vnd.android.document/directory";
const OCTET_STREAM_MIME_TYPE: &str = "application/octet-stream";

fn with_saf<T>(
    operation: Operation,
    call: impl FnOnce(&mut JNIEnv) -> anyhow::Result<T>,
) -> Result<T, FileIoError> {
    let env = ndk_saf::get_env()
        .map_err(|_| FileIoError::DocumentRuntime("cannot attach the native thread".into()))?;
    with_document_env(env, operation, call)
}

fn open_document(uri: &str, mode: &str) -> Result<fs::File, FileIoError> {
    with_saf(Operation::Item("open document"), |_| {
        ndk_saf::open_content_url(uri, mode)
    })
}

const DOCUMENTS_CONTRACT: &str = "android/provider/DocumentsContract";
const DOCUMENT_URI: &str = "(Landroid/net/Uri;Ljava/lang/String;)Landroid/net/Uri;";
const DOCUMENT_COLUMNS: [&str; 5] = [
    "document_id",
    "_display_name",
    "_size",
    "mime_type",
    "last_modified",
];

fn parse_uri<'local>(env: &mut JNIEnv<'local>, url: &str) -> anyhow::Result<JObject<'local>> {
    let url = env.new_string(url)?;
    Ok(env
        .call_static_method(
            "android/net/Uri",
            "parse",
            "(Ljava/lang/String;)Landroid/net/Uri;",
            &[(&url).into()],
        )?
        .l()?)
}

fn resolver_and_uri<'local>(
    env: &mut JNIEnv<'local>,
    url: &str,
) -> anyhow::Result<(JObject<'local>, JObject<'local>)> {
    let application = env
        .call_static_method(
            "android/app/ActivityThread",
            "currentApplication",
            "()Landroid/app/Application;",
            &[],
        )?
        .l()?;
    let resolver = env
        .call_method(
            &application,
            "getContentResolver",
            "()Landroid/content/ContentResolver;",
            &[],
        )?
        .l()?;
    let uri = parse_uri(env, url)?;
    Ok((resolver, uri))
}

fn cursor_optional_string_unchecked(
    env: &mut JNIEnv,
    cursor: &JObject,
    get_string: JMethodID,
    column: i32,
) -> jni::errors::Result<Option<String>> {
    // SAFETY: `get_string` was resolved from `cursor`'s runtime class with signature
    // `(I)Ljava/lang/String;`, and `column` is passed as an `int`.
    let obj = unsafe {
        env.call_method_unchecked(
            cursor,
            get_string,
            ReturnType::Object,
            &[JValue::Int(column).as_jni()],
        )?
    }
    .l()?;
    if obj.is_null() {
        return Ok(None);
    }
    let jstr = JString::from(obj);
    let value: String = env.get_string(&jstr)?.into();
    Ok(Some(value))
}

fn uri_string(env: &mut JNIEnv, uri: &JObject, method: &str) -> anyhow::Result<String> {
    let obj = env
        .call_method(uri, method, "()Ljava/lang/String;", &[])?
        .l()?;
    anyhow::ensure!(!obj.is_null(), "Uri.{method}() returned null");
    let value = JString::from(obj);
    let value: String = env.get_string(&value)?.into();
    Ok(value)
}

fn read_rows(env: &mut JNIEnv, cursor: &JObject, sort: bool) -> anyhow::Result<Vec<SafRow>> {
    let cursor_class = env.get_object_class(cursor)?;
    let get_column_index = env.get_method_id(
        &cursor_class,
        "getColumnIndexOrThrow",
        "(Ljava/lang/String;)I",
    )?;
    let get_optional_column_index =
        env.get_method_id(&cursor_class, "getColumnIndex", "(Ljava/lang/String;)I")?;
    let move_to_next = env.get_method_id(&cursor_class, "moveToNext", "()Z")?;
    let get_string = env.get_method_id(&cursor_class, "getString", "(I)Ljava/lang/String;")?;
    let get_long = env.get_method_id(&cursor_class, "getLong", "(I)J")?;
    let is_null = env.get_method_id(&cursor_class, "isNull", "(I)Z")?;

    let mut columns = [0; 5];
    for (index, name) in DOCUMENT_COLUMNS.iter().enumerate() {
        let column = env.new_string(name)?;
        // Non-standard DocumentsProviders may omit `last_modified` despite projection.
        let method = if index == 4 {
            get_optional_column_index
        } else {
            get_column_index
        };
        // SAFETY: `method` was resolved from `cursor`'s class with `(Ljava/lang/String;)I`.
        columns[index] = unsafe {
            env.call_method_unchecked(
                cursor,
                method,
                ReturnType::Primitive(Primitive::Int),
                &[JValue::Object(&column).as_jni()],
            )?
        }
        .i()?;
    }
    let mut rows = Vec::new();
    // SAFETY: `move_to_next` was resolved from `cursor`'s class with `()Z`.
    while unsafe {
        env.call_method_unchecked(
            cursor,
            move_to_next,
            ReturnType::Primitive(Primitive::Boolean),
            &[],
        )?
    }
    .z()?
    {
        let row = env.with_local_frame(8, |env| -> anyhow::Result<SafRow> {
            let document_id = cursor_optional_string_unchecked(
                env, cursor, get_string, columns[0],
            )?
            .ok_or_else(|| anyhow::anyhow!("document provider returned null document_id"))?;
            let filename = cursor_optional_string_unchecked(env, cursor, get_string, columns[1])?
                .unwrap_or_default();
            // SAFETY: `get_long` was resolved from `cursor`'s class with `(I)J`.
            let size = unsafe {
                env.call_method_unchecked(
                    cursor,
                    get_long,
                    ReturnType::Primitive(Primitive::Long),
                    &[JValue::Int(columns[2]).as_jni()],
                )?
            }
            .j()?
            .max(0) as usize;
            let mime = cursor_optional_string_unchecked(env, cursor, get_string, columns[3])?
                .unwrap_or_default();
            let last_modified = if columns[4] < 0 {
                None
            } else {
                // SAFETY: `is_null` was resolved from `cursor`'s class with `(I)Z`.
                let last_modified_is_null = unsafe {
                    env.call_method_unchecked(
                        cursor,
                        is_null,
                        ReturnType::Primitive(Primitive::Boolean),
                        &[JValue::Int(columns[4]).as_jni()],
                    )?
                }
                .z()?;
                if last_modified_is_null {
                    None
                } else {
                    // SAFETY: `get_long` was resolved from `cursor`'s class with `(I)J`.
                    let ms = unsafe {
                        env.call_method_unchecked(
                            cursor,
                            get_long,
                            ReturnType::Primitive(Primitive::Long),
                            &[JValue::Int(columns[4]).as_jni()],
                        )?
                    }
                    .j()?;
                    (ms > 0).then_some((ms / 1000) as u64)
                }
            };
            let is_dir = mime == DIRECTORY_MIME_TYPE;
            Ok(SafRow {
                document_id,
                filename,
                size,
                is_dir,
                last_modified,
            })
        })?;
        rows.push(row);
    }
    if sort {
        rows.sort_by(|left, right| left.filename.cmp(&right.filename));
    }
    Ok(rows)
}

fn build_document_uri<'local>(
    env: &mut JNIEnv<'local>,
    tree: &JObject,
    document_id: &str,
) -> anyhow::Result<JObject<'local>> {
    let id = env.new_string(document_id)?;
    Ok(env
        .call_static_method(
            DOCUMENTS_CONTRACT,
            "buildDocumentUriUsingTree",
            DOCUMENT_URI,
            &[tree.into(), (&id).into()],
        )?
        .l()?)
}

/// Use the provider's cursor directly. ndk-saf's list_files maps a null
/// cursor to an empty folder and does not expose partial results.
fn query_with<T>(
    url: &str,
    target: SafQuery,
    sort_rows: bool,
    read: impl FnOnce(&mut JNIEnv, &JObject, Vec<SafRow>) -> anyhow::Result<T>,
) -> Result<T, FileIoError> {
    let (get_id, build_uri, operation) = match target {
        SafQuery::Root => (
            "getTreeDocumentId",
            "buildDocumentUriUsingTree",
            Operation::RootQuery,
        ),
        SafQuery::Children => (
            "getDocumentId",
            "buildChildDocumentsUriUsingTree",
            Operation::List,
        ),
    };
    with_saf(operation, |env| {
        let (resolver, tree) = resolver_and_uri(env, url)?;
        let id = env
            .call_static_method(
                DOCUMENTS_CONTRACT,
                get_id,
                "(Landroid/net/Uri;)Ljava/lang/String;",
                &[(&tree).into()],
            )?
            .l()?;
        let uri = env
            .call_static_method(
                DOCUMENTS_CONTRACT,
                build_uri,
                DOCUMENT_URI,
                &[(&tree).into(), (&id).into()],
            )?
            .l()?;
        let projection = env.new_object_array(
            DOCUMENT_COLUMNS.len() as i32,
            "java/lang/String",
            JObject::null(),
        )?;
        for (index, name) in DOCUMENT_COLUMNS.iter().enumerate() {
            let column = env.new_string(name)?;
            env.set_object_array_element(&projection, index as i32, column)?;
        }
        let null = JObject::null();
        let query = env.call_method(&resolver, "query",
            "(Landroid/net/Uri;[Ljava/lang/String;Ljava/lang/String;[Ljava/lang/String;Ljava/lang/String;)Landroid/database/Cursor;",
            &[(&uri).into(), (&projection).into(), (&null).into(), (&null).into(), (&null).into()]).and_then(|v| v.l());
        let cursor = checked_result(env, operation, query.map_err(Into::into))?;
        Ok(with_document_cursor(
            env,
            operation,
            &cursor,
            |env, cursor| {
                Ok(env
                    .call_method(cursor, "getExtras", "()Landroid/os/Bundle;", &[])?
                    .l()?)
            },
            |env, cursor| {
                let rows = read_rows(env, cursor, sort_rows)?;
                read(env, &tree, rows)
            },
        )?)
    })
}

fn query_rows(url: &str, target: SafQuery) -> Result<Vec<SafRow>, FileIoError> {
    query_with(url, target, true, |_, _, rows| Ok(rows))
}

fn query_rows_unsorted(url: &str, target: SafQuery) -> Result<Vec<SafRow>, FileIoError> {
    query_with(url, target, false, |_, _, rows| Ok(rows))
}

fn query_documents(url: &str, target: SafQuery) -> Result<Vec<SafDocument>, FileIoError> {
    query_with(url, target, true, |env, tree, rows| {
        let mut files = Vec::with_capacity(rows.len());
        for row in rows {
            let file = env.with_local_frame(8, move |env| -> anyhow::Result<SafDocument> {
                let uri = build_document_uri(env, tree, &row.document_id)?;
                Ok(SafDocument {
                    filename: row.filename,
                    size: row.size,
                    url: uri_string(env, &uri, "toString")?,
                    is_dir: row.is_dir,
                    last_modified: row.last_modified,
                })
            })?;
            files.push(file);
        }
        Ok(files)
    })
}

fn create_document(
    parent_url: &str,
    mime_type: &str,
    name: &str,
    is_dir: bool,
) -> Result<SafDocument, FileIoError> {
    let operation = Operation::Item(if is_dir {
        "create directory"
    } else {
        "create document"
    });
    with_saf(operation, |env| {
        let (resolver, parent_uri) = resolver_and_uri(env, parent_url)?;
        let mime = env.new_string(mime_type)?;
        let display_name = env.new_string(name)?;
        let created = env
            .call_static_method(
                DOCUMENTS_CONTRACT,
                "createDocument",
                "(Landroid/content/ContentResolver;Landroid/net/Uri;Ljava/lang/String;Ljava/lang/String;)Landroid/net/Uri;",
                &[
                    JValue::Object(&resolver),
                    JValue::Object(&parent_uri),
                    JValue::Object(&mime),
                    JValue::Object(&display_name),
                ],
            )?
            .l()?;
        anyhow::ensure!(
            !created.is_null(),
            "document provider returned null when creating {name}"
        );
        let url = uri_string(env, &created, "toString")?;
        Ok(SafDocument {
            url,
            filename: name.to_string(),
            size: 0,
            is_dir,
            last_modified: None,
        })
    })
}

fn delete_document(uri_str: &str) -> Result<(), FileIoError> {
    with_saf(Operation::Item("remove document"), |env| {
        let (resolver, uri) = resolver_and_uri(env, uri_str)?;
        let deleted = env
            .call_static_method(
                DOCUMENTS_CONTRACT,
                "deleteDocument",
                "(Landroid/content/ContentResolver;Landroid/net/Uri;)Z",
                &[JValue::Object(&resolver), JValue::Object(&uri)],
            )?
            .z()?;
        anyhow::ensure!(deleted, "document provider refused deleteDocument");
        Ok(())
    })
}

fn query_document_by_uri(url: &str) -> Result<SafDocument, FileIoError> {
    let operation = Operation::Item("read document metadata");
    with_saf(operation, |env| {
        let (resolver, uri) = resolver_and_uri(env, url)?;
        let projection = env.new_object_array(
            DOCUMENT_COLUMNS.len() as i32,
            "java/lang/String",
            JObject::null(),
        )?;
        for (index, name) in DOCUMENT_COLUMNS.iter().enumerate() {
            let column = env.new_string(name)?;
            env.set_object_array_element(&projection, index as i32, column)?;
        }
        let null = JObject::null();
        let query = env
            .call_method(
                &resolver,
                "query",
                "(Landroid/net/Uri;[Ljava/lang/String;Ljava/lang/String;[Ljava/lang/String;Ljava/lang/String;)Landroid/database/Cursor;",
                &[
                    (&uri).into(),
                    (&projection).into(),
                    (&null).into(),
                    (&null).into(),
                    (&null).into(),
                ],
            )
            .and_then(|v| v.l());
        let cursor = checked_result(env, operation, query.map_err(Into::into))?;
        let mut rows = with_document_cursor(
            env,
            operation,
            &cursor,
            |env, cursor| {
                Ok(env
                    .call_method(cursor, "getExtras", "()Landroid/os/Bundle;", &[])?
                    .l()?)
            },
            |env, cursor| read_rows(env, cursor, false),
        )?;
        let row = rows
            .pop()
            .ok_or_else(|| FileIoError::PathNotFound(url.to_string()))?;
        Ok(SafDocument {
            url: url.to_string(),
            filename: row.filename,
            size: row.size,
            is_dir: row.is_dir,
            last_modified: row.last_modified,
        })
    })
}

struct JniSafSource;

impl SafSource for JniSafSource {
    fn list(&mut self, url: &str, target: SafQuery) -> Result<Vec<SafRow>, FileIoError> {
        query_rows(url, target)
    }

    fn document_uri(&mut self, url: &str, document_id: &str) -> Result<String, FileIoError> {
        with_saf(Operation::Item("build document uri"), |env| {
            let tree = parse_uri(env, url)?;
            let uri = build_document_uri(env, &tree, document_id)?;
            uri_string(env, &uri, "toString")
        })
    }

    fn create_file(&mut self, parent_url: &str, name: &str) -> Result<SafDocument, FileIoError> {
        create_document(parent_url, OCTET_STREAM_MIME_TYPE, name, false)
    }

    fn create_directory(
        &mut self,
        parent_url: &str,
        name: &str,
    ) -> Result<SafDocument, FileIoError> {
        create_document(parent_url, DIRECTORY_MIME_TYPE, name, true)
    }
}

fn root_document(url: &str) -> Result<SafDocument, FileIoError> {
    let mut rows = query_documents(url, SafQuery::Root)?;
    match rows.len() {
        0 => Err(FileIoError::DocumentRootUnavailable(
            "root document is missing".into(),
        )),
        1 if rows[0].is_dir => Ok(rows.remove(0)),
        _ => Err(FileIoError::DocumentListingIncomplete(
            "expected one root directory".into(),
        )),
    }
}

/// A failed child query may be the first access after revocation. Only a
/// separate root query can turn that failure into a request to reselect it.
fn check_root_after_listing_error(root: &str, error: FileIoError) -> FileIoError {
    if matches!(error, FileIoError::DocumentListingIncomplete(_)) {
        if let Err(root_error) = root_document(root) {
            return root_error;
        }
    }
    error
}

/// Reads a UTF-8 document for which Android has granted access to this app.
pub fn read_android_document(uri: &str) -> Result<String, FileIoError> {
    let mut file = open_document(uri, "r")?;
    let mut content = String::new();
    file.read_to_string(&mut content)?;
    Ok(content)
}

/// Resolve the native path of a granted read-write document for SQLite, which
/// opens its own descriptors and creates a rollback journal beside the file.
/// Handing SQLite `/proc/self/fd/N` instead makes it resolve the procfs magic
/// link itself; when that fails it tries to create the database in procfs and
/// reports `unable to open database file`.
fn native_sqlite_path(
    root_uri: &str,
    document: &fs::File,
    path: &Path,
) -> Result<PathBuf, FileIoError> {
    // ExternalStorageProvider exposes local files. Other providers may
    // hand out a temporary copy and publish it only when the handle closes.
    if !root_uri.starts_with("content://com.android.externalstorage.documents/") {
        return Err(FileIoError::NotSupported(
            "this document provider does not support a portable SQLite index; store the index in the configuration directory".into()
        ));
    }
    let native_path = fs::read_link(format!("/proc/self/fd/{}", document.as_raw_fd()))?;
    let granted = document.metadata()?;
    let native = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&native_path)
        .and_then(|file| file.metadata())
        .map_err(|error| {
            FileIoError::Saf(format!(
                "cannot open {} as a writable SQLite file: {error}",
                path.display()
            ))
        })?;
    if !native.is_file() || (native.dev(), native.ino()) != (granted.dev(), granted.ino()) {
        return Err(FileIoError::Saf(format!(
            "the provider did not expose {} as the same local file for SQLite",
            path.display()
        )));
    }
    Ok(native_path)
}

#[derive(Clone)]
pub(crate) struct AndroidFsIo {
    db: Arc<Mutex<Connection>>,
    root_uri: String,
    cached_root_url: Arc<Mutex<Option<String>>>,
    parent_children_cache: Arc<Mutex<ParentChildrenCache>>,
    // Keep the granting SAF handle open for the connection's lifetime so the
    // provider cannot reclaim the cache file while SQLite uses its native path.
    _db_file: Arc<fs::File>,
}

impl AndroidFsIo {
    pub(crate) fn new(db_path: &Path, root_uri: &str) -> Result<Self, FileIoError> {
        let mut source = JniSafSource;
        let mut resolver = SafResolver::new(&mut source, root_uri);
        let db_document = resolver.resolve(db_path, true)?;

        let std_file = with_saf(Operation::Item("open cache database"), |_| {
            ndk_saf::open_content_url(&db_document.url, "rw")
        })?;
        let sqlite_path = match native_sqlite_path(root_uri, &std_file, db_path) {
            Ok(path) => path,
            // A provider with no writable local view keeps the descriptor
            // route, so opening its library does not fail outright.
            Err(FileIoError::NotSupported(_)) => {
                PathBuf::from(format!("/proc/self/fd/{}", std_file.as_raw_fd()))
            }
            Err(error) => return Err(error),
        };

        let db = Connection::open(&sqlite_path).map_err(|e| {
            FileIoError::Database(format!("{} (path {})", e, sqlite_path.display()))
        })?;
        db.execute_batch(
            "PRAGMA busy_timeout = 5000;
             PRAGMA temp_store = MEMORY;
             PRAGMA cache_size = -4096;
             PRAGMA synchronous = NORMAL;",
        )
        .map_err(|e| FileIoError::Database(e.to_string()))?;

        // Schema v3 caches entry metadata (filename/is_dir/size/last_modified) so
        // listings and modified_time lookups don't need a provider IPC or FUSE fd
        // open per entry. Old caches lack these columns; the cache is disposable,
        // so drop and rebuild.
        let has_v3_schema = {
            let mut stmt = db
                .prepare("PRAGMA table_info(fs_cache)")
                .map_err(|e| FileIoError::Database(e.to_string()))?;
            let mut columns = stmt
                .query_map([], |row| row.get::<_, String>(1))
                .map_err(|e| FileIoError::Database(e.to_string()))?;
            columns.any(|column| column.is_ok_and(|name| name == "last_modified"))
        };
        if !has_v3_schema {
            db.execute("DROP TABLE IF EXISTS fs_cache", [])
                .map_err(|e| FileIoError::Database(e.to_string()))?;
        }
        db.execute(
            "CREATE TABLE IF NOT EXISTS fs_cache (
                path TEXT PRIMARY KEY,
                content_url TEXT NOT NULL,
                parent TEXT NOT NULL,
                filename TEXT NOT NULL,
                is_dir INTEGER NOT NULL,
                size INTEGER NOT NULL,
                last_modified INTEGER
            )",
            [],
        )
        .map_err(|e| FileIoError::Database(e.to_string()))?;
        db.execute(
            "CREATE INDEX IF NOT EXISTS idx_fs_cache_parent ON fs_cache(parent)",
            [],
        )
        .map_err(|e| FileIoError::Database(e.to_string()))?;

        let instance = Self {
            db: Arc::new(Mutex::new(db)),
            root_uri: root_uri.to_string(),
            cached_root_url: Arc::new(Mutex::new(None)),
            parent_children_cache: Arc::new(Mutex::new(ParentChildrenCache::default_bounded())),
            _db_file: Arc::new(std_file),
        };

        let cache_empty = {
            let conn = instance.lock_db()?;
            conn.query_row("SELECT COUNT(*) FROM fs_cache", [], |r| r.get::<_, i64>(0))
                .map(|count| count == 0)
                .unwrap_or(true)
        };
        if cache_empty {
            instance.refresh_cache()?;
        } else {
            log::info!("fs_cache is populated, skipping full refresh on startup");
        }

        Ok(instance)
    }

    fn lock_db(&self) -> Result<std::sync::MutexGuard<'_, Connection>, FileIoError> {
        self.db
            .lock()
            .map_err(|e| FileIoError::Database(format!("database mutex poisoned: {e}")))
    }

    fn path_str(path: &Path) -> Result<&str, FileIoError> {
        path.to_str().ok_or(FileIoError::InvalidPath)
    }

    fn get_cached_root_url(&self) -> Option<String> {
        self.cached_root_url
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
    }

    fn store_root_url(&self, url: &str) {
        if let Ok(mut guard) = self.cached_root_url.lock() {
            *guard = Some(url.to_string());
        }
    }

    fn clear_parent_cache(&self) {
        if let Ok(mut cache) = self.parent_children_cache.lock() {
            cache.clear();
        }
    }

    fn invalidate_parent_cache(&self, parent: &Path) {
        if let Ok(parent_str) = Self::path_str(parent) {
            if let Ok(mut cache) = self.parent_children_cache.lock() {
                cache.invalidate(parent_str);
            }
        }
    }

    fn invalidate_parent_subtree_cache(&self, path: &Path) {
        if let Ok(path_str) = Self::path_str(path) {
            if let Ok(mut cache) = self.parent_children_cache.lock() {
                cache.invalidate_subtree(path_str);
            }
        }
    }

    pub fn refresh_cache(&self) -> Result<(), FileIoError> {
        struct CachedEntry {
            path: String,
            url: String,
            parent: String,
            filename: String,
            is_dir: bool,
            size: i64,
            last_modified: Option<i64>,
        }

        fn walk(
            file: SafDocument,
            current_path: &Path,
            entries: &mut Vec<CachedEntry>,
        ) -> Result<(), FileIoError> {
            let parent = AndroidFsIo::path_str(current_path)?;
            let files = query_documents(&file.url, SafQuery::Children)?;
            for f in files {
                let new_path = current_path.join(&f.filename);
                let path_str = AndroidFsIo::path_str(&new_path)?.to_string();
                entries.push(CachedEntry {
                    path: path_str,
                    url: f.url.clone(),
                    parent: parent.to_string(),
                    filename: f.filename.clone(),
                    is_dir: f.is_dir,
                    size: f.size as i64,
                    last_modified: f.last_modified.map(|secs| secs as i64),
                });

                if f.is_dir {
                    walk(f, &new_path, entries)?;
                }
            }
            Ok(())
        }

        let root_file = root_document(&self.root_uri)?;
        self.store_root_url(&root_file.url);
        let mut entries = Vec::new();
        if let Err(e) = walk(root_file, Path::new(""), &mut entries) {
            return Err(check_root_after_listing_error(&self.root_uri, e));
        }

        let mut conn = self.lock_db()?;
        let tx = conn
            .transaction()
            .map_err(|e| FileIoError::Database(e.to_string()))?;
        tx.execute("DELETE FROM fs_cache", [])
            .map_err(|e| FileIoError::Database(e.to_string()))?;
        {
            let mut stmt = tx
                .prepare_cached(
                    "INSERT OR REPLACE INTO fs_cache (path, content_url, parent, filename, is_dir, size, last_modified) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                )
                .map_err(|e| FileIoError::Database(e.to_string()))?;
            for entry in &entries {
                stmt.execute(params![
                    entry.path,
                    entry.url,
                    entry.parent,
                    entry.filename,
                    entry.is_dir,
                    entry.size,
                    entry.last_modified,
                ])
                .map_err(|e| FileIoError::Database(e.to_string()))?;
            }
        }
        tx.commit()
            .map_err(|e| FileIoError::Database(e.to_string()))?;
        drop(conn);
        self.clear_parent_cache();
        Ok(())
    }

    fn get_uri(&self, path: &Path) -> Result<String, FileIoError> {
        let path_str = Self::path_str(path)?;
        let cached = {
            let conn = self.lock_db()?;
            let mut stmt = conn
                .prepare("SELECT content_url FROM fs_cache WHERE path = ?1")
                .map_err(|e| FileIoError::Database(e.to_string()))?;
            let mut rows = stmt
                .query(params![path_str])
                .map_err(|e| FileIoError::Database(e.to_string()))?;

            match rows
                .next()
                .map_err(|e| FileIoError::Database(e.to_string()))?
            {
                Some(row) => Some(
                    row.get::<_, String>(0)
                        .map_err(|e| FileIoError::Database(e.to_string()))?,
                ),
                None => None,
            }
        };

        if let Some(url) = cached {
            return Ok(url);
        }

        self.resolve_uri(path)
    }

    fn resolve_uri(&self, path: &Path) -> Result<String, FileIoError> {
        let mut source = JniSafSource;
        let mut resolver = SafResolver::new(&mut source, &self.root_uri);
        let file = resolver.resolve(path, false)?;

        let parent = path.parent().unwrap_or_else(|| Path::new(""));
        let path_str = Self::path_str(path)?;
        let parent_str = Self::path_str(parent)?;
        let conn = self.lock_db()?;
        conn.execute(
            "INSERT OR REPLACE INTO fs_cache (path, content_url, parent, filename, is_dir, size, last_modified) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                path_str,
                file.url,
                parent_str,
                file.filename,
                file.is_dir,
                file.size as i64,
                file.last_modified.map(|secs| secs as i64),
            ],
        )
        .map_err(|e| FileIoError::Database(e.to_string()))?;

        Ok(file.url)
    }

    fn evict_cache(&self, path: &Path, stale_uri: &str) -> Result<(), FileIoError> {
        let conn = self.lock_db()?;
        conn.execute(
            "DELETE FROM fs_cache WHERE path = ?1 AND content_url = ?2",
            params![Self::path_str(path)?, stale_uri],
        )
        .map_err(|e| FileIoError::Database(e.to_string()))?;
        Ok(())
    }

    /// Read cached metadata for `path`; resolves live and caches on miss.
    fn get_cached_meta(
        &self,
        path: &Path,
    ) -> Result<(String, bool, u64, Option<u64>), FileIoError> {
        let path_str = Self::path_str(path)?;
        let cached = {
            let conn = self.lock_db()?;
            match conn.query_row(
                "SELECT filename, is_dir, size, last_modified FROM fs_cache WHERE path = ?1",
                params![path_str],
                |row| {
                    let last_modified = row
                        .get::<_, Option<i64>>(3)?
                        .and_then(|secs| (secs > 0).then_some(secs as u64));
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, bool>(1)?,
                        row.get::<_, i64>(2)? as u64,
                        last_modified,
                    ))
                },
            ) {
                Ok(meta) => Some(meta),
                Err(rusqlite::Error::QueryReturnedNoRows) => None,
                Err(e) => return Err(FileIoError::Database(e.to_string())),
            }
        };
        if let Some(meta) = cached {
            return Ok(meta);
        }
        self.resolve_uri(path)?;
        let conn = self.lock_db()?;
        conn.query_row(
            "SELECT filename, is_dir, size, last_modified FROM fs_cache WHERE path = ?1",
            params![path_str],
            |row| {
                let last_modified = row
                    .get::<_, Option<i64>>(3)?
                    .and_then(|secs| (secs > 0).then_some(secs as u64));
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, bool>(1)?,
                    row.get::<_, i64>(2)? as u64,
                    last_modified,
                ))
            },
        )
        .map_err(|e| FileIoError::Database(e.to_string()))
    }

    /// Synchronous open shared by `open` and `open_async`. Building a fresh
    /// tokio runtime and block_on-ing here would panic when the caller is
    /// already on a runtime thread; everything below is synchronous JNI.
    fn open_sync(&self, path: &Path, open_mode: OpenMode) -> Result<fs::File, FileIoError> {
        let create_if_missing = |result| match result {
            Err(FileIoError::PathNotFound(_)) if open_mode.creates() => {
                self.create_file_for_write(path)
            }
            result => result,
        };
        let uri = create_if_missing(self.get_uri(path))?;
        match open_document(&uri, open_mode.as_str()) {
            Err(FileIoError::Saf(_)) => {
                // The cache database lives inside the tree. If the root moved,
                // a cache write can fail before the provider reports the cause.
                let resolved = self.resolve_uri(path);
                if matches!(resolved, Err(FileIoError::PathNotFound(_))) {
                    self.evict_cache(path, &uri)?;
                }
                let uri = create_if_missing(resolved)?;
                open_document(&uri, open_mode.as_str())
            }
            result => result,
        }
    }

    /// SAF creates files through DocumentsContract.createDocument on the parent
    /// document URI; mirror std semantics where write-style open modes create
    /// missing files.
    fn create_file_for_write(&self, path: &Path) -> Result<String, FileIoError> {
        let parent = path.parent().unwrap_or_else(|| Path::new(""));
        if !parent.as_os_str().is_empty() {
            self.create_dir_all(parent)?;
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or(FileIoError::InvalidPath)?;

        let parent_uri = self.get_uri(parent)?;
        let new_file = create_document(&parent_uri, OCTET_STREAM_MIME_TYPE, name, false)?;
        let path_str = Self::path_str(path)?;
        let parent_str = Self::path_str(parent)?;

        let conn = self.lock_db()?;
        conn.execute(
            "INSERT OR REPLACE INTO fs_cache (path, content_url, parent, filename, is_dir, size) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                path_str,
                new_file.url,
                parent_str,
                new_file.filename,
                new_file.is_dir,
                new_file.size as i64,
            ],
        )
        .map_err(|e| FileIoError::Database(e.to_string()))?;
        drop(conn);
        self.invalidate_parent_cache(parent);

        Ok(new_file.url)
    }

    fn create_dir_sync(&self, parent: &Path, name: &str) -> Result<PathBuf, FileIoError> {
        let parent_uri = self.get_uri(parent)?;
        let new_file = create_document(&parent_uri, DIRECTORY_MIME_TYPE, name, true)?;
        let new_path = parent.join(name);
        let new_path_str = Self::path_str(&new_path)?;
        let parent_str = Self::path_str(parent)?;

        let conn = self.lock_db()?;
        conn.execute(
            "INSERT OR REPLACE INTO fs_cache (path, content_url, parent, filename, is_dir, size) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                new_path_str,
                new_file.url,
                parent_str,
                new_file.filename,
                new_file.is_dir,
                new_file.size as i64,
            ],
        )
        .map_err(|e| FileIoError::Database(e.to_string()))?;
        drop(conn);
        self.invalidate_parent_cache(parent);

        Ok(new_path)
    }

    fn write_sync(&self, path: &Path, contents: &[u8]) -> Result<(), FileIoError> {
        use std::io::Write;
        let mut file = self.open_sync(path, OpenMode::WriteTruncate)?;
        file.write_all(contents)?;
        Ok(())
    }

    fn read_dir_sync(&self, path: &Path) -> Result<Vec<FsNode>, FileIoError> {
        let path_str = Self::path_str(path)?;
        let now = std_time::SystemTime::now()
            .duration_since(std_time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let conn = self.lock_db()?;
        let mut stmt = conn
            .prepare("SELECT path, filename, is_dir, size, last_modified FROM fs_cache WHERE parent = ?1")
            .map_err(|e| FileIoError::Database(e.to_string()))?;
        let rows = stmt
            .query_map(params![path_str], |row| {
                let path_str: String = row.get(0)?;
                let is_dir: bool = row.get(2)?;
                let modified_time = row
                    .get::<_, Option<i64>>(4)?
                    .and_then(|secs| (secs > 0).then_some(secs as u64));
                let change_token =
                    modified_time.and_then(|secs| crate::modification_time_token(secs, now));
                Ok(FsNode {
                    filename: row.get(1)?,
                    raw_path: path_str.clone(),
                    path: PathBuf::from(path_str),
                    is_dir,
                    is_file: !is_dir,
                    size: row.get::<_, i64>(3)? as u64,
                    modified_time,
                    change_token,
                })
            })
            .map_err(|e| FileIoError::Database(e.to_string()))?;

        let mut nodes = Vec::new();
        for node in rows {
            nodes.push(node.map_err(|e| FileIoError::Database(e.to_string()))?);
        }
        Ok(nodes)
    }

    fn remove_file_sync(&self, path: &Path) -> Result<(), FileIoError> {
        let path_str = Self::path_str(path)?;
        let uri = self.get_uri(path)?;
        delete_document(&uri)?;

        let conn = self.lock_db()?;
        conn.execute("DELETE FROM fs_cache WHERE path = ?1", params![path_str])
            .map_err(|e| FileIoError::Database(e.to_string()))?;
        drop(conn);
        self.invalidate_parent_cache(path.parent().unwrap_or_else(|| Path::new("")));
        Ok(())
    }

    fn rename_file_sync(&self, from: &Path, to: &Path) -> Result<(), FileIoError> {
        if from.parent() != to.parent() || from == to {
            return Err(FileIoError::InvalidPath);
        }
        let (_, is_dir, size, last_modified) = self.get_cached_meta(from)?;
        if is_dir || self.exists(to)? {
            return Err(FileIoError::InvalidPath);
        }
        let from_uri = self.get_uri(from)?;
        let name = to
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or(FileIoError::InvalidPath)?;
        let from_str = Self::path_str(from)?;
        let to_str = Self::path_str(to)?;
        let to_parent_str = to
            .parent()
            .and_then(|p| p.to_str())
            .ok_or(FileIoError::InvalidPath)?;
        let uri = with_saf(Operation::Item("rename document"), |env| {
            let (resolver, uri) = resolver_and_uri(env, &from_uri)?;
            let name = env.new_string(name)?;
            let renamed = env.call_static_method(
                DOCUMENTS_CONTRACT, "renameDocument",
                "(Landroid/content/ContentResolver;Landroid/net/Uri;Ljava/lang/String;)Landroid/net/Uri;",
                &[JValue::Object(&resolver), JValue::Object(&uri), JValue::Object(&name)],
            )?.l()?;
            anyhow::ensure!(!renamed.is_null(), "document provider refused rename");
            uri_string(env, &renamed, "toString")
        })?;
        let mut conn = self.lock_db()?;
        let tx = conn
            .transaction()
            .map_err(|e| FileIoError::Database(e.to_string()))?;
        tx.execute("DELETE FROM fs_cache WHERE path=?1", params![from_str])
            .map_err(|e| FileIoError::Database(e.to_string()))?;
        tx.execute(
            "INSERT OR REPLACE INTO fs_cache(path,content_url,parent,filename,is_dir,size,last_modified) VALUES(?1,?2,?3,?4,0,?5,?6)",
            params![
                to_str,
                uri,
                to_parent_str,
                name,
                size as i64,
                last_modified.map(|secs| secs as i64),
            ],
        )
        .map_err(|e| FileIoError::Database(e.to_string()))?;
        tx.commit()
            .map_err(|e| FileIoError::Database(e.to_string()))?;
        drop(conn);
        self.invalidate_parent_cache(from.parent().unwrap_or_else(|| Path::new("")));
        Ok(())
    }

    fn remove_dir_all_sync(&self, path: &Path) -> Result<(), FileIoError> {
        let path_str = Self::path_str(path)?;
        let uri = self.get_uri(path)?;
        delete_document(&uri)?;

        let conn = self.lock_db()?;
        conn.execute(
            "DELETE FROM fs_cache WHERE path = ?1 OR (path >= ?2 AND path < ?3)",
            params![path_str, format!("{path_str}/"), format!("{path_str}0")],
        )
        .map_err(|e| FileIoError::Database(e.to_string()))?;
        drop(conn);
        self.invalidate_parent_cache(path.parent().unwrap_or_else(|| Path::new("")));
        self.invalidate_parent_subtree_cache(path);
        Ok(())
    }

    fn ensure_file_sync(&self, path: &Path) -> Result<FsNode, FileIoError> {
        if !self.exists(path)? {
            if let Some(parent) = path.parent() {
                if !self.exists(parent)? {
                    self.create_dir_all(parent)?;
                }
            }
            self.write_sync(path, &[])?;
        }
        self.canonicalize(path)
    }

    fn ensure_directory_sync(&self, path: &Path) -> Result<FsNode, FileIoError> {
        if !self.exists(path)? {
            self.create_dir_all(path)?;
        }
        self.canonicalize(path)
    }
}

#[async_trait]
impl FileIo for AndroidFsIo {
    fn name(&self) -> &'static str {
        "Android"
    }

    fn refresh_cache(&self) -> Result<(), FileIoError> {
        AndroidFsIo::refresh_cache(self)
    }

    fn storage(&self) -> StorageLocation {
        StorageLocation::Local
    }

    fn library_path_prefix<'a>(&self, _root: &'a Path) -> Option<&'a Path> {
        None
    }

    fn open(&self, path: &Path, open_mode: OpenMode) -> Result<Box<dyn FileStream>, FileIoError> {
        Ok(Box::new(self.open_sync(path, open_mode)?))
    }

    fn content_uri(&self, path: &Path) -> Result<Option<String>, FileIoError> {
        self.get_uri(path).map(Some)
    }

    async fn open_async(
        &self,
        path: &Path,
        open_mode: OpenMode,
    ) -> Result<Box<dyn FileStream>, FileIoError> {
        let this = self.clone();
        let path = path.to_path_buf();
        tokio::task::spawn_blocking(move || this.open(&path, open_mode))
            .await
            .map_err(|e| FileIoError::Io(std::io::Error::other(e)))?
    }

    fn read(&self, path: &Path) -> Result<Vec<u8>, FileIoError> {
        let mut file = self.open_sync(path, OpenMode::Read)?;
        let mut buffer = Vec::with_capacity(8192);
        file.read_to_end(&mut buffer)?;
        Ok(buffer)
    }

    fn read_to_string(&self, path: &Path) -> Result<String, FileIoError> {
        let content = self.read(path)?;
        String::from_utf8(content).map_err(|_| FileIoError::InvalidPath)
    }

    async fn write(&self, path: &Path, contents: &[u8]) -> Result<(), FileIoError> {
        let this = self.clone();
        let path = path.to_path_buf();
        let contents = contents.to_vec();
        tokio::task::spawn_blocking(move || this.write_sync(&path, &contents))
            .await
            .map_err(|e| FileIoError::Io(std::io::Error::other(e)))?
    }

    async fn write_string(&self, path: &Path, contents: &str) -> Result<(), FileIoError> {
        self.write(path, contents.as_bytes()).await
    }

    async fn create_dir(&self, parent: &Path, name: &str) -> Result<PathBuf, FileIoError> {
        let this = self.clone();
        let parent = parent.to_path_buf();
        let name = name.to_string();
        tokio::task::spawn_blocking(move || this.create_dir_sync(&parent, &name))
            .await
            .map_err(|e| FileIoError::Io(std::io::Error::other(e)))?
    }

    fn create_dir_all(&self, path: &Path) -> Result<(), FileIoError> {
        if self.exists(path)? {
            return Ok(());
        }

        let parent = path.parent().unwrap_or_else(|| Path::new(""));
        if !parent.as_os_str().is_empty() && !self.exists(parent)? {
            self.create_dir_all(parent)?;
        }

        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or(FileIoError::InvalidPath)?;
        self.create_dir_sync(parent, name)?;

        Ok(())
    }

    async fn read_dir(&self, path: &Path) -> Result<Vec<FsNode>, FileIoError> {
        let this = self.clone();
        let path = path.to_path_buf();
        tokio::task::spawn_blocking(move || this.read_dir_sync(&path))
            .await
            .map_err(|e| FileIoError::Io(std::io::Error::other(e)))?
    }

    async fn remove_file(&self, path: &Path) -> Result<(), FileIoError> {
        let this = self.clone();
        let path = path.to_path_buf();
        tokio::task::spawn_blocking(move || this.remove_file_sync(&path))
            .await
            .map_err(|e| FileIoError::Io(std::io::Error::other(e)))?
    }

    async fn rename_file(&self, from: &Path, to: &Path) -> Result<(), FileIoError> {
        let this = self.clone();
        let from = from.to_path_buf();
        let to = to.to_path_buf();
        tokio::task::spawn_blocking(move || this.rename_file_sync(&from, &to))
            .await
            .map_err(|e| FileIoError::Io(std::io::Error::other(e)))?
    }

    async fn remove_dir_all(&self, path: &Path) -> Result<(), FileIoError> {
        let this = self.clone();
        let path = path.to_path_buf();
        tokio::task::spawn_blocking(move || this.remove_dir_all_sync(&path))
            .await
            .map_err(|e| FileIoError::Io(std::io::Error::other(e)))?
    }

    fn walk_dir(
        &self,
        path: &Path,
        _follow_links: bool,
        cancel: Option<&CancellationToken>,
    ) -> Result<DirWalk, FileIoError> {
        let path_str = Self::path_str(path)?;
        let now = std_time::SystemTime::now()
            .duration_since(std_time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let conn = self.lock_db()?;

        let mut nodes = Vec::new();
        let mut collect = |row: &rusqlite::Row| -> rusqlite::Result<FsNode> {
            let path_str: String = row.get(0)?;
            let is_dir: bool = row.get(2)?;
            let modified_time = row
                .get::<_, Option<i64>>(4)?
                .and_then(|secs| (secs > 0).then_some(secs as u64));
            let change_token =
                modified_time.and_then(|secs| crate::modification_time_token(secs, now));
            Ok(FsNode {
                filename: row.get(1)?,
                raw_path: path_str.clone(),
                path: PathBuf::from(path_str),
                is_dir,
                is_file: !is_dir,
                size: row.get::<_, i64>(3)? as u64,
                modified_time,
                change_token,
            })
        };

        if path_str.is_empty() {
            let mut stmt = conn
                .prepare("SELECT path, filename, is_dir, size, last_modified FROM fs_cache")
                .map_err(|e| FileIoError::Database(e.to_string()))?;
            let rows = stmt
                .query_map([], &mut collect)
                .map_err(|e| FileIoError::Database(e.to_string()))?;
            for node in rows {
                if cancel.is_some_and(|token| token.is_cancelled()) {
                    return Err(FileIoError::Cancelled);
                }
                nodes.push(node.map_err(|e| FileIoError::Database(e.to_string()))?);
            }
        } else {
            let mut stmt = conn
                .prepare(
                    "SELECT path, filename, is_dir, size, last_modified FROM fs_cache WHERE path = ?1 OR (path >= ?2 AND path < ?3)",
                )
                .map_err(|e| FileIoError::Database(e.to_string()))?;
            let rows = stmt
                .query_map(
                    params![path_str, format!("{path_str}/"), format!("{path_str}0")],
                    &mut collect,
                )
                .map_err(|e| FileIoError::Database(e.to_string()))?;
            for node in rows {
                if cancel.is_some_and(|token| token.is_cancelled()) {
                    return Err(FileIoError::Cancelled);
                }
                nodes.push(node.map_err(|e| FileIoError::Database(e.to_string()))?);
            }
        }
        // The cache stores names as text, so every entry has a node.
        Ok(DirWalk {
            nodes,
            skipped: Vec::new(),
        })
    }

    fn exists(&self, path: &Path) -> Result<bool, FileIoError> {
        // Library cleanup may remove tracks when this returns false.
        match self.get_uri(path) {
            Ok(_) => Ok(true),
            Err(FileIoError::PathNotFound(_)) => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn existing_candidates(&self, candidates: &[PathBuf]) -> Result<Vec<PathBuf>, FileIoError> {
        if candidates.is_empty() {
            return Ok(Vec::new());
        }

        let parent = candidates[0].parent().unwrap_or_else(|| Path::new(""));
        let mut names = Vec::with_capacity(candidates.len());
        let mut all_same_parent = true;
        for candidate in candidates {
            let candidate_parent = candidate.parent().unwrap_or_else(|| Path::new(""));
            if candidate_parent != parent {
                all_same_parent = false;
                break;
            }
            let Some(name) = candidate.file_name().and_then(|n| n.to_str()) else {
                all_same_parent = false;
                break;
            };
            if candidate.to_str().is_none() {
                all_same_parent = false;
                break;
            }
            names.push(name);
        }

        if !all_same_parent {
            let mut existing = Vec::new();
            for candidate in candidates {
                if self.exists(candidate)? {
                    existing.push(candidate.clone());
                }
            }
            return Ok(existing);
        }

        let parent_str = Self::path_str(parent)?;

        // 1. Check SQLite fs_cache for any already-cached candidate hits (0 Binder IPC).
        let (cached_hits, cached_parent_url) = {
            let conn = self.lock_db()?;
            let mut hits = Vec::new();
            let mut stmt = conn
                .prepare("SELECT 1 FROM fs_cache WHERE path = ?1")
                .map_err(|e| FileIoError::Database(e.to_string()))?;
            for candidate in candidates {
                let candidate_str = Self::path_str(candidate)?;
                let exists = stmt
                    .query_row(params![candidate_str], |_| Ok(()))
                    .map(|_| true)
                    .or_else(|e| match e {
                        rusqlite::Error::QueryReturnedNoRows => Ok(false),
                        other => Err(other),
                    })
                    .map_err(|e| FileIoError::Database(e.to_string()))?;
                if exists {
                    hits.push(candidate.clone());
                }
            }
            let parent_url = if parent_str.is_empty() {
                self.get_cached_root_url()
            } else {
                match conn.query_row(
                    "SELECT content_url FROM fs_cache WHERE path = ?1",
                    params![parent_str],
                    |row| row.get::<_, String>(0),
                ) {
                    Ok(url) => Some(url),
                    Err(rusqlite::Error::QueryReturnedNoRows) => None,
                    Err(e) => return Err(FileIoError::Database(e.to_string())),
                }
            };
            (hits, parent_url)
        };

        if !cached_hits.is_empty() {
            return Ok(cached_hits);
        }

        // 1b. Check the bounded short-TTL in-memory parent listing cache for guaranteed
        // negative hits (0 Binder IPC).
        if let Ok(mut cache) = self.parent_children_cache.lock() {
            if cache.lookup_missing_all(parent_str, &names, std_time::Instant::now()) {
                return Ok(Vec::new());
            }
        }

        // 2. If parent content_url is cached (including root URI), issue a single
        // unsorted Children query, populate the negative lookup cache, and match all names.
        if let Some(parent_url) = cached_parent_url {
            if let Ok(rows) = query_rows_unsorted(&parent_url, SafQuery::Children) {
                let child_names = parent_names_from_rows(&rows);
                if let Ok(mut cache) = self.parent_children_cache.lock() {
                    cache.insert(parent_str, child_names, std_time::Instant::now());
                }
                let mut source = JniSafSource;
                let mut found = Vec::new();
                let mut to_cache = Vec::new();
                for (candidate, name) in candidates.iter().zip(names.iter()) {
                    if let Some(row) = rows.iter().find(|r| r.filename == *name) {
                        let url = source.document_uri(&parent_url, &row.document_id)?;
                        found.push(candidate.clone());
                        to_cache.push((
                            candidate.clone(),
                            SafDocument {
                                url,
                                filename: row.filename.clone(),
                                size: row.size,
                                is_dir: row.is_dir,
                                last_modified: row.last_modified,
                            },
                        ));
                    }
                }
                if !to_cache.is_empty() {
                    let conn = self.lock_db()?;
                    let mut stmt = conn
                        .prepare_cached(
                            "INSERT OR REPLACE INTO fs_cache (path, content_url, parent, filename, is_dir, size, last_modified) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                        )
                        .map_err(|e| FileIoError::Database(e.to_string()))?;
                    for (candidate, doc) in to_cache {
                        stmt.execute(params![
                            Self::path_str(&candidate)?,
                            doc.url,
                            parent_str,
                            doc.filename,
                            doc.is_dir,
                            doc.size as i64,
                            doc.last_modified.map(|secs| secs as i64),
                        ])
                        .map_err(|e| FileIoError::Database(e.to_string()))?;
                    }
                }
                return Ok(found);
            }
        }

        // 3. Parent URL not cached or single enumeration failed: reuse one SafResolver.
        let mut source = JniSafSource;
        let mut resolver = SafResolver::new(&mut source, &self.root_uri);
        let (resolved, child_names) =
            resolver.resolve_existing_siblings_with_parent(parent, &names)?;
        if let Some(root_url) = resolver.root_url() {
            self.store_root_url(root_url);
        }
        if let Some(child_names) = child_names {
            if let Ok(mut cache) = self.parent_children_cache.lock() {
                cache.insert(parent_str, child_names, std_time::Instant::now());
            }
        }
        if resolved.is_empty() {
            return Ok(Vec::new());
        }

        let mut found = Vec::with_capacity(resolved.len());
        let conn = self.lock_db()?;
        let mut stmt = conn
            .prepare_cached(
                "INSERT OR REPLACE INTO fs_cache (path, content_url, parent, filename, is_dir, size, last_modified) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )
            .map_err(|e| FileIoError::Database(e.to_string()))?;
        for (name, doc) in resolved {
            let path = if parent.as_os_str().is_empty() {
                PathBuf::from(&name)
            } else {
                parent.join(&name)
            };
            stmt.execute(params![
                Self::path_str(&path)?,
                doc.url,
                parent_str,
                doc.filename,
                doc.is_dir,
                doc.size as i64,
                doc.last_modified.map(|secs| secs as i64),
            ])
            .map_err(|e| FileIoError::Database(e.to_string()))?;
            found.push(path);
        }
        Ok(found)
    }

    fn entry_exists(&self, path: &Path) -> Result<bool, FileIoError> {
        self.exists(path)
    }

    async fn is_file(&self, path: &Path) -> Result<bool, FileIoError> {
        let this = self.clone();
        let path = path.to_path_buf();
        tokio::task::spawn_blocking(move || {
            let (_, is_dir, _, _) = this.get_cached_meta(&path)?;
            Ok(!is_dir)
        })
        .await
        .map_err(|e| FileIoError::Io(std::io::Error::other(e)))?
    }

    fn is_file_sync(&self, path: &Path) -> Result<bool, FileIoError> {
        match self.get_cached_meta(path) {
            Ok((_, is_dir, _, _)) => Ok(!is_dir),
            Err(FileIoError::PathNotFound(_)) => Ok(false),
            Err(error) => Err(error),
        }
    }

    async fn is_dir(&self, path: &Path) -> Result<bool, FileIoError> {
        let this = self.clone();
        let path = path.to_path_buf();
        tokio::task::spawn_blocking(move || {
            let (_, is_dir, _, _) = this.get_cached_meta(&path)?;
            Ok(is_dir)
        })
        .await
        .map_err(|e| FileIoError::Io(std::io::Error::other(e)))?
    }

    fn canonicalize_path(&self, path: &Path) -> Result<PathBuf, FileIoError> {
        let std_file = self.open_sync(path, OpenMode::Read)?;
        let fd = std_file.as_raw_fd();
        let proc_path = format!("/proc/self/fd/{}", fd);
        let real_path = fs::read_link(proc_path).map_err(FileIoError::Io)?;
        Ok(real_path)
    }

    fn canonicalize_path_str(&self, path: &str) -> Result<PathBuf, FileIoError> {
        if path.contains(':') {
            let std_file = open_document(path, "r")?;
            let fd = std_file.as_raw_fd();
            let proc_path = format!("/proc/self/fd/{}", fd);
            let real_path = fs::read_link(proc_path).map_err(FileIoError::Io)?;
            Ok(real_path)
        } else {
            self.canonicalize_path(Path::new(path))
        }
    }

    fn canonicalize(&self, path: &Path) -> Result<FsNode, FileIoError> {
        let real_path = self.canonicalize_path(path)?;
        let (filename, is_dir, size, modified_time) = self.get_cached_meta(path)?;
        let now = std_time::SystemTime::now()
            .duration_since(std_time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let change_token = modified_time.and_then(|secs| crate::modification_time_token(secs, now));
        Ok(FsNode {
            filename,
            raw_path: real_path.to_str().unwrap_or_default().to_string(),
            path: real_path,
            is_dir,
            is_file: !is_dir,
            size,
            modified_time,
            change_token,
        })
    }

    fn modified_time(&self, path: &Path) -> Result<u64, FileIoError> {
        if let Ok((_, _, _, Some(secs))) = self.get_cached_meta(path) {
            return Ok(secs);
        }
        // Fallback: fstat on the SAF fd goes through FUSE getattr and carries real mtime
        let file = self.open_sync(path, OpenMode::Read)?;
        let modified = file
            .metadata()?
            .modified()?
            .duration_since(std_time::UNIX_EPOCH)
            .unwrap_or_default();
        Ok(modified.as_secs())
    }

    fn canonicalize_str(&self, path: &str) -> Result<FsNode, FileIoError> {
        if path.contains(':') {
            let file = query_document_by_uri(path)?;
            let canon_path = self.canonicalize_path_str(path)?;
            let now = std_time::SystemTime::now()
                .duration_since(std_time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            let modified_time = file.last_modified;
            let change_token =
                modified_time.and_then(|secs| crate::modification_time_token(secs, now));
            Ok(FsNode {
                filename: file.filename,
                raw_path: canon_path.to_str().unwrap_or_default().to_string(),
                path: canon_path,
                is_dir: file.is_dir,
                is_file: !file.is_dir,
                size: file.size as u64,
                modified_time,
                change_token,
            })
        } else {
            self.canonicalize(Path::new(path))
        }
    }

    async fn ensure_file(&self, path: &Path) -> Result<FsNode, FileIoError> {
        let this = self.clone();
        let path = path.to_path_buf();
        tokio::task::spawn_blocking(move || this.ensure_file_sync(&path))
            .await
            .map_err(|e| FileIoError::Io(std::io::Error::other(e)))?
    }

    async fn ensure_sqlite_path(&self, path: &Path) -> Result<PathBuf, FileIoError> {
        let this = self.clone();
        let path = path.to_path_buf();
        tokio::task::spawn_blocking(move || {
            // Android can serve a read-only descriptor from a mount hidden from
            // the app. Request the provider's writable view without truncating it.
            let document = this.open_sync(&path, OpenMode::ReadWrite)?;
            native_sqlite_path(&this.root_uri, &document, &path)
        })
        .await
        .map_err(|e| FileIoError::Io(std::io::Error::other(e)))?
    }

    async fn ensure_directory(&self, path: &Path) -> Result<FsNode, FileIoError> {
        let this = self.clone();
        let path = path.to_path_buf();
        tokio::task::spawn_blocking(move || this.ensure_directory_sync(&path))
            .await
            .map_err(|e| FileIoError::Io(std::io::Error::other(e)))?
    }
}
