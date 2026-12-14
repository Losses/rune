use std::borrow::Cow;

use jni::objects::{JObject, JString, JThrowable};
use jni::{errors::Error as JniError, AttachGuard, JNIEnv};

use super::FileIoError;

#[derive(Clone, Copy)]
pub(super) enum Operation {
    Item(&'static str),
    List,
    RootQuery,
}

impl Operation {
    fn label(self) -> &'static str {
        match self {
            Self::Item(name) => name,
            Self::List => "list documents",
            Self::RootQuery => "query root document",
        }
    }
}

#[derive(Clone)]
enum Cause {
    AccessDenied,
    Missing,
    NoCursor,
    Runtime(Cow<'static, str>),
    Other(Cow<'static, str>),
}

impl Cause {
    fn name(&self) -> &str {
        match self {
            Self::AccessDenied => "SecurityException",
            Self::Missing => "FileNotFoundException",
            Self::NoCursor => "provider returned no cursor",
            Self::Runtime(name) | Self::Other(name) => name.as_ref(),
        }
    }
}

impl Operation {
    fn error(self, cause: Cause) -> FileIoError {
        let description = cause.name();
        if matches!(cause, Cause::Runtime(_)) {
            return FileIoError::DocumentRuntime(description.to_owned());
        }
        match self {
            Self::Item(name) => FileIoError::Saf(format!("{name}: {description}")),
            Self::List => {
                FileIoError::DocumentListingIncomplete(format!("list documents: {description}"))
            }
            Self::RootQuery => {
                let detail = format!("query root document: {description}");
                match cause {
                    Cause::AccessDenied | Cause::Missing | Cause::NoCursor => {
                        FileIoError::DocumentRootUnavailable(detail)
                    }
                    _ => FileIoError::DocumentListingIncomplete(detail),
                }
            }
        }
    }
}

fn runtime_error(_: JniError) -> FileIoError {
    FileIoError::DocumentRuntime("JNI call failed".into())
}

/// Inspect a cleared Java exception to classify its platform class and log its
/// message for diagnostics. Only the class name is surfaced in `FileIoError` so
/// provider messages containing granted URIs do not escape into user-facing errors.
fn exception_kind(
    env: &mut JNIEnv,
    operation: Operation,
    exception: &JThrowable,
) -> jni::errors::Result<Cause> {
    let class = env.get_object_class(exception)?;
    let name_obj = JString::from(
        env.call_method(class, "getName", "()Ljava/lang/String;", &[])?
            .l()?,
    );
    let full_name: String = env.get_string(&name_obj)?.into();

    // Best-effort extraction of getMessage() for logcat diagnostics.
    let message = match env
        .call_method(exception, "getMessage", "()Ljava/lang/String;", &[])
        .and_then(|v| v.l())
    {
        Ok(msg_obj) if !msg_obj.is_null() => {
            let msg_str = JString::from(msg_obj);
            env.get_string(&msg_str).ok().map(String::from)
        }
        Ok(_) => None,
        Err(_) => {
            let _ = env.exception_clear();
            None
        }
    };
    match message.as_deref().filter(|m| !m.is_empty()) {
        Some(msg) => log::error!(
            "Android SAF JNI exception during {}: {}: {}",
            operation.label(),
            full_name,
            msg
        ),
        None => log::error!(
            "Android SAF JNI exception during {}: {}",
            operation.label(),
            full_name
        ),
    }

    Ok(match full_name.as_str() {
        "java.lang.SecurityException" => Cause::AccessDenied,
        "java.io.FileNotFoundException" => Cause::Missing,
        "java.lang.IllegalStateException" => Cause::Other(Cow::Borrowed("IllegalStateException")),
        "java.io.IOException" => Cause::Other(Cow::Borrowed("IOException")),
        "android.app.AuthenticationRequiredException" => {
            Cause::Other(Cow::Borrowed("AuthenticationRequiredException"))
        }
        "android.app.RecoverableSecurityException" => {
            Cause::Other(Cow::Borrowed("RecoverableSecurityException"))
        }
        "java.lang.OutOfMemoryError" => Cause::Runtime(Cow::Borrowed("OutOfMemoryError")),
        "java.lang.NoClassDefFoundError" => Cause::Runtime(Cow::Borrowed("NoClassDefFoundError")),
        "java.lang.NoSuchMethodError" => Cause::Runtime(Cow::Borrowed("NoSuchMethodError")),
        _ => {
            let simple = full_name.rsplit('.').next().unwrap_or(&full_name);
            if simple.is_empty() {
                Cause::Other(Cow::Borrowed("Java exception"))
            } else {
                Cause::Other(Cow::Owned(simple.to_owned()))
            }
        }
    })
}

/// Convert pending exceptions before making another Java call (including
/// Cursor.close) or dropping the final thread attachment. Some SAF helpers
/// return Ok with a pending exception, so check both success and failure.
pub(super) fn checked_result<T>(
    env: &mut JNIEnv,
    operation: Operation,
    result: anyhow::Result<T>,
) -> Result<T, FileIoError> {
    if env.exception_check().map_err(runtime_error)? {
        let exception = env.exception_occurred();
        env.exception_clear().map_err(runtime_error)?;
        let exception = env.auto_local(exception.map_err(runtime_error)?);
        let kind = env.with_local_frame(8, |env| exception_kind(env, operation, &exception));
        if kind.is_err() {
            // Class inspection can itself throw, for example under memory pressure.
            env.exception_clear().map_err(runtime_error)?;
        }
        return Err(operation.error(kind.unwrap_or(Cause::Runtime(Cow::Borrowed(
            "cannot inspect Java exception",
        )))));
    }
    result.map_err(|error| match error.downcast::<FileIoError>() {
        Ok(error) => error,
        Err(error) => match error.downcast_ref::<JniError>() {
            Some(JniError::NullPtr(msg)) => {
                operation.error(Cause::Other(Cow::Owned(format!("null pointer ({msg})"))))
            }
            Some(JniError::JavaException) => {
                operation.error(Cause::Other(Cow::Borrowed("Java exception")))
            }
            Some(jni_err) => FileIoError::DocumentRuntime(format!("JNI call failed: {jni_err}")),
            None => {
                let detail = error.to_string();
                if detail.is_empty() {
                    operation.error(Cause::Other(Cow::Borrowed("document provider call failed")))
                } else {
                    operation.error(Cause::Other(Cow::Owned(detail)))
                }
            }
        },
    })
}

pub(super) fn with_document_env<T>(
    mut env: AttachGuard<'_>,
    operation: Operation,
    call: impl FnOnce(&mut JNIEnv) -> anyhow::Result<T>,
) -> Result<T, FileIoError> {
    let result = env.with_local_frame(32, call);
    checked_result(&mut env, operation, result)
}

/// Only complete provider listings can establish that an entry is absent.
/// Close on all paths, including when reading the cursor raised an exception.
pub(super) fn with_document_cursor<'local, T>(
    env: &mut JNIEnv<'local>,
    operation: Operation,
    cursor: &JObject,
    extras: impl FnOnce(&mut JNIEnv<'local>, &JObject) -> anyhow::Result<JObject<'local>>,
    read: impl FnOnce(&mut JNIEnv<'local>, &JObject) -> anyhow::Result<T>,
) -> Result<T, FileIoError> {
    if cursor.is_null() {
        return Err(operation.error(Cause::NoCursor));
    }
    let rows = (|| {
        let extras = extras(env, cursor)?;
        if !extras.is_null() {
            let loading = env.new_string("loading")?;
            let loading = env
                .call_method(
                    &extras,
                    "getBoolean",
                    "(Ljava/lang/String;)Z",
                    &[(&loading).into()],
                )?
                .z()?;
            // DocumentsContract.EXTRA_INFO may also indicate that some entries
            // are unavailable. A partial listing cannot establish a deletion.
            let has_notice = |env: &mut JNIEnv, key: &str| -> anyhow::Result<bool> {
                let key = env.new_string(key)?;
                let notice = env
                    .call_method(
                        &extras,
                        "getString",
                        "(Ljava/lang/String;)Ljava/lang/String;",
                        &[(&key).into()],
                    )?
                    .l()?;
                Ok(!notice.is_null())
            };
            if loading || has_notice(env, "error")? || has_notice(env, "info")? {
                return Err(FileIoError::DocumentListingIncomplete(
                    "provider reported a partial result".into(),
                )
                .into());
            }
        }

        read(env, cursor)
    })();
    let rows = checked_result(env, operation, rows);
    let close = env
        .call_method(cursor, "close", "()V", &[])
        .and_then(|v| v.v());
    let closed = checked_result(env, operation, close.map_err(Into::into));
    let rows = rows?;
    closed?;
    Ok(rows)
}
