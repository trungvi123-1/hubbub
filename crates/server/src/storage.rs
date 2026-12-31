//! File storage: Amazon S3 and everything compatible with it (Cloudflare R2, Backblaze B2, MinIO…), or a folder on
//! this machine when no cloud is configured.

use std::{fs, io::SeekFrom, ops::Range, path::PathBuf, sync::Arc, time::Duration};

use anyhow::{Context, Result};
use axum::body::{Body, BodyDataStream};
use bytes::Bytes;
use futures_util::StreamExt;
use hubbub_protocol::limits;
use object_store::{
    GetOptions, GetRange, ObjectStore, ObjectStoreExt, PutPayload, WriteMultipart,
    aws::{AmazonS3, AmazonS3Builder},
    local::LocalFileSystem,
    multipart::{MultipartStore, PartId},
    path::Path,
    signer::{SignedUrlOptions, Signer},
};
use reqwest::Method;
use tokio::io::{AsyncSeekExt, AsyncWriteExt};

use crate::{
    config::Config,
    error::{ApiError, ApiResult},
};

const SIGNED_FOR: Duration = Duration::from_secs(15 * 60);

pub struct Storage {
    store: Arc<dyn ObjectStore>,
    place: Place,
    /// Set when devices talk to the bucket directly through signed links.
    signer: Option<Arc<dyn Signer>>,
    /// The bucket's address, so browsers are allowed to connect to it (CSP).
    pub origin: Option<String>,
    pub describe: String,
}

/// Where parts of large files go.
enum Place {
    Folder(PathBuf),
    Bucket(Arc<AmazonS3>),
}

pub struct Download {
    pub body: Body,
    pub range: Range<u64>,
    pub size: u64,
}

impl Storage {
    pub fn open(config: &Config) -> Result<Self> {
        let Some(s3) = &config.s3 else {
            let root = config.data_dir.join("files");
            fs::create_dir_all(&root).with_context(|| format!("cannot create {}", root.display()))?;
            let root = fs::canonicalize(&root)?;
            return Ok(Self {
                describe: format!("folder {}", root.display()),
                store: Arc::new(LocalFileSystem::new_with_prefix(&root)?),
                place: Place::Folder(root),
                signer: None,
                origin: None,
            });
        };

        let mut builder = AmazonS3Builder::new()
            .with_bucket_name(&s3.bucket)
            .with_region(&s3.region)
            .with_access_key_id(&s3.access_key)
            .with_secret_access_key(&s3.secret_key);
        if let Some(endpoint) = &s3.endpoint {
            builder = builder
                .with_endpoint(endpoint)
                .with_virtual_hosted_style_request(false)
                .with_allow_http(endpoint.starts_with("http://"));
        }
        let store = Arc::new(builder.build().context("the S3 configuration is not right")?);
        let origin = match &s3.endpoint {
            Some(endpoint) => url::Url::parse(endpoint)?.origin().ascii_serialization(),
            None => format!("https://s3.{}.amazonaws.com", s3.region),
        };
        Ok(Self {
            describe: format!("S3 bucket \"{}\"{}", s3.bucket, if s3.direct { " (direct)" } else { "" }),
            signer: s3.direct.then(|| store.clone() as Arc<dyn Signer>),
            origin: s3.direct.then_some(origin),
            place: Place::Bucket(store.clone()),
            store,
        })
    }

    pub async fn put(&self, key: &str, bytes: Bytes) -> ApiResult<()> {
        self.store.put(&Path::from(key), bytes.into()).await?;
        Ok(())
    }

    /// Writes piece by piece while the data arrives, so a large file never fills the server's memory.
    pub async fn put_stream(&self, key: &str, mut body: BodyDataStream, expected: u64) -> ApiResult<()> {
        let mut upload = WriteMultipart::new(self.store.put_multipart(&Path::from(key)).await?);
        let mut received = 0u64;
        let problem = loop {
            match body.next().await {
                Some(Ok(chunk)) => {
                    received += chunk.len() as u64;
                    if received > expected {
                        break Some(t!("The file is larger than announced"));
                    }
                    upload.wait_for_capacity(4).await?;
                    upload.put(chunk);
                }
                Some(Err(_)) => break Some(t!("The connection dropped during the upload")),
                None if received < expected => break Some(t!("Part of the file is missing")),
                None => break None,
            }
        };
        if let Some(problem) = problem {
            let _ = upload.abort().await;
            return Err(ApiError::invalid(problem));
        }
        upload.finish().await?;
        Ok(())
    }

    /// Gets ready for a file that arrives in parts. What a bucket calls it is needed again for every part.
    pub async fn begin_parts(&self, key: &str) -> ApiResult<Option<String>> {
        match &self.place {
            Place::Folder(_) => Ok(None),
            Place::Bucket(bucket) => Ok(Some(bucket.create_multipart(&Path::from(key)).await?)),
        }
    }

    /// Takes part `number`, which has to have exactly `expected` bytes. Parts may come in any order and more than once.
    pub async fn put_part(
        &self,
        key: &str,
        upload: Option<&str>,
        number: u64,
        expected: u64,
        mut body: BodyDataStream,
    ) -> ApiResult<String> {
        let mut received = 0u64;
        let mut check = |chunk: Option<Result<Bytes, axum::Error>>| match chunk {
            Some(Ok(chunk)) => {
                received += chunk.len() as u64;
                if received > expected {
                    return Err(ApiError::invalid(t!("The file is larger than announced")));
                }
                Ok(Some(chunk))
            }
            Some(Err(_)) => Err(ApiError::invalid(t!("The connection dropped during the upload"))),
            None if received < expected => Err(ApiError::invalid(t!("Part of the file is missing"))),
            None => Ok(None),
        };
        match (&self.place, upload) {
            (Place::Folder(root), _) => {
                let path = unfinished(root, key);
                if let Some(folder) = path.parent() {
                    tokio::fs::create_dir_all(folder).await.map_err(anyhow::Error::from)?;
                }
                let mut file = tokio::fs::OpenOptions::new()
                    .create(true)
                    .write(true)
                    .truncate(false)
                    .open(path)
                    .await
                    .map_err(anyhow::Error::from)?;
                let start = number * limits::PART_BYTES as u64;
                file.seek(SeekFrom::Start(start)).await.map_err(anyhow::Error::from)?;
                while let Some(chunk) = check(body.next().await)? {
                    file.write_all(&chunk).await.map_err(anyhow::Error::from)?;
                }
                file.flush().await.map_err(anyhow::Error::from)?;
                Ok(String::new())
            }
            (Place::Bucket(bucket), Some(upload)) => {
                let mut chunks = Vec::new();
                while let Some(chunk) = check(body.next().await)? {
                    chunks.push(chunk);
                }
                let content = PutPayload::from_iter(chunks);
                let part = bucket.put_part(&Path::from(key), &upload.to_owned(), number as usize, content).await?;
                Ok(part.content_id)
            }
            (Place::Bucket(_), None) => Err(anyhow::anyhow!("a part for {key}, which was never begun").into()),
        }
    }

    /// Makes one file of all the parts. `tags` is what [`Self::put_part`] returned, in the right order.
    pub async fn join_parts(&self, key: &str, upload: Option<&str>, tags: Vec<String>) -> ApiResult<()> {
        match (&self.place, upload) {
            (Place::Folder(root), _) => {
                tokio::fs::rename(unfinished(root, key), root.join(key)).await.map_err(anyhow::Error::from)?;
            }
            (Place::Bucket(bucket), Some(upload)) => {
                let parts = tags.into_iter().map(|content_id| PartId { content_id }).collect();
                bucket.complete_multipart(&Path::from(key), &upload.to_owned(), parts).await?;
            }
            (Place::Bucket(_), None) => {}
        }
        Ok(())
    }

    /// Forgets the parts of a file that is never going to be finished.
    pub async fn drop_parts(&self, key: &str, upload: Option<&str>) {
        let done = match (&self.place, upload) {
            (Place::Folder(root), _) => match tokio::fs::remove_file(unfinished(root, key)).await {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.to_string()),
                _ => Ok(()),
            },
            (Place::Bucket(bucket), Some(upload)) => {
                match bucket.abort_multipart(&Path::from(key), &upload.to_owned()).await {
                    Err(error) if !matches!(error, object_store::Error::NotFound { .. }) => Err(error.to_string()),
                    _ => Ok(()),
                }
            }
            (Place::Bucket(_), None) => Ok(()),
        };
        if let Err(error) = done {
            tracing::warn!(key, error, "cannot remove an unfinished file");
        }
    }

    /// The file's real size, or `None` when it is not there yet.
    pub async fn size(&self, key: &str) -> ApiResult<Option<u64>> {
        match self.store.head(&Path::from(key)).await {
            Ok(meta) => Ok(Some(meta.size)),
            Err(object_store::Error::NotFound { .. }) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    pub async fn read(&self, key: &str) -> ApiResult<Bytes> {
        Ok(self.store.get(&Path::from(key)).await?.bytes().await?)
    }

    pub async fn download(&self, key: &str, range: Option<Range<u64>>) -> ApiResult<Download> {
        let options = GetOptions { range: range.map(GetRange::Bounded), ..GetOptions::default() };
        let result = self.store.get_opts(&Path::from(key), options).await.map_err(|error| match error {
            object_store::Error::NotFound { .. } => ApiError::not_found(t!("This file no longer exists")),
            other => other.into(),
        })?;
        Ok(Download {
            range: result.range.clone(),
            size: result.meta.size,
            body: Body::from_stream(result.into_stream()),
        })
    }

    pub async fn delete(&self, key: &str) -> object_store::Result<()> {
        match self.store.delete(&Path::from(key)).await {
            Ok(()) | Err(object_store::Error::NotFound { .. }) => Ok(()),
            Err(error) => Err(error),
        }
    }

    /// A link that lets a device upload straight to the bucket.
    pub async fn upload_url(&self, key: &str) -> ApiResult<Option<String>> {
        let Some(signer) = &self.signer else { return Ok(None) };
        let url = signer.signed_url(Method::PUT, &Path::from(key), SIGNED_FOR).await?;
        Ok(Some(url.into()))
    }

    /// A link that lets a device download straight from the bucket, with the type and file name we decide.
    pub async fn download_url(&self, key: &str, mime: &str, disposition: &str) -> ApiResult<Option<String>> {
        let Some(signer) = &self.signer else { return Ok(None) };
        let options = SignedUrlOptions::new()
            .with_query([("response-content-type", mime), ("response-content-disposition", disposition)]);
        let url = signer.signed_url_opts(Method::GET, &Path::from(key), SIGNED_FOR, &options).await?;
        Ok(Some(url.into()))
    }
}

fn unfinished(root: &std::path::Path, key: &str) -> PathBuf {
    root.join(format!("{key}.parts"))
}
