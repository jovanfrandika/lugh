//! Uploading a resume to the account (the one offered in Easy Apply).

use crate::client::{find_str, Voyager};
use crate::store::write_private;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::Path;

/// LinkedIn accepts PDF, DOC and DOCX resumes up to 2 MB.
pub const MAX_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Debug, Serialize, Deserialize)]
pub struct Upload {
    pub file: String,
    pub size: u64,
    pub media_urn: Option<String>,
    pub uploaded_at_ms: i64,
}

pub fn content_type(path: &Path) -> Result<&'static str> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    Ok(match ext.as_deref() {
        Some("pdf") => "application/pdf",
        Some("doc") => "application/msword",
        Some("docx") => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        _ => bail!("LinkedIn only takes .pdf, .doc or .docx resumes"),
    })
}

pub fn check(path: &Path) -> Result<(u64, &'static str)> {
    let ct = content_type(path)?;
    let size = std::fs::metadata(path)
        .with_context(|| format!("cannot read {}", path.display()))?
        .len();
    if size == 0 {
        bail!("{} is empty", path.display());
    }
    if size > MAX_BYTES {
        bail!(
            "{} is {:.1} MB; LinkedIn's limit is 2 MB",
            path.display(),
            size as f64 / 1_048_576.0
        );
    }
    Ok((size, ct))
}

pub fn upload(v: &Voyager, path: &Path, upload_type: &str) -> Result<Upload> {
    let (size, ct) = check(path)?;
    let filename = path
        .file_name()
        .and_then(|n| n.to_str())
        .context("file name is not valid UTF-8")?;
    let bytes = std::fs::read(path)?;
    let meta = v.post(
        "/voyagerVideoDashMediaUploadMetadata?action=upload",
        &json!({ "mediaUploadType": upload_type, "fileSize": size, "filename": filename }),
    )?;
    let urn = find_str(&meta, "urn").map(str::to_owned);
    if !v.dry_run {
        let url = find_str(&meta, "singleUploadUrl")
            .context("LinkedIn did not hand out an upload URL; the endpoint may have changed")?;
        v.put_bytes(url, ct, &bytes)?;
    } else {
        v.put_bytes("<upload url from LinkedIn>", ct, &bytes)?;
    }
    Ok(Upload {
        file: path.display().to_string(),
        size,
        media_urn: urn,
        uploaded_at_ms: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_millis() as i64,
    })
}

pub fn load_log(dir: &Path) -> Result<Vec<Upload>> {
    let p = dir.join("resumes.json");
    if !p.exists() {
        return Ok(vec![]);
    }
    Ok(serde_json::from_slice(&std::fs::read(p)?)?)
}

pub fn append_log(dir: &Path, u: Upload) -> Result<()> {
    let mut log = load_log(dir)?;
    log.push(u);
    write_private(&dir.join("resumes.json"), &serde_json::to_vec_pretty(&log)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_files() {
        let dir = tempfile::tempdir().unwrap();
        let pdf = dir.path().join("cv.PDF");
        std::fs::write(&pdf, b"%PDF-1.7").unwrap();
        assert_eq!(check(&pdf).unwrap(), (8, "application/pdf"));

        let txt = dir.path().join("cv.txt");
        std::fs::write(&txt, b"x").unwrap();
        assert!(check(&txt).is_err());

        let big = dir.path().join("big.pdf");
        std::fs::write(&big, vec![0u8; MAX_BYTES as usize + 1]).unwrap();
        assert!(check(&big).unwrap_err().to_string().contains("2 MB"));
    }

    #[test]
    fn log_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        append_log(
            dir.path(),
            Upload {
                file: "a.pdf".into(),
                size: 1,
                media_urn: None,
                uploaded_at_ms: 0,
            },
        )
        .unwrap();
        append_log(
            dir.path(),
            Upload {
                file: "b.pdf".into(),
                size: 2,
                media_urn: None,
                uploaded_at_ms: 1,
            },
        )
        .unwrap();
        assert_eq!(load_log(dir.path()).unwrap().len(), 2);
    }
}
