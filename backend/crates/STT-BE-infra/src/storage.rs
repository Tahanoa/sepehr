// Author: ahura
use std::path::Path;

use opendal::Operator;
use opendal::services::{Fs, Memory, S3};

use crate::error::InfraError;

#[derive(Debug, Clone)]
pub struct S3StorageConfig {
    pub bucket: String,
    pub endpoint: String,
    pub region: String,
    pub access_key_id: String,
    pub secret_access_key: String,
}

#[derive(Clone)]
pub struct ObjectStorage {
    operator: Operator,
}

impl ObjectStorage {
    pub fn memory() -> Result<Self, InfraError> {
        let operator = Operator::new(Memory::default())?;
        Ok(Self { operator })
    }

    pub fn local_fs(root: &Path) -> Result<Self, InfraError> {
        let root_str = root.to_string_lossy().into_owned();
        let builder = Fs::default().root(&root_str);
        let operator = Operator::new(builder)?;
        Ok(Self { operator })
    }

    pub fn s3(config: &S3StorageConfig) -> Result<Self, InfraError> {
        let builder = S3::default()
            .bucket(&config.bucket)
            .endpoint(&config.endpoint)
            .region(&config.region)
            .access_key_id(&config.access_key_id)
            .secret_access_key(&config.secret_access_key);
        let operator = Operator::new(builder)?;
        Ok(Self { operator })
    }

    pub async fn put_bytes(&self, key: &str, bytes: Vec<u8>) -> Result<(), InfraError> {
        self.operator.write(key, bytes).await?;
        Ok(())
    }

    pub async fn get_bytes(&self, key: &str) -> Result<Vec<u8>, InfraError> {
        let buf = self.operator.read(key).await?;
        Ok(buf.to_vec())
    }

    pub async fn exists(&self, key: &str) -> Result<bool, InfraError> {
        Ok(self.operator.exists(key).await?)
    }

    pub async fn delete(&self, key: &str) -> Result<(), InfraError> {
        self.operator.delete(key).await?;
        Ok(())
    }

    pub async fn list_prefix(&self, prefix: &str) -> Result<Vec<String>, InfraError> {
        let entries = self.operator.list(prefix).await?;
        let mut keys: Vec<String> = entries
            .into_iter()
            .filter(|e| e.metadata().is_file())
            .map(|e| e.path().to_owned())
            .collect();
        keys.sort();
        Ok(keys)
    }
}
