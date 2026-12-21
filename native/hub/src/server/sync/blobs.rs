use anyhow::{Context, Result, ensure};
use blake3::Hasher;
use database::{
    actions::file::{MAX_BLOB_BYTES, blob_path, blob_path_for_track, hash_file, validate_digest},
    sync::model::BlobRef,
};
use fsio::{FsIo, OpenMode};
use std::fs;
use std::time::Duration;
use std::{
    io::Write,
    path::{Path, PathBuf},
};
use tokio::runtime::Handle;
use tokio::task;
use tokio::time as tokio_time;
use uuid::Uuid;
struct TempFile {
    fsio: FsIo,
    path: PathBuf,
}
impl Drop for TempFile {
    fn drop(&mut self) {
        let fsio = self.fsio.clone();
        let path = self.path.clone();
        if let Ok(handle) = Handle::try_current() {
            handle.spawn(async move {
                let _ = fsio.remove_file(&path).await;
            });
        }
    }
}

pub(super) struct VerifiedBlob {
    path: PathBuf,
    temporary: Option<TempFile>,
}

impl VerifiedBlob {
    pub(super) async fn publish(self) -> Result<PathBuf> {
        if let Some(temp) = self.temporary {
            if temp.fsio.exists(&self.path)? {
                temp.fsio.remove_file(&self.path).await?;
            }
            temp.fsio
                .rename_file(&temp.path, &self.path)
                .await
                .context("could not publish downloaded blob")?;
            #[cfg(feature = "sync-crash-probe")]
            super::fault_hook::stop("published");
        }
        Ok(self.path)
    }
}

/// Download to a temporary file and publish only after full size and digest verification.
pub async fn download_blob(
    fsio: &FsIo,
    client: &reqwest::Client,
    base_url: &str,
    root: &Path,
    blob: &BlobRef,
    extension: &str,
) -> Result<PathBuf> {
    let final_path = blob_path(fsio, root, &blob.digest, extension)?;
    fetch_to_path(fsio, client, base_url, blob, final_path)
        .await?
        .publish()
        .await
}

/// Verify audio for one track before publishing it into its managed location.
pub(super) async fn fetch_track_blob(
    fsio: &FsIo,
    client: &reqwest::Client,
    base_url: &str,
    root: &Path,
    track_id: Uuid,
    blob: &BlobRef,
    extension: &str,
) -> Result<VerifiedBlob> {
    let final_path = blob_path_for_track(fsio, root, track_id, &blob.digest, extension)?;
    fetch_to_path(fsio, client, base_url, blob, final_path).await
}

async fn fetch_to_path(
    fsio: &FsIo,
    client: &reqwest::Client,
    base_url: &str,
    blob: &BlobRef,
    final_path: PathBuf,
) -> Result<VerifiedBlob> {
    validate_digest(&blob.digest)?;
    ensure!(blob.size <= MAX_BLOB_BYTES, "blob too large");
    if fsio.exists(&final_path)? {
        ensure!(
            fsio.is_file(&final_path).await?,
            "invalid existing blob path"
        );
        #[cfg(not(target_os = "android"))]
        ensure!(
            !fs::symlink_metadata(&final_path)?.file_type().is_symlink(),
            "invalid existing blob path"
        );
        let hash_fsio = fsio.clone();
        let hash_path = final_path.clone();
        if task::spawn_blocking(move || hash_file(&hash_fsio, &hash_path))
            .await
            .context("existing blob verification task failed")??
            == *blob
        {
            return Ok(VerifiedBlob {
                path: final_path,
                temporary: None,
            });
        }
    }
    let temp = TempFile {
        fsio: fsio.clone(),
        path: final_path.with_extension(format!("part-{}", Uuid::new_v4())),
    };
    let result = async {
        let mut response = tokio_time::timeout(
            Duration::from_secs(30),
            client
                .get(format!(
                    "{}/sync/blobs/{}",
                    base_url.trim_end_matches('/'),
                    blob.digest
                ))
                .send(),
        )
        .await
        .context("blob response timed out")??
        .error_for_status()?;
        if let Some(length) = response.content_length() {
            ensure!(length == blob.size, "blob size mismatch");
        }
        let writer_fsio = fsio.clone();
        let writer_path = temp.path.clone();
        let expected_size = blob.size;
        let expected_digest = blob.digest.clone();
        let (tx, mut rx) = {
            use axum::body::Bytes;
            use tokio::sync::mpsc;
            mpsc::channel::<Bytes>(8)
        };
        let writer_handle = task::spawn_blocking(move || -> Result<()> {
            let file = writer_fsio.open(&writer_path, OpenMode::WriteTruncate)?;
            let mut output = std::io::BufWriter::new(file);
            let mut size = 0u64;
            let mut hash = Hasher::new();
            while let Some(chunk) = rx.blocking_recv() {
                size = size
                    .checked_add(chunk.len() as u64)
                    .context("blob size overflow")?;
                ensure!(size <= expected_size, "blob exceeds expected size");
                output.write_all(&chunk)?;
                hash.update(&chunk);
                #[cfg(feature = "sync-crash-probe")]
                if size < expected_size {
                    output.flush()?;
                    super::fault_hook::stop("partial");
                }
            }
            output.flush()?;
            output.get_mut().sync_all()?;
            ensure!(
                size == expected_size && hash.finalize().to_hex().as_str() == expected_digest,
                "blob verification failed"
            );
            Ok(())
        });
        let stream_result: Result<()> = async {
            while let Some(chunk) = tokio_time::timeout(Duration::from_secs(30), response.chunk())
                .await
                .context("blob transfer stalled")??
            {
                if tx.send(chunk).await.is_err() {
                    break;
                }
            }
            Ok(())
        }
        .await;
        drop(tx);
        let writer_result = writer_handle.await.context("blob writer task failed")?;
        stream_result?;
        writer_result?;
        Ok::<_, anyhow::Error>(())
    }
    .await;
    result?;
    Ok(VerifiedBlob {
        path: final_path,
        temporary: Some(temp),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn fetch_to_path_awaits_writer_and_cleans_temp_file_on_stream_error() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let fsio = FsIo::new();
        let final_path = dir.path().join("blob.bin");
        let payload = b"partial-chunk-before-eof";
        let expected_size = 1024_u64;
        let digest = blake3::hash(&vec![0u8; expected_size as usize])
            .to_hex()
            .to_string();
        let blob = BlobRef {
            digest,
            size: expected_size,
        };

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test listener");
        let addr = listener.local_addr().expect("listener addr");

        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept connection");
            let mut req_buf = [0u8; 1024];
            let _ = socket.read(&mut req_buf).await;
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {expected_size}\r\nConnection: close\r\n\r\n"
            );
            socket
                .write_all(header.as_bytes())
                .await
                .expect("write headers");
            socket.write_all(payload).await.expect("write partial body");
            socket.shutdown().await.expect("close socket prematurely");
        });

        let client = reqwest::Client::new();
        let base_url = format!("http://{addr}");
        let err = fetch_to_path(&fsio, &client, &base_url, &blob, final_path.clone())
            .await
            .err()
            .expect("truncated stream must fail");
        let _ = err;

        server.await.expect("server task");

        // TempFile::drop spawns an async remove_file task; allow it to complete and verify
        // no `.part-*` file remains on disk.
        let deadline = tokio_time::Instant::now() + Duration::from_secs(2);
        loop {
            let remaining: Vec<_> = fs::read_dir(dir.path())
                .expect("read temp dir")
                .map(|entry| entry.expect("dir entry").path())
                .collect();
            if remaining.is_empty() {
                break;
            }
            assert!(
                tokio_time::Instant::now() < deadline,
                "temp files remained after stream error: {remaining:?}"
            );
            tokio_time::sleep(Duration::from_millis(10)).await;
        }
        assert!(!final_path.exists());
    }
}
