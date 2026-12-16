//! Android document providers draw thumbnails for the documents they serve,
//! the same ones the system's Files app shows.

use anyhow::Result;
use jni::objects::{JObject, JValue};

use super::{Thumbnail, ThumbnailSize, fit_pixels, unpremultiply};
use crate::android_jni::{content_resolver, with_env};

pub(super) fn thumbnail(uri: &str, size: ThumbnailSize) -> Result<Option<Thumbnail>> {
    let ThumbnailSize(edge) = size;
    let edge = i32::try_from(edge).unwrap_or(i32::MAX);
    let pixels = with_env(|env| {
        let resolver = content_resolver(env)?;
        let text = env.new_string(uri)?;
        let uri = env
            .call_static_method(
                "android/net/Uri",
                "parse",
                "(Ljava/lang/String;)Landroid/net/Uri;",
                &[JValue::Object(&text)],
            )?
            .l()?;
        let point = env.new_object(
            "android/graphics/Point",
            "(II)V",
            &[JValue::Int(edge), JValue::Int(edge)],
        )?;
        // A provider without thumbnails for this document throws; that is
        // the provider's answer, and the item keeps its type icon.
        let bitmap = match env.call_static_method(
            "android/provider/DocumentsContract",
            "getDocumentThumbnail",
            "(Landroid/content/ContentResolver;Landroid/net/Uri;Landroid/graphics/Point;Landroid/os/CancellationSignal;)Landroid/graphics/Bitmap;",
            &[
                JValue::Object(&resolver),
                JValue::Object(&uri),
                JValue::Object(&point),
                JValue::Object(&JObject::null()),
            ],
        ) {
            Ok(value) => value.l()?,
            Err(_) => {
                env.exception_clear()?;
                return Ok(None);
            }
        };
        if bitmap.is_null() {
            return Ok(None);
        }
        // Pixels are copied out as ARGB_8888, which lies in memory as
        // premultiplied RGBA.
        let target = match (|| -> jni::errors::Result<Option<Option<JObject<'_>>>> {
            let argb_8888 = env
                .get_static_field(
                    "android/graphics/Bitmap$Config",
                    "ARGB_8888",
                    "Landroid/graphics/Bitmap$Config;",
                )?
                .l()?;
            let current_config = env
                .call_method(
                    &bitmap,
                    "getConfig",
                    "()Landroid/graphics/Bitmap$Config;",
                    &[],
                )?
                .l()?;
            let is_argb_8888 = !current_config.is_null()
                && env
                    .call_method(
                        &current_config,
                        "equals",
                        "(Ljava/lang/Object;)Z",
                        &[JValue::Object(&argb_8888)],
                    )?
                    .z()?;
            if is_argb_8888 {
                return Ok(Some(None));
            }
            let copied = env
                .call_method(
                    &bitmap,
                    "copy",
                    "(Landroid/graphics/Bitmap$Config;Z)Landroid/graphics/Bitmap;",
                    &[JValue::Object(&argb_8888), JValue::Bool(0)],
                )?
                .l()?;
            if copied.is_null() {
                return Ok(None);
            }
            Ok(Some(Some(copied)))
        })() {
            Ok(Some(Some(copied))) => {
                let _ = env.call_method(&bitmap, "recycle", "()V", &[]);
                copied
            }
            Ok(Some(None)) => bitmap,
            Ok(None) => {
                let _ = env.call_method(&bitmap, "recycle", "()V", &[]);
                return Ok(None);
            }
            Err(err) => {
                let _ = env.call_method(&bitmap, "recycle", "()V", &[]);
                return Err(err);
            }
        };

        let result = (|| -> jni::errors::Result<Option<(u32, u32, Vec<u8>)>> {
            let width = env.call_method(&target, "getWidth", "()I", &[])?.i()?;
            let height = env.call_method(&target, "getHeight", "()I", &[])?.i()?;
            let (Ok(width), Ok(height)) = (u32::try_from(width), u32::try_from(height)) else {
                return Ok(None);
            };
            let Some(len) = (width as usize)
                .checked_mul(height as usize)
                .and_then(|n| n.checked_mul(4))
            else {
                return Ok(None);
            };
            if len == 0 {
                return Ok(None);
            }
            let mut pixels = vec![0u8; len];
            // SAFETY: the buffer outlives the Java object, which is used only
            // for the copy below.
            let buffer = unsafe { env.new_direct_byte_buffer(pixels.as_mut_ptr(), pixels.len())? };
            env.call_method(
                &target,
                "copyPixelsToBuffer",
                "(Ljava/nio/Buffer;)V",
                &[JValue::Object(&buffer)],
            )?;
            Ok(Some((width, height, pixels)))
        })();
        let _ = env.call_method(&target, "recycle", "()V", &[]);
        result
    })?;
    let Some((width, height, mut rgba)) = pixels else {
        return Ok(None);
    };
    unpremultiply(&mut rgba, 3);
    Ok(fit_pixels(width, height, rgba, size))
}
