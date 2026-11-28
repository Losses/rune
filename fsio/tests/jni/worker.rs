#![cfg(any(target_os = "linux", target_os = "macos", windows))]

use anyhow::{anyhow, ensure, Result};
use fsio::FileIoError;
use jni::objects::{GlobalRef, JClass, JValue};
use jni::sys::{jboolean, JNI_FALSE, JNI_TRUE};
use jni::{errors::Error::JavaException, JNIEnv, JavaVM};

#[path = "../../src/android_jni.rs"]
mod android_jni;
use android_jni::{with_document_cursor, with_document_env, Operation};

fn check_worker(vm: &JavaVM, launcher: &GlobalRef) -> Result<()> {
    for already_attached in [false, true] {
        let _attachment = already_attached
            .then(|| vm.attach_current_thread())
            .transpose()?;
        for class in [
            "java/lang/IllegalStateException",
            "java/io/FileNotFoundException",
            "java/lang/SecurityException",
        ] {
            for reports_error in [false, true] {
                for operation in [
                    Operation::Item("open document"),
                    Operation::List,
                    Operation::RootQuery,
                ] {
                    let mut java_threw = false;
                    let result = with_document_env(vm.attach_current_thread()?, operation, |_| {
                        let mut nested = vm.attach_current_thread()?;
                        let secret = nested.new_string("private-message-with-content-uri")?;
                        let exception = nested.new_object(
                            class,
                            "(Ljava/lang/String;)V",
                            &[(&secret).into()],
                        )?;
                        let call = nested.call_static_method(
                            launcher,
                            "fail",
                            "(Ljava/lang/Exception;)V",
                            &[(&exception).into()],
                        );
                        java_threw = matches!(call, Err(JavaException));
                        if reports_error {
                            call?;
                        }
                        Ok(())
                    });
                    ensure!(java_threw, "the fixture did not throw {class}");
                    let error = result.unwrap_err();
                    let expected = match operation {
                        Operation::Item(_) => matches!(error, FileIoError::Saf(_)),
                        Operation::RootQuery if !class.ends_with("IllegalStateException") => {
                            matches!(error, FileIoError::DocumentRootUnavailable(_))
                        }
                        _ => matches!(error, FileIoError::DocumentListingIncomplete(_)),
                    };
                    ensure!(expected, "wrong scope for {class}: {error}");
                    let detail = error.to_string();
                    ensure!(
                        detail.contains(class.rsplit('/').next().unwrap()),
                        "lost the exception class: {detail}"
                    );
                    ensure!(
                        !detail.contains("private-message"),
                        "provider message escaped into error"
                    );
                    let mut env = vm.attach_current_thread()?;
                    ensure!(!env.exception_check()?, "{class} remained pending");
                    let value = env.call_static_method(
                        "java/lang/Integer",
                        "signum",
                        "(I)I",
                        &[JValue::Int(17)],
                    )?;
                    ensure!(value.i()? == 1, "Java call after {class} failed");
                }
            }
        }
    }
    Ok(())
}

fn check_listings(vm: &JavaVM, launcher: &GlobalRef) -> Result<()> {
    let mut env = vm.attach_current_thread()?;
    for operation in [Operation::RootQuery, Operation::List] {
        // Finish with an ordinary empty cursor on the same worker after all exceptions.
        for (state, exception, should_read) in [
            ("null", None, false),
            ("loading", None, false),
            ("error", None, false),
            ("info", None, false),
            ("extras denied", Some("SecurityException"), false),
            ("extras missing", Some("FileNotFoundException"), false),
            ("read invalid", Some("IllegalStateException"), true),
            ("read denied", Some("SecurityException"), true),
            ("read missing", Some("FileNotFoundException"), true),
            ("close denied", Some("SecurityException"), true),
            ("close missing", Some("FileNotFoundException"), true),
            (
                "read denied, close invalid",
                Some("SecurityException"),
                true,
            ),
            ("empty", None, true),
        ] {
            env.with_local_frame(32, |env| -> Result<()> {
                let name = env.new_string(state)?;
                let cursor = env
                    .call_static_method(
                        launcher,
                        "listing",
                        "(Ljava/lang/String;)Ljava/lang/Object;",
                        &[(&name).into()],
                    )?
                    .l()?;
                let mut read = false;
                let result = with_document_cursor(
                    env,
                    operation,
                    &cursor,
                    |env, cursor| {
                        Ok(env
                            .call_method(cursor, "getExtras", "()Ljava/lang/Object;", &[])?
                            .l()?)
                    },
                    |env, cursor| {
                        read = true;
                        Ok(env.call_method(cursor, "moveToNext", "()Z", &[])?.z()?)
                    },
                );
                ensure!(!env.exception_check()?, "pending exception after {state}");
                ensure!(read == should_read, "unexpected row access for {state}");
                if !cursor.is_null() {
                    ensure!(
                        env.call_method(&cursor, "closeCount", "()I", &[])?.i()? == 1,
                        "cursor was not closed exactly once for {state}"
                    );
                }
                if state == "empty" {
                    ensure!(
                        matches!(result, Ok(false)),
                        "empty listing rejected: {result:?}"
                    );
                } else {
                    let error = result.expect_err("incomplete cursor accepted");
                    let root_unavailable = matches!(operation, Operation::RootQuery)
                        && (state == "null"
                            || matches!(
                                exception,
                                Some("SecurityException" | "FileNotFoundException")
                            ));
                    let expected = if root_unavailable {
                        matches!(error, FileIoError::DocumentRootUnavailable(_))
                    } else {
                        matches!(error, FileIoError::DocumentListingIncomplete(_))
                    };
                    ensure!(expected, "wrong scope for {state}: {error}");
                    if let Some(class) = exception {
                        ensure!(
                            error.to_string().contains(class),
                            "lost {class} for {state}: {error}"
                        );
                    }
                    ensure!(
                        !error.to_string().contains("private-provider-message"),
                        "provider diagnostic escaped for {state}"
                    );
                }
                Ok(())
            })?;
        }
    }
    Ok(())
}

fn verify(env: JNIEnv, class: JClass) -> Result<()> {
    let vm = env.get_java_vm()?;
    let launcher = env.new_global_ref(class)?;
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                check_worker(&vm, &launcher)?;
                check_listings(&vm, &launcher)
            })
            .join()
    })
    .map_err(|_| anyhow!("JNI worker panicked"))?
}

#[no_mangle]
pub extern "system" fn Java_DocumentProviderJni_verify(env: JNIEnv, class: JClass) -> jboolean {
    match verify(env, class) {
        Ok(()) => JNI_TRUE,
        Err(error) => {
            eprintln!("{error:#}");
            JNI_FALSE
        }
    }
}
